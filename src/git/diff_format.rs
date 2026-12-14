//! Shared pure-Rust Git diff utilities and unified patch formatting built on `gix`.

use std::fmt::Write;
use std::io;

use gix::bstr::ByteSlice;
use gix::diff::blob::unified_diff::{ConsumeHunk, ContextSize, DiffLineKind, HunkHeader};
use gix::diff::blob::{Algorithm, InternedInput, UnifiedDiff};

/// Prefix length inspected for NUL bytes, matching Git's `buffer_is_binary` heuristic.
pub(crate) const BINARY_PREFIX_LEN: usize = 8_000;

/// Return whether `bytes` looks binary according to Git's NUL-in-first-8000-bytes check.
pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(BINARY_PREFIX_LEN)];
    prefix.contains(&0)
}

/// Build a pure ODB-only `gix::diff::blob::Platform` that never reads the
/// repository's index, working tree, `.gitattributes`, or `info/attributes`.
pub(crate) fn isolated_diff_platform(object_hash: gix::hash::Kind) -> gix::diff::blob::Platform {
    let attrs = gix::worktree::stack::state::Attributes::new(
        gix::attrs::Search::default(),
        None,
        gix::worktree::stack::state::attributes::Source::IdMapping,
        Default::default(),
    );
    let stack = gix::worktree::Stack::new(
        "",
        gix::worktree::stack::State::AttributesStack(attrs),
        gix::glob::pattern::Case::Sensitive,
        Vec::new(),
        Vec::new(),
    );
    let worktree_filter = gix::filter::plumbing::Pipeline::new(
        Default::default(),
        object_hash,
        gix::filter::plumbing::pipeline::Options::default(),
    );
    let pipeline = gix::diff::blob::Pipeline::new(
        gix::diff::blob::pipeline::WorktreeRoots::default(),
        worktree_filter,
        Vec::new(),
        gix::diff::blob::pipeline::Options::default(),
    );
    gix::diff::blob::Platform::new(
        gix::diff::blob::platform::Options::default(),
        pipeline,
        gix::diff::blob::pipeline::Mode::ToGit,
        stack,
    )
}

/// Quote a raw Git path using Git's ANSI-C quoting rules when required.
pub(crate) fn quote_path(path: &[u8]) -> String {
    let quoted = gix::quote::ansi_c::quote(path.as_bstr());
    String::from_utf8_lossy(quoted.as_ref()).into_owned()
}

/// Prefix `path` with `prefix` (e.g. `"a/"`) and apply Git ANSI-C quoting if needed.
pub(crate) fn quote_prefixed_path(prefix: &str, path: &[u8]) -> String {
    let mut combined = Vec::with_capacity(prefix.len() + path.len());
    combined.extend_from_slice(prefix.as_bytes());
    combined.extend_from_slice(path);
    quote_path(&combined)
}

/// Input describing one file delta to format as a Git unified patch.
pub(crate) struct PatchInput<'a> {
    pub old_path: Option<&'a [u8]>,
    pub new_path: Option<&'a [u8]>,
    pub old_oid: Option<crate::git::ObjectId>,
    pub new_oid: Option<crate::git::ObjectId>,
    pub old_mode: Option<u32>,
    pub new_mode: Option<u32>,
    pub old_bytes: &'a [u8],
    pub new_bytes: &'a [u8],
    pub is_binary: bool,
    pub similarity_percent: Option<u8>,
}

/// Format a single file delta as a Git-compatible unified diff patch.
pub(crate) fn format_patch(input: &PatchInput<'_>) -> String {
    let header_old = input.old_path.or(input.new_path).unwrap_or(b"");
    let header_new = input.new_path.or(input.old_path).unwrap_or(b"");

    let mut out = String::new();
    let _ = writeln!(
        out,
        "diff --git {} {}",
        quote_prefixed_path("a/", header_old),
        quote_prefixed_path("b/", header_new),
    );

    match (input.old_mode, input.new_mode) {
        (None, Some(new_mode)) => {
            let _ = writeln!(out, "new file mode {new_mode:06o}");
        }
        (Some(old_mode), None) => {
            let _ = writeln!(out, "deleted file mode {old_mode:06o}");
        }
        (Some(old_mode), Some(new_mode)) if old_mode != new_mode => {
            let _ = writeln!(out, "old mode {old_mode:06o}");
            let _ = writeln!(out, "new mode {new_mode:06o}");
        }
        _ => {}
    }

    if let (Some(old_path), Some(new_path)) = (input.old_path, input.new_path)
        && old_path != new_path
    {
        if let Some(similarity) = input.similarity_percent {
            let _ = writeln!(out, "similarity index {similarity}%");
        }
        let _ = writeln!(out, "rename from {}", quote_path(old_path));
        let _ = writeln!(out, "rename to {}", quote_path(new_path));
    }

    let old_short = short_oid_or_zero(input.old_oid);
    let new_short = short_oid_or_zero(input.new_oid);
    let oids_differ = input.old_oid != input.new_oid;
    if oids_differ || input.old_oid.is_none() || input.new_oid.is_none() {
        match (input.old_mode, input.new_mode) {
            (Some(old_mode), Some(new_mode)) if old_mode == new_mode => {
                let _ = writeln!(out, "index {old_short}..{new_short} {new_mode:06o}");
            }
            _ => {
                let _ = writeln!(out, "index {old_short}..{new_short}");
            }
        }
    }

    if input.is_binary {
        if oids_differ || input.old_bytes != input.new_bytes {
            out.push_str("Binary files differ\n");
        }
        return out;
    }

    let hunks = format_unified_hunks(input.old_bytes, input.new_bytes, 3);
    if !hunks.is_empty() {
        let old_label = match input.old_path {
            Some(path) => quote_prefixed_path("a/", path),
            None => "/dev/null".to_owned(),
        };
        let new_label = match input.new_path {
            Some(path) => quote_prefixed_path("b/", path),
            None => "/dev/null".to_owned(),
        };
        let _ = writeln!(out, "--- {old_label}");
        let _ = writeln!(out, "+++ {new_label}");
        out.push_str(&hunks);
    }

    out
}

/// Format an in-memory two-buffer unified patch with custom path prefixes
/// (for example `"ours/"` and `"theirs/"` in conflict previews).
pub(crate) fn format_buffer_patch(
    old_prefix: &str,
    new_prefix: &str,
    old_path: &[u8],
    new_path: &[u8],
    old_bytes: &[u8],
    new_bytes: &[u8],
) -> String {
    if old_bytes == new_bytes {
        return String::new();
    }
    let old_label = quote_prefixed_path(old_prefix, old_path);
    let new_label = quote_prefixed_path(new_prefix, new_path);
    if is_binary(old_bytes) || is_binary(new_bytes) {
        return format!("Binary files {old_label} and {new_label} differ\n");
    }
    let hunks = format_unified_hunks(old_bytes, new_bytes, 3);
    if hunks.is_empty() {
        return String::new();
    }
    format!("--- {old_label}\n+++ {new_label}\n{hunks}")
}

/// Compute unified diff hunks between `old_bytes` and `new_bytes` with `context` lines.
pub(crate) fn format_unified_hunks(old_bytes: &[u8], new_bytes: &[u8], context: u32) -> String {
    if old_bytes == new_bytes {
        return String::new();
    }
    let input = InternedInput::new(old_bytes, new_bytes);
    let diff = gix::diff::blob::Diff::compute(Algorithm::Myers, &input);
    UnifiedDiff::new(
        &diff,
        &input,
        StringHunkConsumer { out: String::new() },
        ContextSize::symmetrical(context),
    )
    .consume()
    .unwrap_or_default()
}

struct StringHunkConsumer {
    out: String,
}

impl ConsumeHunk for StringHunkConsumer {
    type Out = String;

    fn consume_hunk(
        &mut self,
        header: HunkHeader,
        lines: &[(DiffLineKind, &[u8])],
    ) -> io::Result<()> {
        let _ = write!(self.out, "@@ -");
        write_hunk_range(
            &mut self.out,
            header.before_hunk_start,
            header.before_hunk_len,
        );
        let _ = write!(self.out, " +");
        write_hunk_range(
            &mut self.out,
            header.after_hunk_start,
            header.after_hunk_len,
        );
        self.out.push_str(" @@\n");

        for &(kind, bytes) in lines {
            let prefix = match kind {
                DiffLineKind::Context => ' ',
                DiffLineKind::Add => '+',
                DiffLineKind::Remove => '-',
            };
            self.out.push(prefix);
            self.out.push_str(&String::from_utf8_lossy(bytes));
            if !bytes.ends_with(b"\n") {
                self.out.push_str("\n\\ No newline at end of file\n");
            }
        }
        Ok(())
    }

    fn finish(self) -> Self::Out {
        self.out
    }
}

fn write_hunk_range(out: &mut String, start: u32, len: u32) {
    if len == 0 {
        let _ = write!(out, "{},0", start.saturating_sub(1));
    } else if len == 1 {
        let _ = write!(out, "{start}");
    } else {
        let _ = write!(out, "{start},{len}");
    }
}

fn short_oid_or_zero(oid: Option<crate::git::ObjectId>) -> String {
    match oid {
        Some(oid) => oid.to_string()[..7].to_owned(),
        None => "0000000".to_owned(),
    }
}

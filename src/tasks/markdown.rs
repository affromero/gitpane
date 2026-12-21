//! Zero-dependency Markdown task backend (`TASKS.md` or `.tasks/TASKS.md`).
//!
//! Parses top-level GitHub-flavored Markdown checklist lines:
//! - `- [ ]` open (ready unless blocked by an unclosed task)
//! - `- [~]` or `- [/]` in progress
//! - `- [-]` deferred
//! - `- [x]` or `- [X]` closed
//!
//! Optional inline metadata supported on each task line:
//! - Explicit ID prefix: `[T-1]`, `` `T-1` ``, `**T-1**`, or `T-1:` (defaults to `L<line>`)
//! - Priority token: `P0`..`P4` or `[P0]`..`[P4]`
//! - Dependency suffix: `(blocked_by: T-1, T-2)` or `depends: T-1`
//! - Indented lines below a task become its description in the detail view.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::tasks::{
    StoreStamp, TaskDetail, TaskFilter, TaskItem, TaskList, TaskProvider, TaskReadiness,
    TaskRelation,
};

const CANDIDATE_FILES: &[&str] = &["TASKS.md", ".tasks/TASKS.md"];
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Built-in Markdown (`TASKS.md`) task provider.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MarkdownProvider;

impl MarkdownProvider {
    pub(crate) fn locate_file(repo_path: &Path) -> Option<PathBuf> {
        CANDIDATE_FILES
            .iter()
            .map(|rel| repo_path.join(rel))
            .find(|path| path.is_file())
    }
}

impl TaskProvider for MarkdownProvider {
    fn name(&self) -> &'static str {
        "markdown"
    }

    fn detect(&self, repo_path: &Path) -> bool {
        Self::locate_file(repo_path).is_some()
    }

    fn stamp(&self, repo_path: &Path) -> Option<StoreStamp> {
        let path = Self::locate_file(repo_path)?;
        let meta = std::fs::metadata(&path).ok()?;
        Some(StoreStamp::File {
            path,
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }

    fn list(&self, repo_path: &Path, filter: TaskFilter) -> Result<TaskList, String> {
        let path = Self::locate_file(repo_path)
            .ok_or_else(|| "no TASKS.md or .tasks/TASKS.md found in repository".to_owned())?;
        let text = read_tasks_file(&path)?;
        let parsed = parse_markdown(&text);
        let mut items: Vec<TaskItem> = parsed
            .into_iter()
            .filter(|entry| matches_filter(entry.item.readiness, filter))
            .map(|entry| entry.item)
            .collect();
        sort_items(&mut items);
        Ok(TaskList {
            provider: self.name().to_owned(),
            items,
        })
    }

    fn detail(&self, repo_path: &Path, id: &str) -> Result<TaskDetail, String> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err("invalid task id".to_owned());
        }
        let path = Self::locate_file(repo_path)
            .ok_or_else(|| "no TASKS.md or .tasks/TASKS.md found in repository".to_owned())?;
        let text = read_tasks_file(&path)?;
        let parsed = parse_markdown(&text);
        let by_id: HashMap<String, &ParsedTask> = parsed
            .iter()
            .map(|task| (task.item.id.to_ascii_lowercase(), task))
            .collect();
        let target = by_id
            .get(&trimmed.to_ascii_lowercase())
            .copied()
            .ok_or_else(|| format!("task {trimmed} not found in {}", path.display()))?;

        let dependencies = target
            .raw_blockers
            .iter()
            .map(|dep_id| {
                if let Some(dep) = by_id.get(&dep_id.to_ascii_lowercase()) {
                    TaskRelation {
                        id: dep.item.id.clone(),
                        title: dep.item.title.clone(),
                        status: dep.item.status.clone(),
                        relation_type: "blocks".to_owned(),
                    }
                } else {
                    TaskRelation {
                        id: dep_id.clone(),
                        title: String::new(),
                        status: "unknown".to_owned(),
                        relation_type: "blocks".to_owned(),
                    }
                }
            })
            .collect();

        let dependents = parsed
            .iter()
            .filter(|other| {
                other
                    .raw_blockers
                    .iter()
                    .any(|dep| dep.eq_ignore_ascii_case(&target.item.id))
            })
            .map(|other| TaskRelation {
                id: other.item.id.clone(),
                title: other.item.title.clone(),
                status: other.item.status.clone(),
                relation_type: "blocks".to_owned(),
            })
            .collect();

        let labels = target.section.iter().cloned().collect();
        Ok(TaskDetail {
            id: target.item.id.clone(),
            title: target.item.title.clone(),
            status: target.item.status.clone(),
            readiness: target.item.readiness,
            priority: target.item.priority,
            issue_type: target.item.issue_type.clone(),
            assignee: target.item.assignee.clone(),
            created_by: None,
            owner: None,
            created_at: String::new(),
            started_at: String::new(),
            updated_at: target.item.updated_at.clone(),
            closed_at: String::new(),
            external_ref: None,
            parent: None,
            labels,
            description: target.description.clone(),
            design: String::new(),
            acceptance_criteria: String::new(),
            notes: String::new(),
            close_reason: String::new(),
            dependencies,
            dependents,
            comments: Vec::new(),
        })
    }

    fn claim(&self, repo_path: &Path, id: &str) -> Result<TaskItem, String> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err("invalid task id".to_owned());
        }
        let path = Self::locate_file(repo_path)
            .ok_or_else(|| "no TASKS.md or .tasks/TASKS.md found in repository".to_owned())?;
        let text = read_tasks_file(&path)?;
        let parsed = parse_markdown(&text);
        let target = parsed
            .iter()
            .find(|task| task.item.id.eq_ignore_ascii_case(trimmed))
            .ok_or_else(|| format!("task {trimmed} not found in {}", path.display()))?;

        if target.item.readiness == TaskReadiness::Closed {
            return Err(format!("cannot claim closed task {}", target.item.id));
        }
        if target.item.readiness == TaskReadiness::InProgress {
            return Ok(target.item.clone());
        }

        let updated_text = replace_checkbox_on_line(&text, target.line_index, '~')
            .ok_or_else(|| format!("could not update checkbox for task {}", target.item.id))?;
        write_atomic(&path, updated_text.as_bytes())?;

        let mut claimed = target.item.clone();
        claimed.status = "in_progress".to_owned();
        claimed.readiness = TaskReadiness::InProgress;
        Ok(claimed)
    }
}

struct ParsedTask {
    line_index: usize,
    section: Option<String>,
    raw_blockers: Vec<String>,
    description: String,
    item: TaskItem,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CheckboxState {
    Open,
    InProgress,
    Deferred,
    Closed,
}

fn read_tasks_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path)
        .map_err(|err| format!("could not stat {}: {err}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{} exceeds the {} byte size limit",
            path.display(),
            MAX_FILE_BYTES
        ));
    }
    std::fs::read_to_string(path).map_err(|err| format!("could not read {}: {err}", path.display()))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("invalid tasks file path: {}", path.display()))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("TASKS.md");
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = parent.join(format!(".{file_name}.gitpane-tmp-{pid}-{nonce}"));
    std::fs::write(&tmp_path, bytes)
        .map_err(|err| format!("could not write temporary tasks file: {err}"))?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("could not replace {}: {err}", path.display()));
    }
    Ok(())
}

struct DraftTask {
    line_index: usize,
    state: CheckboxState,
    section: Option<String>,
    raw_blockers: Vec<String>,
    item: TaskItem,
}

fn parse_markdown(text: &str) -> Vec<ParsedTask> {
    let mut tasks: Vec<DraftTask> = Vec::new();
    let mut bodies: Vec<Vec<String>> = Vec::new();
    let mut current_section: Option<String> = None;
    let mut in_fence = false;
    let mut fence_marker: char = '`';
    let mut active_task: Option<usize> = None;

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = trimmed.chars().next().unwrap_or('`');
            if !in_fence {
                in_fence = true;
                fence_marker = marker;
            } else if marker == fence_marker {
                in_fence = false;
            }
            continue;
        }
        if in_fence {
            if let Some(idx) = active_task {
                bodies[idx].push(line.trim().to_owned());
            }
            continue;
        }

        if let Some(heading) = parse_section_heading(line) {
            current_section = heading;
            active_task = None;
            continue;
        }

        let leading_spaces = line.bytes().take_while(|b| *b == b' ').count();
        let starts_with_tab = line.starts_with('\t');
        if !starts_with_tab
            && leading_spaces <= 1
            && let Some((checkbox, rest)) = parse_checkbox_prefix(trimmed)
        {
            let (id, rest) = extract_task_id(rest, line_idx + 1);
            let (priority, rest) = extract_priority(rest);
            let (raw_blockers, title) = extract_dependencies(rest);
            let status = match checkbox {
                CheckboxState::Open => "open",
                CheckboxState::InProgress => "in_progress",
                CheckboxState::Deferred => "deferred",
                CheckboxState::Closed => "closed",
            };
            let item = TaskItem {
                id,
                title: title.to_owned(),
                status: status.to_owned(),
                readiness: TaskReadiness::Other,
                priority,
                issue_type: None,
                assignee: None,
                updated_at: String::new(),
                blocked_by: Vec::new(),
                dependency_count: raw_blockers.len(),
                dependent_count: 0,
                comment_count: 0,
            };
            tasks.push(DraftTask {
                line_index: line_idx,
                state: checkbox,
                section: current_section.clone(),
                raw_blockers,
                item,
            });
            bodies.push(Vec::new());
            active_task = Some(tasks.len() - 1);
            continue;
        }

        if let Some(idx) = active_task {
            if line.trim().is_empty() {
                if !bodies[idx].is_empty() {
                    bodies[idx].push(String::new());
                }
            } else if starts_with_tab || leading_spaces >= 2 {
                let dedented = if starts_with_tab {
                    line.strip_prefix('\t').unwrap_or(line)
                } else {
                    &line[2..]
                };
                bodies[idx].push(dedented.trim_end().to_owned());
            } else {
                active_task = None;
            }
        }
    }

    let closed_ids: HashSet<String> = tasks
        .iter()
        .filter(|draft| draft.state == CheckboxState::Closed)
        .map(|draft| draft.item.id.to_ascii_lowercase())
        .collect();

    let mut dependent_counts: HashMap<String, usize> = HashMap::new();
    for draft in &tasks {
        for dep in &draft.raw_blockers {
            *dependent_counts
                .entry(dep.to_ascii_lowercase())
                .or_insert(0) += 1;
        }
    }

    tasks
        .into_iter()
        .zip(bodies)
        .map(|(draft, body)| {
            let DraftTask {
                line_index,
                state,
                section,
                raw_blockers,
                mut item,
            } = draft;
            let active_blockers: Vec<String> = raw_blockers
                .iter()
                .filter(|dep| !closed_ids.contains(&dep.to_ascii_lowercase()))
                .cloned()
                .collect();
            item.readiness = match state {
                CheckboxState::Closed => TaskReadiness::Closed,
                CheckboxState::InProgress => TaskReadiness::InProgress,
                CheckboxState::Deferred => TaskReadiness::Deferred,
                CheckboxState::Open if !active_blockers.is_empty() => TaskReadiness::Blocked,
                CheckboxState::Open => TaskReadiness::Ready,
            };
            if item.readiness == TaskReadiness::Blocked {
                item.status = "blocked".to_owned();
            }
            item.blocked_by = active_blockers;
            item.dependent_count = dependent_counts
                .get(&item.id.to_ascii_lowercase())
                .copied()
                .unwrap_or(0);
            let description = body.join("\n").trim().to_owned();
            ParsedTask {
                line_index,
                section,
                raw_blockers,
                description,
                item,
            }
        })
        .collect()
}

fn parse_section_heading(line: &str) -> Option<Option<String>> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?.trim();
    if hashes == 1 || rest.is_empty() {
        Some(None)
    } else {
        Some(Some(rest.to_owned()))
    }
}

fn parse_checkbox_prefix(trimmed: &str) -> Option<(CheckboxState, &str)> {
    let rest = trimmed
        .strip_prefix("- [")
        .or_else(|| trimmed.strip_prefix("* ["))?;
    let mut chars = rest.chars();
    let marker = chars.next()?;
    if chars.next()? != ']' {
        return None;
    }
    let after = chars.as_str();
    let after = after
        .strip_prefix(' ')
        .or_else(|| after.strip_prefix('\t'))?;
    let state = match marker {
        ' ' => CheckboxState::Open,
        '~' | '/' => CheckboxState::InProgress,
        '-' => CheckboxState::Deferred,
        'x' | 'X' => CheckboxState::Closed,
        _ => return None,
    };
    Some((state, after.trim()))
}

fn extract_task_id(input: &str, line_number: usize) -> (String, &str) {
    // `[T-1] Title`
    if let Some(rest) = input.strip_prefix('[')
        && let Some((candidate, after)) = rest.split_once(']')
        && is_valid_id(candidate)
        && !is_priority_token(candidate)
    {
        return (candidate.to_owned(), after.trim_start());
    }
    // `` `T-1` Title ``
    if let Some(rest) = input.strip_prefix('`')
        && let Some((candidate, after)) = rest.split_once('`')
        && is_valid_id(candidate)
        && !is_priority_token(candidate)
    {
        return (
            candidate.to_owned(),
            after.trim_start_matches([':', ' ', '\t']),
        );
    }
    // `**T-1** Title`
    if let Some(rest) = input.strip_prefix("**")
        && let Some((candidate, after)) = rest.split_once("**")
        && is_valid_id(candidate)
        && !is_priority_token(candidate)
    {
        return (
            candidate.to_owned(),
            after.trim_start_matches([':', ' ', '\t']),
        );
    }
    // `T-1: Title` (require digit or dash/underscore so plain prose like `Note: ...` stays title)
    if let Some((token, after)) = input.split_once(':')
        && is_valid_id(token)
        && !is_priority_token(token)
        && token
            .chars()
            .any(|c| c.is_ascii_digit() || c == '-' || c == '_')
        && after.starts_with(char::is_whitespace)
    {
        return (token.to_owned(), after.trim_start());
    }
    (format!("L{line_number}"), input)
}

fn is_valid_id(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.len() <= 32
        && candidate
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn is_priority_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() == 2 && matches!(bytes[0], b'P' | b'p') && matches!(bytes[1], b'0'..=b'4')
}

fn extract_priority(input: &str) -> (Option<i32>, &str) {
    if let Some(rest) = input.strip_prefix('[')
        && let Some((token, after)) = rest.split_once(']')
        && is_priority_token(token)
    {
        let p = i32::from(token.as_bytes()[1] - b'0');
        return (Some(p), after.trim_start());
    }
    let mut parts = input.splitn(2, char::is_whitespace);
    if let (Some(first), Some(rest)) = (parts.next(), parts.next())
        && is_priority_token(first)
    {
        let p = i32::from(first.as_bytes()[1] - b'0');
        return (Some(p), rest.trim_start());
    }
    (None, input)
}

fn extract_dependencies(input: &str) -> (Vec<String>, &str) {
    let lower = input.to_ascii_lowercase();
    for needle in ["(blocked_by:", "(depends_on:", "(depends:"] {
        if let Some(start) = lower.find(needle)
            && let Some(rel_end) = input[start..].find(')')
        {
            let inner = &input[start + needle.len()..start + rel_end];
            let deps = parse_dep_list(inner);
            let before = input[..start].trim_end();
            return (deps, before);
        }
    }
    for needle in ["blocked_by:", "depends_on:", "depends:"] {
        if let Some(start) = lower.find(needle) {
            let inner = &input[start + needle.len()..];
            let deps = parse_dep_list(inner);
            let before = input[..start].trim_end_matches(|c: char| c.is_whitespace() || c == '(');
            return (deps, before);
        }
    }
    (Vec::new(), input.trim())
}

fn parse_dep_list(raw: &str) -> Vec<String> {
    raw.split([',', ' ', '\t'])
        .map(|tok| tok.trim_matches(|c: char| matches!(c, '[' | ']' | '`' | ')')))
        .filter(|tok| is_valid_id(tok))
        .map(str::to_owned)
        .collect()
}

fn replace_checkbox_on_line(text: &str, target_line: usize, new_marker: char) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut replaced = false;
    for (idx, chunk) in text.split_inclusive('\n').enumerate() {
        if idx == target_line {
            let open_bracket = chunk.find('[')?;
            let bytes = chunk.as_bytes();
            if bytes.get(open_bracket + 2) != Some(&b']') {
                return None;
            }
            out.push_str(&chunk[..open_bracket + 1]);
            out.push(new_marker);
            out.push_str(&chunk[open_bracket + 2..]);
            replaced = true;
        } else {
            out.push_str(chunk);
        }
    }
    replaced.then_some(out)
}

fn matches_filter(readiness: TaskReadiness, filter: TaskFilter) -> bool {
    match filter {
        TaskFilter::Active => readiness != TaskReadiness::Closed,
        TaskFilter::Ready => readiness == TaskReadiness::Ready,
        TaskFilter::All => true,
        TaskFilter::Closed => readiness == TaskReadiness::Closed,
    }
}

fn sort_items(items: &mut [TaskItem]) {
    items.sort_by_key(|item| (item.readiness.sort_rank(), item.priority.unwrap_or(99)));
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    const SAMPLE_MD: &str = "\
# Project Tasks

## Core
- [ ] [T-1] P1 Add streaming parser
  Design: read JSONL line by line
  - [ ] Nested checklist stays in description
- [~] `T-2` P0 Wire worktree badges
- [ ] T-3: P2 Connect UI panel (blocked_by: T-1, T-0)
- [x] **T-0** Scaffold module

```markdown
- [ ] [FAKE-1] Inside fenced code block must be ignored
```

- [-] [T-4] Deferred polish
- [ ] Plain task without explicit id
";

    #[test]
    fn detect_finds_root_and_dot_tasks_markdown_files() {
        let tmp = TempDir::new().unwrap();
        let provider = MarkdownProvider;
        assert!(!provider.detect(tmp.path()));

        std::fs::create_dir(tmp.path().join(".tasks")).unwrap();
        std::fs::write(tmp.path().join(".tasks/TASKS.md"), "- [ ] Hello\n").unwrap();
        assert!(provider.detect(tmp.path()));
        assert_eq!(
            MarkdownProvider::locate_file(tmp.path()),
            Some(tmp.path().join(".tasks/TASKS.md"))
        );

        std::fs::write(tmp.path().join("TASKS.md"), "- [ ] Root wins\n").unwrap();
        assert_eq!(
            MarkdownProvider::locate_file(tmp.path()),
            Some(tmp.path().join("TASKS.md"))
        );
    }

    #[test]
    fn list_parses_readiness_priorities_blockers_and_ignores_code_fences() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("TASKS.md"), SAMPLE_MD).unwrap();
        let provider = MarkdownProvider;

        let all = provider.list(tmp.path(), TaskFilter::All).unwrap();
        assert_eq!(all.provider, "markdown");
        let summary: Vec<(&str, TaskReadiness, Option<i32>)> = all
            .items
            .iter()
            .map(|t| (t.id.as_str(), t.readiness, t.priority))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("T-1", TaskReadiness::Ready, Some(1)),
                ("L16", TaskReadiness::Ready, None),
                ("T-2", TaskReadiness::InProgress, Some(0)),
                ("T-3", TaskReadiness::Blocked, Some(2)),
                ("T-4", TaskReadiness::Deferred, None),
                ("T-0", TaskReadiness::Closed, None),
            ]
        );
        // T-0 is already closed so only T-1 remains in T-3's active blockers.
        let t3 = all.items.iter().find(|t| t.id == "T-3").unwrap();
        assert_eq!(t3.title, "Connect UI panel");
        assert_eq!(t3.blocked_by, vec!["T-1"]);

        // Ready filter returns only unblocked open tasks.
        let ready = provider.list(tmp.path(), TaskFilter::Ready).unwrap();
        let ready_ids: Vec<&str> = ready.items.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ready_ids, vec!["T-1", "L16"]);

        // Closed filter returns only closed tasks.
        let closed = provider.list(tmp.path(), TaskFilter::Closed).unwrap();
        assert_eq!(closed.items.len(), 1);
        assert_eq!(closed.items[0].id, "T-0");
    }

    #[test]
    fn detail_includes_indented_body_section_and_dependency_graph() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("TASKS.md"), SAMPLE_MD).unwrap();
        let provider = MarkdownProvider;

        let t1 = provider.detail(tmp.path(), "T-1").unwrap();
        assert_eq!(t1.labels, vec!["Core"]);
        assert!(t1.description.contains("Design: read JSONL line by line"));
        assert!(
            t1.description
                .contains("- [ ] Nested checklist stays in description")
        );
        assert_eq!(t1.dependents.len(), 1);
        assert_eq!(t1.dependents[0].id, "T-3");

        let t3 = provider.detail(tmp.path(), "T-3").unwrap();
        assert_eq!(t3.dependencies.len(), 2);
        assert_eq!(t3.dependencies[0].id, "T-1");
        assert_eq!(t3.dependencies[1].id, "T-0");
        assert_eq!(t3.dependencies[1].status, "closed");
    }

    #[test]
    fn claim_updates_checkbox_in_place_and_rejects_closed_tasks() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("TASKS.md");
        std::fs::write(&path, "- [ ] [T-1] P1 First task\r\n- [x] [T-0] Done\r\n").unwrap();
        let provider = MarkdownProvider;

        let claimed = provider.claim(tmp.path(), "T-1").unwrap();
        assert_eq!(claimed.id, "T-1");
        assert_eq!(claimed.readiness, TaskReadiness::InProgress);

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert_eq!(on_disk, "- [~] [T-1] P1 First task\r\n- [x] [T-0] Done\r\n");

        let err = provider.claim(tmp.path(), "T-0").unwrap_err();
        assert!(err.contains("cannot claim closed task"), "{err}");
    }
}

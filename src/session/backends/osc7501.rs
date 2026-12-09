//! Opt-in OSC 7501 Program Status Protocol emission (`[session] emit_osc7501`).
//!
//! Wire grammar (Program Status Protocol v1):
//! `ESC ] 7501 ; state=<state>:app=gitpane[:msg=<base64>] ESC \`
//!
//! Values are strictly sanitized before base64 encoding, and nothing is written
//! unless emission is explicitly opted in AND stdout is a TTY.

use std::io::{IsTerminal, Write};

use super::types::AgentState;

const MAX_MSG_BYTES: usize = 120;

/// Sanitize display text for OSC 7501 `msg` before base64 encoding: drop
/// control bytes (C0, DEL, C1), BiDi overrides, and delimiter punctuation
/// (`:`, `;`, `=`), collapse whitespace, and cap UTF-8 byte length.
pub(crate) fn sanitize_message(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        let cp = ch as u32;
        let is_c1 = (0x80..=0x9f).contains(&cp);
        let is_bidi = matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if ch.is_control() || is_c1 || is_bidi || matches!(ch, ':' | ';' | '=') {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            continue;
        }
        if out.len() + ch.len_utf8() > MAX_MSG_BYTES {
            break;
        }
        out.push(ch);
        prev_space = false;
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Format an OSC 7501 escape sequence with base64-encoded `msg` (when present)
/// and ST (`ESC \`) terminator.
pub(crate) fn format_sequence(state: AgentState, message: Option<&str>) -> String {
    match message.and_then(sanitize_message) {
        Some(clean) => {
            let encoded = crate::app::base64_encode(clean.as_bytes());
            format!(
                "\x1b]7501;state={}:app=gitpane:msg={encoded}\x1b\\",
                state.as_str()
            )
        }
        None => format!("\x1b]7501;state={}:app=gitpane\x1b\\", state.as_str()),
    }
}

/// Emit an OSC 7501 status sequence to stdout when opted in and stdout is a TTY.
pub(crate) fn emit(enabled: bool, state: AgentState, message: Option<&str>) {
    if !enabled || !std::io::stdout().is_terminal() {
        return;
    }
    let seq = format_sequence(state, message);
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(seq.as_bytes());
    let _ = stdout.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_controls_delimiters_and_caps_utf8_bytes() {
        assert_eq!(
            sanitize_message("git push\x1b[31m\x07:foo;bar=baz\u{202e}\nnext"),
            Some("git push [31m foo bar baz next".into())
        );
        assert_eq!(sanitize_message("  \x1b\x07:;=\n  "), None);
        let long = "é".repeat(100);
        let capped = sanitize_message(&long).unwrap();
        assert!(capped.len() <= MAX_MSG_BYTES);
        assert!(capped.is_char_boundary(capped.len()));
    }

    #[test]
    fn formats_valid_osc7501_with_base64_msg_and_st_terminator() {
        let idle = format_sequence(AgentState::Idle, None);
        assert_eq!(idle, "\x1b]7501;state=idle:app=gitpane\x1b\\");

        let working = format_sequence(AgentState::Working, Some("git push"));
        assert_eq!(
            working,
            "\x1b]7501;state=working:app=gitpane:msg=Z2l0IHB1c2g=\x1b\\"
        );
        // No raw control chars other than leading ESC and trailing ESC.
        assert_eq!(working.matches('\x1b').count(), 2);
        assert!(!working.contains('\x07'));
    }
}

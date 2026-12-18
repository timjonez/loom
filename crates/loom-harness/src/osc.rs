//! The Program Status Protocol (OSC 7501), which claude, opencode and agy all
//! use to report whether they are working, idle or waiting on the user.
//! See <https://www.superlogical.com/rex/docs/build/program-status>.

use loom_core::models::SessionStatus;
use vte::{Params, Perform};

/// Maps a reported `state` to a session status. `clear` and unknown states
/// map to `None`. `error` means the harness hit a failure it can't get past
/// on its own, so it waits on the user like `blocked`.
pub fn status_for_state(state: &str) -> Option<SessionStatus> {
    match state {
        "working" => Some(SessionStatus::Working),
        "blocked" | "error" => Some(SessionStatus::NeedsYou),
        "idle" | "done" => Some(SessionStatus::Idle),
        _ => None,
    }
}

/// Parses the body of an OSC 7501 report (`7501;state=working:app=claude`).
/// Only reports for the root record (no `id`) are returned, since a
/// program's child records don't describe the program itself.
pub fn parse_osc7501_payload(payload: &str) -> Option<SessionStatus> {
    let body = payload.strip_prefix("7501;")?;
    let mut state = None;
    for pair in body.split(':') {
        match pair.split_once('=') {
            Some(("state", v)) => state = Some(v),
            Some(("id", v)) if !v.is_empty() => return None,
            _ => {}
        }
    }
    status_for_state(state?)
}

/// The `app` of a root OSC 7501 report. `None` when the report isn't a
/// valid root report; `Some(None)` when it is but names no app (each report
/// replaces its record, so the app is gone), including `state=clear`.
pub fn parse_osc7501_app(payload: &str) -> Option<Option<String>> {
    let body = payload.strip_prefix("7501;")?;
    let (mut state, mut app) = (None, None);
    for pair in body.split(':') {
        match pair.split_once('=') {
            Some(("state", v)) => state = Some(v.trim()),
            Some(("app", v)) => app = Some(v.trim()),
            Some(("id", v)) if !v.is_empty() => return None,
            _ => {}
        }
    }
    let state = state?;
    if state != "clear" && status_for_state(state).is_none() {
        return None;
    }
    let valid = |a: &&str| {
        (1..=32).contains(&a.len())
            && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
    };
    Some(if state == "clear" { None } else { app.filter(valid).map(str::to_string) })
}

/// An OSC 7501 event seen in a terminal output stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Osc7501Event {
    /// A root program status report (`state=working`, `state=blocked`, ...).
    Status(SessionStatus),
    /// The root record's `app` after a report, `None` once it has none.
    App(Option<String>),
    /// A shell prompt began (OSC 133 `A`), so the last program has ended.
    PromptStart,
    /// A feature-detection query (`ESC ] 7501 ; ? BEL/ST`).
    Query { bell_terminated: bool },
}

/// Response to an OSC 7501 feature-detection query (`ESC ] 7501 ; ?`),
/// advertising the states and blocked kinds Loom handles and matching the
/// query's terminator (BEL or ST).
pub fn osc7501_query_response(bell_terminated: bool) -> &'static [u8] {
    if bell_terminated {
        b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x07"
    } else {
        b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\"
    }
}

/// Streaming parser that extracts OSC 7501 events across arbitrary chunks.
pub struct Osc7501StreamParser {
    parser: vte::Parser,
    events: Vec<Osc7501Event>,
}

impl Default for Osc7501StreamParser {
    fn default() -> Self {
        Self {
            parser: vte::Parser::new(),
            events: Vec::new(),
        }
    }
}

impl Osc7501StreamParser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Osc7501Event> {
        let mut sink = OscSink {
            out: &mut self.events,
        };
        self.parser.advance(&mut sink, bytes);
        std::mem::take(&mut self.events)
    }
}

struct OscSink<'a> {
    out: &'a mut Vec<Osc7501Event>,
}

impl Perform for OscSink<'_> {
    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        if params.len() >= 2 && params[0] == b"133" && params[1].first() == Some(&b'A') {
            self.out.push(Osc7501Event::PromptStart);
            return;
        }
        if params.len() < 2 || params[0] != b"7501" {
            return;
        }
        if params.len() == 2 && params[1] == b"?" {
            self.out.push(Osc7501Event::Query { bell_terminated });
            return;
        }
        let joined = params
            .iter()
            .map(|p| String::from_utf8_lossy(p))
            .collect::<Vec<_>>()
            .join(";");
        if let Some(status) = parse_osc7501_payload(&joined) {
            self.out.push(Osc7501Event::Status(status));
        }
        if let Some(app) = parse_osc7501_app(&joined) {
            self.out.push(Osc7501Event::App(app));
        }
    }

    fn print(&mut self, _c: char) {}
    fn execute(&mut self, _byte: u8) {}
    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
    fn csi_dispatch(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, _byte: u8) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc7501_across_chunks() {
        let mut parser = Osc7501StreamParser::default();
        assert!(parser.feed(b"hello \x1b]7501;state=work").is_empty());
        assert_eq!(
            parser.feed(b"ing:app=claude-code\x07world"),
            vec![
                Osc7501Event::Status(SessionStatus::Working),
                Osc7501Event::App(Some("claude-code".into())),
            ]
        );
        assert_eq!(
            parser.feed(b"\x1b]7501;state=blocked:kind=permission:msg=QWxsb3c=\x1b\\"),
            vec![Osc7501Event::Status(SessionStatus::NeedsYou), Osc7501Event::App(None)]
        );
        assert_eq!(
            parser.feed(b"\x1b]7501;state=done:app=opencode\x07"),
            vec![
                Osc7501Event::Status(SessionStatus::Idle),
                Osc7501Event::App(Some("opencode".into())),
            ]
        );
    }

    #[test]
    fn detects_osc7501_queries_with_terminator() {
        let mut parser = Osc7501StreamParser::default();
        assert!(parser.feed(b"\x1b]7501;").is_empty());
        assert_eq!(
            parser.feed(b"?\x07"),
            vec![Osc7501Event::Query {
                bell_terminated: true
            }]
        );
        assert_eq!(
            parser.feed(b"\x1b]7501;?\x1b\\"),
            vec![Osc7501Event::Query {
                bell_terminated: false
            }]
        );
        assert!(osc7501_query_response(true).ends_with(b"\x07"));
        assert!(osc7501_query_response(false).ends_with(b"\x1b\\"));
    }

    #[test]
    fn ignores_child_records_and_unknown_states() {
        assert_eq!(parse_osc7501_payload("7501;state=working:id=build/test"), None);
        assert_eq!(parse_osc7501_payload("7501;state=clear"), None);
        assert_eq!(parse_osc7501_payload("7501;?"), None);
        assert_eq!(
            parse_osc7501_payload("7501;id=:state=idle"),
            Some(SessionStatus::Idle)
        );
    }

    #[test]
    fn reads_root_app_and_clears_it() {
        assert_eq!(
            parse_osc7501_app("7501;state=idle:app=antigravity"),
            Some(Some("antigravity".into()))
        );
        assert_eq!(parse_osc7501_app("7501;state=working"), Some(None));
        assert_eq!(parse_osc7501_app("7501;state=clear"), Some(None));
        assert_eq!(parse_osc7501_app("7501;state=working:id=sub:app=x"), None);
        assert_eq!(parse_osc7501_app("7501;state=bogus:app=x"), None);
        assert_eq!(parse_osc7501_app("7501;state=idle:app=a b"), Some(None));
    }

    #[test]
    fn detects_shell_prompt_start() {
        let mut parser = Osc7501StreamParser::default();
        assert_eq!(
            parser.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07"),
            vec![Osc7501Event::PromptStart]
        );
    }
}

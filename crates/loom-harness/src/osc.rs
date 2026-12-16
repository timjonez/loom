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

/// Streaming parser that extracts OSC 7501 statuses across arbitrary chunks.
pub struct Osc7501StreamParser {
    parser: vte::Parser,
    events: Vec<SessionStatus>,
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
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SessionStatus> {
        let mut sink = OscSink {
            out: &mut self.events,
        };
        self.parser.advance(&mut sink, bytes);
        std::mem::take(&mut self.events)
    }
}

struct OscSink<'a> {
    out: &'a mut Vec<SessionStatus>,
}

impl Perform for OscSink<'_> {
    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        if params.len() < 2 || params[0] != b"7501" {
            return;
        }
        let joined = params
            .iter()
            .map(|p| String::from_utf8_lossy(p))
            .collect::<Vec<_>>()
            .join(";");
        if let Some(status) = parse_osc7501_payload(&joined) {
            self.out.push(status);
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
            vec![SessionStatus::Working]
        );
        assert_eq!(
            parser.feed(b"\x1b]7501;state=blocked:kind=permission:msg=QWxsb3c=\x1b\\"),
            vec![SessionStatus::NeedsYou]
        );
        assert_eq!(parser.feed(b"\x1b]7501;state=done\x07"), vec![SessionStatus::Idle]);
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
}

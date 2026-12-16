//! Text for posting a session's outcome to its ticket.

use serde_json::Value;
use std::path::Path;

/// The last thing the agent said in a Claude Code transcript
/// (`~/.claude/projects/<project>/<session-id>.jsonl`).
pub fn last_claude_reply(claude_dir: &Path, session_id: &str) -> Option<String> {
    let projects = std::fs::read_dir(claude_dir.join("projects")).ok()?;
    let file = projects
        .flatten()
        .map(|p| p.path().join(format!("{session_id}.jsonl")))
        .find(|p| p.is_file())?;
    let text = std::fs::read_to_string(file).ok()?;
    text.lines().rev().find_map(assistant_text)
}

fn assistant_text(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v["type"] != "assistant" {
        return None;
    }
    let parts: Vec<&str> = v["message"]["content"]
        .as_array()?
        .iter()
        .filter(|c| c["type"] == "text")
        .filter_map(|c| c["text"].as_str())
        .collect();
    let joined = parts.join("\n\n");
    (!joined.trim().is_empty()).then(|| joined.trim().to_string())
}

/// The end of a terminal's text, trimmed of blank lines, as a code block.
pub fn terminal_excerpt(text: &str) -> Option<String> {
    let trimmed = text.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return None;
    }
    Some(format!("```\n{trimmed}\n```"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_last_assistant_text() {
        let dir = std::env::temp_dir().join(format!("loom-summary-{}", std::process::id()));
        let proj = dir.join("projects").join("-repo");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join("abc.jsonl"),
            concat!(
                r#"{"type":"user","message":{"content":"hi"}}"#, "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"First"}]}}"#, "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done: fixed it"},{"type":"tool_use","name":"Bash"}]}}"#, "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read"}]}}"#, "\n",
            ),
        )
        .unwrap();
        assert_eq!(last_claude_reply(&dir, "abc").as_deref(), Some("Done: fixed it"));
        assert_eq!(last_claude_reply(&dir, "missing"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn excerpt_skips_blank_screens() {
        assert_eq!(terminal_excerpt("\n\n  \n"), None);
        assert_eq!(terminal_excerpt("\nok\n\n").as_deref(), Some("```\nok\n```"));
    }
}

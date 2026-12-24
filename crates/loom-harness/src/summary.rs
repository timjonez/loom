//! Text for posting a session's outcome to its ticket.

/// The end of a terminal's text, trimmed of blank lines, as a code block.
pub fn terminal_excerpt(text: &str) -> Option<String> {
    let trimmed = text.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return None;
    }
    Some(format!("```\n{trimmed}\n```"))
}

/// How many lines from the end of the terminal a summary includes.
pub const SUMMARY_LINES: usize = 40;

/// The comment posted to a ticket for a session, given its terminal text.
pub fn summary_comment(title: &str, terminal: Option<&str>) -> String {
    let body = terminal
        .and_then(terminal_excerpt)
        .unwrap_or_else(|| format!("Session '{title}' finished."));
    format!("**Loom Session ({title})**\n\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_includes_output_or_says_it_finished() {
        assert_eq!(summary_comment("T", Some("ok\n")), "**Loom Session (T)**\n\n```\nok\n```");
        assert_eq!(summary_comment("T", Some("\n")), "**Loom Session (T)**\n\nSession 'T' finished.");
        assert_eq!(summary_comment("T", None), "**Loom Session (T)**\n\nSession 'T' finished.");
    }

    #[test]
    fn excerpt_skips_blank_screens() {
        assert_eq!(terminal_excerpt("\n\n  \n"), None);
        assert_eq!(terminal_excerpt("\nok\n\n").as_deref(), Some("```\nok\n```"));
    }
}

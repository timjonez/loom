//! Text for posting a session's outcome to its ticket.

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
    fn excerpt_skips_blank_screens() {
        assert_eq!(terminal_excerpt("\n\n  \n"), None);
        assert_eq!(terminal_excerpt("\nok\n\n").as_deref(), Some("```\nok\n```"));
    }
}

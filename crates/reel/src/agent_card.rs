//! The agent card: the shortest complete story about `reel`, in the shape a
//! harness that loads skills already accepts — a header with `name` and
//! `description`, then the body. An agent in a shell reads it instead of
//! paying for any MCP schema in its context (design section 9, "shell only").
//! The `reel --agent-card` command prints it unchanged.

/// The card, embedded at compile time so the binary never reads a file.
pub const AGENT_CARD: &str = include_str!("../agent-card.md");

/// The budget the design puts on the card: 400 tokens, measured as at most
/// 1,600 characters.
pub const MAX_CHARS: usize = 1600;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_stays_under_the_token_budget() {
        let count = AGENT_CARD.chars().count();
        assert!(
            count <= MAX_CHARS,
            "the agent card is {count} characters, over the {MAX_CHARS} budget"
        );
    }

    #[test]
    fn the_card_opens_with_a_name_and_a_description() {
        let head = AGENT_CARD.lines().take(4).collect::<Vec<_>>().join("\n");
        assert!(
            head.starts_with("---"),
            "the card must open with a header: {head}"
        );
        assert!(
            head.contains("name:"),
            "the header must carry a name: {head}"
        );
        assert!(
            head.contains("description:"),
            "the header must carry a description: {head}"
        );
    }

    #[test]
    fn the_card_names_the_schema_command() {
        assert!(AGENT_CARD.contains("reel schema"));
    }
}

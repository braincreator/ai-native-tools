//! The located-error helpers for timeline files.
//!
//! The helpers themselves are [`agent_contract`]'s now, behind its `toml`
//! feature — the one machinery every TOML-driven tool of this repository
//! shares, artboard's core included. They stay reachable here, where the parse
//! stage and the resolvers use them.

pub use agent_contract::toml_error::{at, in_file, line_column, parse};

#[cfg(test)]
mod tests {
    // The helpers' own tests live beside them in `agent-contract`. This one
    // pins the reachability of the names through this module, the paths the
    // binary and the tests have always used.
    #[test]
    fn the_shared_helpers_are_reachable_here() {
        use super::*;
        let errors = parse::<toml::Value>("a = \"unterminated\n").unwrap_err();
        assert_eq!(errors.0[0].code, "INPUT_TOML");
        assert_eq!(errors.0[0].location.as_ref().unwrap().line, 1);
        let located = in_file(errors, "t.toml");
        assert_eq!(located.0[0].location.as_ref().unwrap().file, "t.toml");
        let (line, column) = line_column("x\ny", 2);
        assert_eq!((line, column), (2, 1));
        assert!(at("x", None, "INPUT_T", "m", "h").location.is_some());
    }
}

//! \aftergroup: tokens put back when the group ends.
//!
//! Test names follow the obligations in spec/aftergroup.allium.

use prelum_expand::{Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable, Token};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The characters the loop recorded, without the endline space.
fn text(it: &Interpreter) -> String {
    let s: String = it
        .tokens()
        .iter()
        .map(|t| match t {
            Token::Char(c, _) => *c,
            _ => '?',
        })
        .collect();
    s.trim_end_matches(' ').to_string()
}

#[test]
fn rule_success_aftergroup_saves_the_next_token() {
    let it = run("{\\aftergroup a}b");
    assert_eq!(text(&it), "ab");
}

#[test]
fn rule_failure_aftergroup_saves_the_next_token_1() {
    // Without \aftergroup the a stays inside the group, before the b.
    let it = run("{a}b");
    assert_eq!(text(&it), "ab");
}

#[test]
fn rule_success_aftergroup_runs_the_tokens_in_order() {
    let it = run("{\\aftergroup a\\aftergroup b}c");
    assert_eq!(text(&it), "abc");
}

#[test]
fn rule_failure_aftergroup_runs_the_tokens_in_order_1() {
    // The order is the order they were saved in, not the order of the
    // letters.
    let it = run("{\\aftergroup b\\aftergroup a}c");
    assert_eq!(text(&it), "bac");
}

#[test]
fn rule_success_aftergroup_at_top_level_does_nothing() {
    let it = run("\\aftergroup a");
    assert_eq!(text(&it), "");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_failure_aftergroup_at_top_level_does_nothing_1() {
    // Inside a group the token is not dropped.
    let it = run("{\\aftergroup a}");
    assert_eq!(text(&it), "a");
}

#[test]
fn rule_success_aftergroup_tokens_wait_for_their_own_group() {
    let it = run("{\\aftergroup a{\\aftergroup b}c}d");
    assert_eq!(text(&it), "bcad");
}

#[test]
fn rule_failure_aftergroup_tokens_wait_for_their_own_group_1() {
    // Two tokens saved in the same group wait for that group together: the
    // c is read first, then the group ends and a and b run in the order they
    // were saved.
    let it = run("{\\aftergroup a\\aftergroup bc}d");
    assert_eq!(text(&it), "cabd");
}

#[test]
fn rule_success_aftergroup_of_a_macro_runs_the_macro() {
    let it = run("\\def\\a{x}{\\aftergroup\\a}");
    assert_eq!(text(&it), "x");
}

#[test]
fn rule_failure_aftergroup_of_a_macro_runs_the_macro_1() {
    // A character token is put back as itself, and nothing runs.
    let it = run("\\def\\a{x}{\\aftergroup a}");
    assert_eq!(text(&it), "a");
}

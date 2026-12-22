//! \afterassignment: one token put back after the next assignment.
//!
//! Test names follow the obligations in spec/afterassignment.allium.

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
fn rule_success_afterassignment_saves_the_next_token() {
    // The a is read and put aside, then the count is set, then the a runs.
    let it = run("\\afterassignment a\\count0=1");
    assert_eq!(text(&it), "a");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_failure_afterassignment_saves_the_next_token_1() {
    // No token follows: nothing is saved and the run ends normally.
    let it = run("\\afterassignment");
    assert_eq!(text(&it), "");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_success_afterassignment_runs_after_the_assignment() {
    // The assignment has taken effect when the token runs, so \a sees 5.
    let it = run("\\def\\a{\\the\\count0}\\afterassignment\\a\\count0=5");
    assert_eq!(text(&it), "5");
}

#[test]
fn rule_failure_afterassignment_runs_after_the_assignment_1() {
    // No assignment follows, so the saved token never runs.
    let it = run("\\def\\a{x}\\afterassignment\\a b");
    assert_eq!(text(&it), "b");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_success_afterassignment_waits_for_an_assignment() {
    // The b is a character, not an assignment: it is printed while the a
    // waits, and the a runs after \count0=1.  The space before the b is the
    // space after the saved a, which get_token does not skip.
    let it = run("\\afterassignment a b\\count0=1");
    assert_eq!(text(&it), " ba");
}

#[test]
fn rule_failure_afterassignment_waits_for_an_assignment_1() {
    // \relax is a command but not an assignment, so it does not claim the
    // token either; with no assignment after it the a is dropped.
    let it = run("\\afterassignment a\\relax");
    assert_eq!(text(&it), "");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_success_afterassignment_keeps_only_the_latest_token() {
    // after_token is one halfword: the second \afterassignment replaces the
    // first, and only the b runs.
    let it = run("\\afterassignment a\\afterassignment b\\count0=1");
    assert_eq!(text(&it), "b");
}

#[test]
fn rule_failure_afterassignment_keeps_only_the_latest_token_1() {
    // One \afterassignment, one token: the a is the one that runs.
    let it = run("\\afterassignment a\\count0=1");
    assert_eq!(text(&it), "a");
}

#[test]
fn rule_success_afterassignment_is_not_group_scoped() {
    // after_token is not saved or restored, so the token set inside the group
    // runs after an assignment outside it.
    let it = run("{\\afterassignment a}\\count0=1");
    assert_eq!(text(&it), "a");
}

#[test]
fn rule_failure_afterassignment_is_not_group_scoped_1() {
    // An assignment inside the group claims the token first, so the outer
    // assignment does not run it a second time.
    let it = run("{\\afterassignment a\\count0=1}\\count1=1");
    assert_eq!(text(&it), "a");
}

#[test]
fn a_definition_claims_the_token_too() {
    // \def is an assignment case of main_control, so it takes the hook.
    let it = run("\\def\\a{x}\\afterassignment\\a\\def\\b{y}");
    assert_eq!(text(&it), "x");
}

//! \noexpand: the next token is returned without expanding.
//!
//! Test names follow the obligations in spec/noexpand.allium.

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

// ----------------------------------------------------------------
// The marker
// ----------------------------------------------------------------

#[test]
fn rule_success_noexpand_suppresses_one_expansion() {
    let it = run("\\def\\a{x}\\edef\\b{\\noexpand\\a}\\show\\b");
    assert_eq!(it.transcript(), "> \\b=macro:\n->\\a .\n");
}

#[test]
fn rule_failure_noexpand_suppresses_one_expansion_1() {
    // Without the marker the body is the expansion.
    let it = run("\\def\\a{x}\\edef\\b{\\a}\\show\\b");
    assert_eq!(it.transcript(), "> \\b=macro:\n->x.\n");
}

#[test]
fn rule_success_noexpand_marks_only_one_token() {
    let it = run("\\def\\a{x}\\edef\\c{\\noexpand\\a\\a}\\show\\c");
    assert_eq!(it.transcript(), "> \\c=macro:\n->\\a x.\n");
}

#[test]
fn rule_failure_noexpand_marks_only_one_token_1() {
    // A marker in the middle covers the call that follows it, not the one
    // before.
    let it = run("\\def\\a{x}\\edef\\c{\\a\\noexpand\\a}\\show\\c");
    assert_eq!(it.transcript(), "> \\c=macro:\n->x\\a .\n");
}

#[test]
fn rule_success_noexpand_of_a_character_changes_nothing() {
    let it = run("\\edef\\d{\\noexpand a}\\show\\d");
    assert_eq!(it.transcript(), "> \\d=macro:\n->a.\n");
}

#[test]
fn rule_failure_noexpand_of_a_character_changes_nothing_1() {
    // A control sequence is not inserted as a character.
    let it = run("\\edef\\d{\\noexpand\\a}\\show\\d");
    assert_eq!(it.transcript(), "> \\d=macro:\n->\\a .\n");
}

#[test]
fn rule_success_noexpand_marker_survives_a_pushback() {
    // \expandafter runs \noexpand first, so the marker is already in the
    // input when \ifx is pushed back in front of it.  The protected \a is
    // undefined, so the marker makes it the special \relax of
    // tex.web:7513 and it is not equal to the \a that follows: pdftex
    // prints F.
    let it = run("\\edef\\y{\\expandafter\\ifx\\noexpand\\a\\a T\\else F\\fi}\\show\\y");
    assert_eq!(it.transcript(), "> \\y=macro:\n->F.\n");
    // A token that does not expand keeps its meaning: \relax is not
    // turned into the special one, so the two are equal.
    let it = run("\\edef\\z{\\expandafter\\ifx\\noexpand\\relax\\relax T\\else F\\fi}\\show\\z");
    assert_eq!(it.transcript(), "> \\z=macro:\n->T.\n");
}

#[test]
fn rule_failure_noexpand_marker_survives_a_pushback_1() {
    // Nothing is pushed back between the marker and its token, so the
    // definition scan reads the marker with the token and stores the token.
    let it = run("\\edef\\y{\\noexpand\\a}\\show\\y");
    assert_eq!(it.transcript(), "> \\y=macro:\n->\\a .\n");
}

#[test]
fn rule_success_noexpand_is_not_expanded_by_def() {
    // \def copies its body, so the primitive is part of it.
    let it = run("\\def\\e{\\noexpand\\a}\\show\\e");
    assert_eq!(it.transcript(), "> \\e=macro:\n->\\noexpand \\a .\n");
}

#[test]
fn rule_failure_noexpand_is_not_expanded_by_def_1() {
    // \edef does expand it, so the body is the token it protected.
    let it = run("\\edef\\e{\\noexpand\\a}\\show\\e");
    assert_eq!(it.transcript(), "> \\e=macro:\n->\\a .\n");
}

#[test]
fn rule_success_noexpand_protects_a_primitive() {
    let it = run("\\edef\\f{\\noexpand\\the}\\show\\f");
    assert_eq!(it.transcript(), "> \\f=macro:\n->\\the .\n");
}

#[test]
fn rule_failure_noexpand_protects_a_primitive_1() {
    // Only the protected token is kept; the 0 that follows is a character.
    let it = run("\\edef\\f{\\noexpand\\count0}\\show\\f");
    assert_eq!(it.transcript(), "> \\f=macro:\n->\\count 0.\n");
}

#[test]
fn rule_success_noexpand_of_nothing_is_harmless() {
    let it = run("\\message{x}\\noexpand");
    assert_eq!(it.transcript(), "x");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_noexpand_of_nothing_is_harmless_1() {
    // With a token to mark, the run goes on and the call is performed.
    let it = run("\\def\\a{x}\\noexpand\\a");
    assert_eq!(text(&it), "x");
}

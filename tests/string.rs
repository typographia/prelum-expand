//! `\\string`: one token as the characters that print it.
//!
//! Test names follow the obligations in spec/string.allium.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

// ----------------------------------------------------------------
// The characters
// ----------------------------------------------------------------

#[test]
fn rule_success_escapechar_starts_the_name() {
    let it = run("\\escapechar=65 \\message{[\\string\\a]}");
    assert_eq!(it.transcript(), "[Aa]");
}

#[test]
fn rule_failure_escapechar_starts_the_name_1() {
    // A negative escape character is not printed.
    let it = run("\\escapechar=-1 \\message{[\\string\\a]}");
    assert_eq!(it.transcript(), "[a]");
}

#[test]
fn rule_success_escapechar_outside_the_byte_range_prints_nothing() {
    let it = run("\\escapechar=256 \\message{[\\string\\a]}");
    assert_eq!(it.transcript(), "[a]");
}

#[test]
fn rule_failure_escapechar_outside_the_byte_range_prints_nothing_1() {
    // 255 is the last byte inside the range, and is printed: the escape
    // character goes through `print_char`, so a byte with no visible glyph
    // comes out in TeX's `^^` notation (tex.web:1483).
    let it = run("\\escapechar=255 \\message{[\\string\\a]}");
    assert_eq!(it.transcript(), "[^^ffa]");
}

#[test]
fn rule_success_string_of_a_character_is_an_other_character() {
    let it = run("\\message{[\\string a][\\string1][\\string#]}");
    assert_eq!(it.transcript(), "[a][1][#]");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_string_of_a_character_is_an_other_character_1() {
    // A control sequence is not a character: it keeps its escape.
    let it = run("\\message{[\\string\\a]}");
    assert_eq!(it.transcript(), "[\\a]");
}

#[test]
fn rule_success_string_of_a_control_sequence_is_backslash_and_name() {
    let it = run("\\def\\foo{x}\\message{[\\string\\foo]}");
    assert_eq!(it.transcript(), "[\\foo]");

    // A control symbol is the escape and its one character.
    let it = run("\\message{[\\string\\%]}");
    assert_eq!(it.transcript(), "[\\%]");
}

#[test]
fn rule_failure_string_of_a_control_sequence_is_backslash_and_name_1() {
    // A character gets no escape.
    let it = run("\\message{[\\string a]}");
    assert_eq!(it.transcript(), "[a]");
}

#[test]
fn rule_success_string_does_not_expand_its_argument() {
    let it = run("\\def\\a{x}\\message{[\\string\\a]}");
    assert_eq!(it.transcript(), "[\\a]");
}

#[test]
fn rule_failure_string_does_not_expand_its_argument_1() {
    // The call after the \string is expanded as usual.
    let it = run("\\def\\a{x}\\message{[\\string\\a\\a]}");
    assert_eq!(it.transcript(), "[\\ax]");
}

#[test]
fn rule_success_string_of_a_space_keeps_the_space_catcode() {
    // The space has to come from a macro: the space after the control word
    // `\string` is skipped before the argument is read.
    let it = run("\\def\\sp{ }\\message{[a\\expandafter\\string\\sp b]}");
    assert_eq!(it.transcript(), "[a b]");
}

#[test]
fn rule_failure_string_of_a_space_keeps_the_space_catcode_1() {
    // The space after `\string` is skipped, so `\string b` is `b`.
    let it = run("\\message{[a\\string b]}");
    assert_eq!(it.transcript(), "[ab]");

    // A control space is an escape and a space, not a space token.
    let it = run("\\message{[a\\string\\ b]}");
    assert_eq!(it.transcript(), "[a\\ b]");
}

#[test]
fn rule_success_string_of_an_active_character_is_the_character() {
    let it = run("\\message{[\\string~]}");
    assert_eq!(it.transcript(), "[~]");
}

#[test]
fn rule_failure_string_of_an_active_character_is_the_character_1() {
    // The control symbol of the same character is not active.
    let it = run("\\message{[\\string\\~]}");
    assert_eq!(it.transcript(), "[\\~]");
}

#[test]
fn rule_success_string_of_a_brace_is_an_other_brace() {
    let it = run("\\message{[a\\string{ b]}");
    assert_eq!(it.transcript(), "[a{ b]");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_string_of_a_brace_is_an_other_brace_1() {
    // The closing brace loses its category in the same way.
    let it = run("\\message{[a\\string} b]}");
    assert_eq!(it.transcript(), "[a} b]");
}

// ----------------------------------------------------------------
// Expansion
// ----------------------------------------------------------------

#[test]
fn rule_success_string_is_expandable() {
    let it = run("\\def\\a{x}\\edef\\x{\\string\\a}\\message{[\\x]}");
    assert_eq!(it.transcript(), "[\\a]");
}

#[test]
fn rule_failure_string_is_expandable_1() {
    // \def stores the primitive; only the expansion of the call produces
    // the characters.
    let it = run("\\def\\a{x}\\def\\y{\\string\\a}\\show\\y");
    assert_eq!(it.transcript(), "> \\y=macro:\n->\\string \\a .\n");
}

#[test]
fn rule_success_string_consumes_exactly_one_token() {
    let it = run("\\message{[\\string\\string]}");
    assert_eq!(it.transcript(), "[\\string]");
}

#[test]
fn rule_failure_string_consumes_exactly_one_token_1() {
    // Nothing follows: there is no token to print, and no error either.
    let it = run("\\message{x}\\string");
    assert_eq!(it.transcript(), "x");
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// trip.tex
// ----------------------------------------------------------------

/// trip.tex lines 58-60: \weird builds the name "\\one \\csname" out of
/// \string, and \csname turns it into a control sequence.
#[test]
fn trip_weird_builds_its_name() {
    let it = run(
        "\\def\\gobble#1{}\n\\def\\weird#1{\\csname\\expandafter\\gobble\\string#1 \\string\\csname\\endcsname}\n\\message{[\\weird\\one]}",
    );
    assert_eq!(it.transcript(), "[\\one \\csname ]");
    assert_eq!(it.diagnostics().len(), 0);
}

//! \uppercase and \lowercase: a token list rewritten in place.
//!
//! Test names follow the obligations in spec/case.allium.  TeX's character
//! constant prefix is written \u{60} in the sources below.

use prelum_expand::{Interpreter, Stop};
use prelum_input::{BytesSource, Catcode, CatcodeTable, Token};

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

/// The last token that is not the endline space.
fn last_non_space(it: &Interpreter) -> Option<&Token> {
    it.tokens()
        .iter()
        .rev()
        .find(|t| **t != Token::Char(' ', Catcode::Space))
}

// ----------------------------------------------------------------
// The mapping
// ----------------------------------------------------------------

#[test]
fn rule_success_uppercase_maps_through_the_uccode_table() {
    let it = run("\\uppercase{abc}");
    assert_eq!(text(&it), "ABC");
}

#[test]
fn rule_failure_uppercase_maps_through_the_uccode_table_1() {
    // \lowercase leaves letters that are already lowercase alone.
    let it = run("\\lowercase{abc}");
    assert_eq!(text(&it), "abc");
}

#[test]
fn rule_success_lowercase_maps_through_the_lccode_table() {
    let it = run("\\lowercase{ABC}");
    assert_eq!(text(&it), "abc");
}

#[test]
fn rule_failure_lowercase_maps_through_the_lccode_table_1() {
    let it = run("\\uppercase{ABC}");
    assert_eq!(text(&it), "ABC");
}

#[test]
fn rule_success_a_zero_code_leaves_the_character_alone() {
    let it = run("\\uccode\u{60}a=0 \\uppercase{a}");
    assert_eq!(text(&it), "a");
}

#[test]
fn rule_failure_a_zero_code_leaves_the_character_alone_1() {
    // A code that is not zero is the new character, even when it is not the
    // one plain would give.
    let it = run("\\uccode\u{60}a=\u{60}Q \\uppercase{a}");
    assert_eq!(text(&it), "Q");
}

#[test]
fn rule_success_the_catcode_is_preserved() {
    // z is catcode 12 here, so the Z is too.  (a would be a poor choice:
    // the control word \uppercase would end at its a.)
    let it = run("\\catcode\u{60}z=12 \\uppercase{z}");
    assert_eq!(
        last_non_space(&it),
        Some(&Token::Char('Z', Catcode::Other))
    );
}

#[test]
fn rule_failure_the_catcode_is_preserved_1() {
    // A letter stays a letter.
    let it = run("\\uppercase{a}");
    assert_eq!(
        last_non_space(&it),
        Some(&Token::Char('A', Catcode::Letter))
    );
}

// ----------------------------------------------------------------
// What is not a character
// ----------------------------------------------------------------

#[test]
fn rule_success_a_control_sequence_is_not_changed() {
    // The name keeps its case, so the call still finds \a.
    let it = run("\\def\\a{x}\\uppercase{\\a}");
    assert_eq!(text(&it), "x");
}

#[test]
fn rule_failure_a_control_sequence_is_not_changed_1() {
    // A control sequence is passed through, not turned into characters.
    let it = run("\\uppercase{\\relax}");
    assert_eq!(text(&it), "");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_success_the_list_is_scanned_unexpanded() {
    // The call is shifted as a control sequence and expands afterwards, so
    // its letters are not uppercased.
    let it = run("\\def\\a{xy}\\uppercase{\\a}");
    assert_eq!(text(&it), "xy");
}

#[test]
fn rule_failure_the_list_is_scanned_unexpanded_1() {
    // A literal character in the same list is shifted.
    let it = run("\\def\\a{xy}\\uppercase{a\\a}");
    assert_eq!(text(&it), "Axy");
}

#[test]
fn rule_success_an_active_character_is_mapped_too() {
    // The inserted token is an active X, and the main loop runs its meaning.
    let it = run("\\catcode\u{60}X=13 \\def X{Q}\\uccode\u{60}~=\u{60}X \\uppercase{~}");
    assert_eq!(text(&it), "Q");
}

#[test]
fn rule_failure_an_active_character_is_mapped_too_1() {
    // With no mapping the active character is unchanged, so its own meaning
    // runs rather than X's.
    let it = run("\\catcode\u{60}X=13 \\def X{Q}\\uccode\u{60}~=0 \\def~{T}\\uppercase{~}");
    assert_eq!(text(&it), "T");
}

//! The hyphenation primitives: `\patterns` and `\hyphenation`.
//!
//! The trie itself is tested in `crates/prelum-hyphen`; these tests check that
//! the scanners read what TeX reads and put it in the table the crate exposes.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn diags(it: &Interpreter) -> Vec<String> {
    it.diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect()
}

#[test]
fn patterns_fill_the_trie() {
    let it = run("\\patterns{a1b}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 1, 0, 0]);
    assert!(diags(&it).is_empty());
}

#[test]
fn patterns_expand_their_tokens() {
    let it = run("\\def\\x{a1b}\\patterns{\\x}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 1, 0, 0]);
}

#[test]
fn a_space_ends_a_pattern() {
    let it = run("\\patterns{a1b c1d}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 1, 0, 0]);
    assert_eq!(it.hyphenation().hyphenate(0, b"cde", 1, 1), [0, 1, 0, 0]);
}

#[test]
fn a_digit_after_a_digit_is_a_letter() {
    // The second digit is read as a letter, and its `\lccode` is zero.
    let it = run("\\patterns{a12}");
    assert_eq!(diags(&it), ["Nonletter"]);
}

#[test]
fn the_dot_is_the_edge_of_the_word() {
    // ".a1b" marks the gap after a when the word starts with ab.
    let it = run("\\patterns{.a1b}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 1, 0, 0]);
    assert_eq!(it.hyphenation().hyphenate(0, b"xab", 1, 1), [0, 0, 0, 0]);
}

#[test]
fn hyphenation_records_an_exception() {
    let it = run("\\hyphenation{a-b}");
    assert_eq!(it.hyphenation().hyphenate(0, b"ab", 1, 1), [0, 1, 0]);
    assert!(diags(&it).is_empty());
}

#[test]
fn hyphenation_takes_a_character_command() {
    // \? is \chardef'd to b, and \char`b is b: both are letters here.
    let it = run("\\chardef\\?=`b \\hyphenation{a-\\?-\\char`b}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abb", 1, 1), [0, 1, 1, 0]);
}

#[test]
fn hyphenation_needs_two_letters() {
    let it = run("\\hyphenation{a-}");
    assert_eq!(it.hyphenation().hyphenate(0, b"a", 1, 1), [0, 0]);
}

#[test]
fn the_language_selects_the_table() {
    let it = run("\\language1 \\patterns{a1b}");
    assert_eq!(it.hyphenation().hyphenate(1, b"abc", 1, 1), [0, 1, 0, 0]);
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 0, 0, 0]);
}

#[test]
fn a_language_outside_the_table_is_zero() {
    // set_cur_lang maps -1 and 256 to 0.
    let it = run("\\language-1 \\patterns{a1b}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 1, 0, 0]);
    let it = run("\\language256 \\patterns{a1b}");
    assert_eq!(it.hyphenation().hyphenate(0, b"abc", 1, 1), [0, 1, 0, 0]);
}

#[test]
fn an_undefined_name_is_reported_inside_hyphenation() {
    // TeX's expansion complains and skips it; this engine reports it here.
    let it = run("\\hyphenation{a-\\nope}");
    assert_eq!(diags(&it), ["Undefined control sequence"]);
}

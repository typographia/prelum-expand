//! \chardef and \mathchardef: meanings, not tables.
//!
//! Test names follow the obligations in spec/chardef.allium: every obligation
//! id, snake-cased, is a test name here.  tools/check-obligations.py fails
//! when one is missing.
//!
//! Every expectation here was checked against pdftex, including the two
//! different error messages: \chardef says "Bad character code" and
//! \mathchardef says "Bad mathchar".

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Token};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The characters the loop recorded, without the endline space.
fn inserted(it: &Interpreter) -> String {
    let mut s: String = it
        .tokens()
        .iter()
        .map(|t| match t {
            Token::Char(c, _) => *c,
            _ => '?',
        })
        .collect();
    if s.ends_with(' ') {
        s.pop();
    }
    s
}

fn has(it: &Interpreter, kind: &DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

// ----------------------------------------------------------------
// \chardef
// ----------------------------------------------------------------

#[test]
fn rule_success_char_def_makes_a_character() {
    // The meaning is an integer: \the prints it, and a register accepts it.
    let it = run("\\chardef\\a=65 \\the\\a");
    assert_eq!(inserted(&it), "65");
    assert_eq!(it.diagnostics().len(), 0);

    let it = run("\\chardef\\a=65 \\count0=\\a \\showthe\\count0");
    assert_eq!(it.transcript(), "> 65.\n");
}

#[test]
fn rule_failure_char_def_makes_a_character_1() {
    // But it is a character meaning, not a bare number: \show prints it in
    // hex, and the optional equals makes no difference.
    let it = run("\\chardef\\a=65 \\show\\a");
    assert_eq!(it.transcript(), "> \\a=\\char\"41.\n");

    let it = run("\\chardef\\a 65 \\the\\a");
    assert_eq!(inserted(&it), "65");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_char_def_rejects_a_bad_character_code() {
    // 256 is one past the table, and the meaning becomes 0.
    let it = run("\\chardef\\a=256 \\show\\a");
    assert!(has(&it, &DiagnosticKind::BadCharacterCode(256)));
    assert_eq!(it.transcript(), "> \\a=\\char\"0.\n");
}

#[test]
fn rule_failure_char_def_rejects_a_bad_character_code_1() {
    // The range has no negative half either: -1 is bad in the same way, and
    // 255 is the last good value.
    let it = run("\\chardef\\a=-1 \\the\\a");
    assert!(has(&it, &DiagnosticKind::BadCharacterCode(-1)));
    assert_eq!(inserted(&it), "0");

    let it = run("\\chardef\\a=255 \\the\\a");
    assert_eq!(inserted(&it), "255");
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// \mathchardef
// ----------------------------------------------------------------

#[test]
fn rule_success_math_char_def_makes_a_fifteen_bit_value() {
    // "2A00 is 10752: class, family and character stay packed until L2.
    let it = run("\\mathchardef\\b=\"2A00 \\the\\b");
    assert_eq!(inserted(&it), "10752");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_math_char_def_makes_a_fifteen_bit_value_1() {
    // A small value is the same kind of meaning, and \show still says
    // \mathchar rather than \char.
    let it = run("\\mathchardef\\b=\"2A \\show\\b");
    assert_eq!(it.transcript(), "> \\b=\\mathchar\"2A.\n");
    assert_eq!(inserted(&it), "");
}

#[test]
fn rule_success_math_char_def_rejects_a_bad_math_char() {
    // 32768 is the active-character flag of \mathcode, which is one bit more
    // than a math character has.
    let it = run("\\mathchardef\\c=\"8000 \\show\\c");
    assert!(has(&it, &DiagnosticKind::BadMathChar(32768)));
    assert_eq!(it.transcript(), "> \\c=\\mathchar\"0.\n");
}

#[test]
fn rule_failure_math_char_def_rejects_a_bad_math_char_1() {
    // The boundary is inclusive: "7FFF is legal and -1 is not.
    let it = run("\\mathchardef\\c=\"7FFF \\the\\c");
    assert_eq!(inserted(&it), "32767");
    assert_eq!(it.diagnostics().len(), 0);

    let it = run("\\mathchardef\\c=-1 \\the\\c");
    assert!(has(&it, &DiagnosticKind::BadMathChar(-1)));
    assert_eq!(inserted(&it), "0");
}

// ----------------------------------------------------------------
// Scope and comparison
// ----------------------------------------------------------------

#[test]
fn rule_success_char_def_is_local() {
    // A group restores the meaning the control sequence had before it.
    let it = run("\\chardef\\a=65 {\\chardef\\a=66 \\show\\a} \\show\\a");
    assert_eq!(it.transcript(), "> \\a=\\char\"42.\n> \\a=\\char\"41.\n");
}

#[test]
fn rule_failure_char_def_is_local_1() {
    // \global is what escapes the group, as for every other assignment.
    let it = run("\\chardef\\a=65 {\\global\\chardef\\a=66} \\show\\a");
    assert_eq!(it.transcript(), "> \\a=\\char\"42.\n");
}

#[test]
fn rule_success_char_def_compares_by_value() {
    // Two definitions of the same character are the same meaning.
    let it =
        run("\\chardef\\a=65 \\chardef\\c=65 \\ifx\\a\\c\\message{SAME}\\else\\message{DIFF}\\fi");
    assert_eq!(it.transcript(), "SAME");
}

#[test]
fn rule_failure_char_def_compares_by_value_1() {
    // The same number under a different primitive is a different meaning,
    // which is what \ifx sees.
    let it = run(
        "\\chardef\\a=65 \\mathchardef\\b=65 \\ifx\\a\\b\\message{SAME}\\else\\message{DIFF}\\fi",
    );
    assert_eq!(it.transcript(), "DIFF");
}

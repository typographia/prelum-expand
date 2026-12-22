//! Token registers: \toks, \toksdef, and \the as their only reader.
//!
//! Test names follow the obligations in spec/toks.allium: every obligation
//! id, snake-cased, is a test name here.  tools/check-obligations.py fails
//! when one is missing.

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
// Assigning and reading
// ----------------------------------------------------------------

#[test]
fn rule_success_toks_assignment_takes_effect() {
    // \showthe prints the list; \the inserts it into the input.
    let it = run("\\toks0={ab} \\showthe\\toks0");
    assert_eq!(it.transcript(), "> ab.\n");
    assert_eq!(it.diagnostics().len(), 0);

    let it = run("\\toks0={ab}\\the\\toks0");
    assert_eq!(inserted(&it), "ab");
}

#[test]
fn rule_failure_toks_assignment_takes_effect_1() {
    // A second assignment replaces the list; it does not append to it.
    let it = run("\\toks0={ab} \\toks0={cd} \\showthe\\toks0");
    assert_eq!(it.transcript(), "> cd.\n");
}

#[test]
fn rule_success_toks_register_copies_another() {
    // The right-hand side may be another register, with or without \the.
    let it = run("\\toks0={ab} \\toks1=\\toks0 \\showthe\\toks1");
    assert_eq!(it.transcript(), "> ab.\n");
}

#[test]
fn rule_failure_toks_register_copies_another_1() {
    // It is a copy, not a share: changing the source afterwards leaves the
    // destination alone.
    let it = run("\\toks0={ab} \\toks1=\\toks0 \\toks0={cd} \\showthe\\toks1");
    assert_eq!(it.transcript(), "> ab.\n");
}

#[test]
fn rule_success_toks_def_aliases_a_register() {
    // \toksdef\t=3 makes \t mean register 3.
    let it = run("\\toksdef\\t=3 \\t={ef} \\showthe\\t");
    assert_eq!(it.transcript(), "> ef.\n");
    assert_eq!(it.diagnostics().len(), 0);

    let it = run("\\toksdef\\t=3 \\t={ef} \\showthe\\toks3");
    assert_eq!(it.transcript(), "> ef.\n");
}

#[test]
fn rule_failure_toks_def_aliases_a_register_1() {
    // The alias is a meaning, so \show prints the register it names and \let
    // copies that meaning.
    let it = run("\\toksdef\\t=3 \\show\\t");
    assert_eq!(it.transcript(), "> \\t=\\toks3.\n");

    let it = run("\\toksdef\\t=3 \\let\\u=\\t \\u={gh} \\showthe\\toks3");
    assert_eq!(it.transcript(), "> gh.\n");
}

#[test]
fn rule_success_empty_toks_list_is_nothing() {
    // \toks0={} stores an undefined list, which prints as nothing at all.
    let it = run("\\toks0={} \\showthe\\toks0");
    assert_eq!(it.transcript(), "> .\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_empty_toks_list_is_nothing_1() {
    // And it inserts nothing.
    let it = run("\\toks0={}\\the\\toks0");
    assert_eq!(inserted(&it), "");
}

// ----------------------------------------------------------------
// Scope
// ----------------------------------------------------------------

#[test]
fn rule_success_toks_assignment_is_local() {
    // A group restores the list that was there before it.
    let it = run("\\toks0={ab}{\\toks0={cd}}\\showthe\\toks0");
    assert_eq!(it.transcript(), "> ab.\n");
}

#[test]
fn rule_failure_toks_assignment_is_local_1() {
    // \global is what escapes the group.
    let it = run("\\toks0={ab}{\\global\\toks0={cd}}\\showthe\\toks0");
    assert_eq!(it.transcript(), "> cd.\n");
}

// ----------------------------------------------------------------
// A token list is not a number
// ----------------------------------------------------------------

#[test]
fn rule_success_toks_cannot_be_read_as_a_number() {
    // \count0=\toks0 reports a missing number and assigns 0.
    let it = run("\\count0=7 \\toks0={ab}\\count0=\\toks0");
    assert!(has(&it, &DiagnosticKind::MissingNumber));
    assert_eq!(it.expander().eqtb().count(0), 0);
}

#[test]
fn rule_failure_toks_cannot_be_read_as_a_number_1() {
    // A count is still a number, and \the is still the way to read a list.
    let it = run("\\count0=7 \\count1=\\count0");
    assert_eq!(it.expander().eqtb().count(1), 7);
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// The error path
// ----------------------------------------------------------------

#[test]
fn rule_success_missing_brace_is_reported() {
    // \toks0=x has no brace; TeX reports one and takes the token.
    let it = run("\\toks0=x\\showthe\\toks0");
    assert!(has(&it, &DiagnosticKind::MissingLeftBrace));
    assert_eq!(it.transcript(), "> x.\n");
}

#[test]
fn rule_failure_missing_brace_is_reported_1() {
    // A braced list reports nothing.
    let it = run("\\toks0={x}\\showthe\\toks0");
    assert!(!has(&it, &DiagnosticKind::MissingLeftBrace));
    assert_eq!(it.transcript(), "> x.\n");
}

/// A brace is looked for through expansion (`scan_left_brace`,
/// tex.web:8194): `\toks0=\expandafter{\a}` stores the expansion of `\a`,
/// and a `\relax` before the brace is skipped.  Both verified against
/// `etex`: `[x]` and `[\a ]`.
#[test]
fn a_left_brace_is_found_through_expansion() {
    let it = run(r"\def\a{x}\toks0=\expandafter{\a}\message{[\the\toks0]}");
    assert_eq!(it.transcript(), "[x]");
    let it = run(r"\def\a{x}\toks1=\relax{\a}\message{[\the\toks1]}");
    assert_eq!(it.transcript(), "[\\a ]");
}

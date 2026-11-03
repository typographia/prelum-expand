//! The token parameters: \everypar, \output and their siblings.
//!
//! Test names follow the obligations in spec/tokspar.allium.

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn has(it: &Interpreter, kind: &DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

// ----------------------------------------------------------------
// Assignment
// ----------------------------------------------------------------

#[test]
fn rule_success_a_token_parameter_takes_a_braced_list() {
    let it = run("\\everypar{A} \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[A]");

    // The list is stored unexpanded: \showthe prints the macro name, and
    // only the main loop would call it.
    let it = run("\\def\\x{XX}\\everypar{\\x} \\showthe\\everypar");
    assert_eq!(it.transcript(), "> \\x .\n");
}

#[test]
fn rule_failure_a_token_parameter_takes_a_braced_list_1() {
    // The assignment names one parameter, so its sibling stays empty.
    let it = run("\\everypar{A} \\message{[\\the\\everymath]}");
    assert_eq!(it.transcript(), "[]");
}

#[test]
fn rule_success_the_output_list_is_enclosed_in_braces() {
    let it = run("\\output{\\relax} \\message{[\\the\\output]}");
    assert_eq!(it.transcript(), "[{\\relax }]");
}

#[test]
fn rule_failure_the_output_list_is_enclosed_in_braces_1() {
    // An empty list gets no braces.
    let it = run("\\output{} \\message{[\\the\\output]}");
    assert_eq!(it.transcript(), "[]");
}

#[test]
fn rule_success_a_token_parameter_copies_another_list() {
    let it = run("\\toks0={Y}\\everypar=\\toks0 \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[Y]");

    // The copy works in the other direction too.
    let it = run("\\everypar{X}\\toks0=\\everypar \\message{[\\the\\toks0]}");
    assert_eq!(it.transcript(), "[X]");

    // \output's braces travel with the list.
    let it = run("\\output{\\relax}\\everypar=\\output \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[{\\relax }]");
}

#[test]
fn rule_failure_a_token_parameter_copies_another_list_1() {
    // The source keeps its list.
    let it = run("\\toks0={Y}\\everypar=\\toks0 \\message{[\\the\\toks0]}");
    assert_eq!(it.transcript(), "[Y]");
}

#[test]
fn rule_success_a_token_parameter_assignment_is_local() {
    let it = run("\\everypar{A}{\\everypar{B}} \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[A]");
}

#[test]
fn rule_failure_a_token_parameter_assignment_is_local_1() {
    let it = run("\\everypar{A}\\everypar{B} \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[B]");
}

#[test]
fn rule_success_a_global_token_parameter_survives_the_group() {
    let it = run("\\everypar{A}{\\global\\everypar{G}} \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[G]");
}

#[test]
fn rule_failure_a_global_token_parameter_survives_the_group_1() {
    let it = run("\\everypar{A}{\\everypar{B}} \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[A]");
}

// ----------------------------------------------------------------
// Reading
// ----------------------------------------------------------------

#[test]
fn rule_success_the_reads_a_token_parameter() {
    // trip.tex line 60 reads \the\output, which is empty in this engine.
    let it = run("\\message{[\\the\\output]}");
    assert_eq!(it.transcript(), "[]");

    // The inserted tokens are then read: here they form a number.
    let it = run("\\everypar{42}\\count0=\\the\\everypar \\showthe\\count0");
    assert_eq!(it.transcript(), "> 42.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_the_reads_a_token_parameter_1() {
    // A token list is not a number.  The token is put back and then executed
    // as an assignment, which runs on into the rest of the line, so only the
    // report is asserted here.
    let it = run("\\everypar{42}\\count0=\\everypar");
    assert!(has(&it, &DiagnosticKind::MissingNumber));
}

#[test]
fn rule_success_show_prints_the_parameter_name() {
    let it = run("\\show\\everypar");
    assert_eq!(it.transcript(), "> \\everypar=\\everypar.\n");

    let it = run("\\everypar{A}\\show\\everypar");
    assert_eq!(it.transcript(), "> \\everypar=\\everypar.\n");
}

#[test]
fn rule_failure_show_prints_the_parameter_name_1() {
    // \showthe is the reader that shows the list.
    let it = run("\\everypar{AB}\\showthe\\everypar");
    assert_eq!(it.transcript(), "> AB.\n");
}

#[test]
fn rule_success_let_copies_a_token_parameter_meaning() {
    let it = run("\\let\\x=\\everypar \\x{B} \\message{[\\the\\everypar]}");
    assert_eq!(it.transcript(), "[B]");

    let it = run("\\let\\x=\\everypar \\ifx\\x\\everypar \\message{Y}\\else\\message{N}\\fi");
    assert_eq!(it.transcript(), "Y");
}

#[test]
fn rule_failure_let_copies_a_token_parameter_meaning_1() {
    // Two token parameters are different meanings.
    let it = run("\\let\\x=\\everypar \\ifx\\x\\output \\message{Y}\\else\\message{N}\\fi");
    assert_eq!(it.transcript(), "N");
}

#[test]
fn rule_success_a_token_parameter_is_not_expandable() {
    let it = run("\\everypar{A}\\xdef\\x{\\everypar} \\show\\x");
    assert_eq!(it.transcript(), "> \\x=macro:\n->\\everypar .\n");
}

#[test]
fn rule_failure_a_token_parameter_is_not_expandable_1() {
    // A macro in the same position is expanded.
    let it = run("\\def\\x{A}\\xdef\\y{\\x} \\show\\y");
    assert_eq!(it.transcript(), "> \\y=macro:\n->A.\n");
}

#[test]
fn rule_success_token_parameters_start_empty() {
    let it = run("\\showthe\\everypar");
    assert_eq!(it.transcript(), "> .\n");

    let it = run("\\message{[\\the\\output]}");
    assert_eq!(it.transcript(), "[]");
}

#[test]
fn rule_failure_token_parameters_start_empty_1() {
    let it = run("\\everypar{A}\\showthe\\everypar");
    assert_eq!(it.transcript(), "> A.\n");
}

// ----------------------------------------------------------------
// The trip.tex line
// ----------------------------------------------------------------

/// trip.tex line 55's assignment, and line 60's \the\output, without the
/// body (the paragraph builder does not exist yet).
#[test]
fn trip_token_parameters_land() {
    let it = run("\\everypar{A\\insert200{B}} \\showthe\\everypar \\message{[\\the\\output]}");
    assert_eq!(it.transcript(), "> A\\insert 200{B}.\n[]");
    assert_eq!(it.diagnostics().len(), 0);
}

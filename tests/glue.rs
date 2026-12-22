//! Glue registers: \skip, \skipdef, and the three components.
//!
//! Test names follow the obligations in spec/glue.allium: every obligation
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
fn rule_success_glue_assignment_takes_effect() {
    // All three components are stored, and \showthe prints them.
    let it = run("\\skip0=10pt plus 2pt minus 3pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 10.0pt plus 2.0pt minus 3.0pt.\n");
    assert_eq!(it.diagnostics().len(), 0);

    // \the inserts the same text into the input.
    let it = run("\\skip0=10pt plus 2pt minus 3pt \\the\\skip0");
    assert_eq!(inserted(&it), "10.0pt plus 2.0pt minus 3.0pt");
}

#[test]
fn rule_failure_glue_assignment_takes_effect_1() {
    // A second assignment replaces the specification; it does not merge into
    // it, so the plus and minus of the first one are gone.
    let it = run("\\skip0=10pt plus 2pt minus 3pt \\skip0=1pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
}

#[test]
fn rule_success_glue_assignment_is_local() {
    // The group restores the whole specification.
    let it = run("\\skip0=1pt plus 2pt minus 3pt {\\skip0=4pt plus 5pt} \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 2.0pt minus 3.0pt.\n");
}

#[test]
fn rule_failure_glue_assignment_is_local_1() {
    // Without the group the assignment stands, which is what makes the
    // restoration above a property of the group and not of the printer.
    let it = run("\\skip0=1pt \\skip0=4pt plus 5pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 4.0pt plus 5.0pt.\n");
}

#[test]
fn rule_success_skip_def_aliases_a_register() {
    // \show\s prints the meaning, which is \skip3.
    let it = run("\\skipdef\\s=3 \\show\\s");
    assert_eq!(it.transcript(), "> \\s=\\skip3.\n");
}

#[test]
fn rule_failure_skip_def_aliases_a_register_1() {
    // The alias writes register 3 and nothing else.
    let it = run("\\skipdef\\s=3 \\s=5pt \\showthe\\skip3");
    assert_eq!(it.transcript(), "> 5.0pt.\n");

    let it = run("\\skipdef\\s=3 \\s=5pt \\showthe\\skip4");
    assert_eq!(it.transcript(), "> 0.0pt.\n");
}

#[test]
fn rule_success_glue_register_copies_another() {
    // The right-hand side may be another glue register, stretch and shrink
    // included.
    let it = run("\\skip0=10pt plus 2pt minus 3pt \\skip1=\\skip0 \\showthe\\skip1");
    assert_eq!(it.transcript(), "> 10.0pt plus 2.0pt minus 3.0pt.\n");
}

#[test]
fn rule_failure_glue_register_copies_another_1() {
    // It is a copy, not a share: changing the source afterwards leaves the
    // destination alone.
    let it = run("\\skip0=10pt \\skip1=\\skip0 \\skip0=1pt \\showthe\\skip1");
    assert_eq!(it.transcript(), "> 10.0pt.\n");
}

#[test]
fn rule_success_a_sign_negates_all_three_components() {
    let it = run("\\skip1=10pt plus 2pt minus 3pt \\skip0=-\\skip1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> -10.0pt plus -2.0pt minus -3.0pt.\n");
}

#[test]
fn rule_failure_a_sign_negates_all_three_components_1() {
    // Two signs cancel, so the value is unchanged.
    let it = run("\\skip1=10pt plus 2pt minus 3pt \\skip0=--\\skip1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 10.0pt plus 2.0pt minus 3.0pt.\n");
}

// ----------------------------------------------------------------
// Printing
// ----------------------------------------------------------------

#[test]
fn rule_success_zero_components_are_not_printed() {
    // A width alone prints as "1.0pt": print_glue adds " plus " and " minus "
    // only for a non-zero component.
    let it = run("\\skip0=1pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");

    // A zero stretch is omitted even when a non-zero shrink follows.
    let it = run("\\skip0=1pt minus 2pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt minus 2.0pt.\n");
}

#[test]
fn rule_failure_zero_components_are_not_printed_1() {
    // A non-zero component is printed, with its sign.
    let it = run("\\skip0=1pt plus 0pt minus -2pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt minus -2.0pt.\n");
}

#[test]
fn rule_success_infinite_orders_are_printed() {
    let it = run("\\skip0=1pt plus 1fil \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 1.0fil.\n");

    let it = run("\\skip0=1pt plus 1fill \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 1.0fill.\n");

    let it = run("\\skip0=1pt plus 1filll \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 1.0filll.\n");
}

#[test]
fn rule_failure_infinite_orders_are_printed_1() {
    // A finite component prints pt, whatever its magnitude.
    let it = run("\\skip0=1pt plus 5pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 5.0pt.\n");
}

#[test]
fn rule_success_a_fourth_l_is_clamped() {
    // The fourth l is reported and the order stays filll.
    let it = run("\\skip0=1pt plus 1fillll \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 1.0filll.\n");
    assert!(has(&it, &DiagnosticKind::IllegalUnitFilll));
}

#[test]
fn rule_failure_a_fourth_l_is_clamped_1() {
    // Three l's are filll and need no report.
    let it = run("\\skip0=1pt plus 1filll \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 1.0filll.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_the_width_may_not_be_infinite() {
    // The width is scanned with inf=false, so fil is not a unit there.
    let it = run("\\skip0=1fil \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IllegalUnit));

    // The letters were put back by scan_keyword, so they are still input.
    let it = run("\\skip0=1fil");
    assert_eq!(inserted(&it), "fil");
}

#[test]
fn rule_failure_the_width_may_not_be_infinite_1() {
    // After plus and minus the infinite units are legal.
    let it = run("\\skip0=1pt plus 1fil minus 2fill");
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// Glue at a lower level
// ----------------------------------------------------------------

#[test]
fn rule_success_a_glue_register_is_its_width_below_the_glue_level() {
    // At the dimension level glue is its width.
    let it = run("\\skip0=10pt plus 2pt \\dimen0=\\skip0 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 10.0pt.\n");

    // At the integer level it is the scaled value: 10pt is 655360sp.
    let it = run("\\skip0=10pt plus 2pt \\count0=\\skip0 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 655360.\n");
}

#[test]
fn rule_failure_a_glue_register_is_its_width_below_the_glue_level_1() {
    // At the glue level the whole specification survives, which is why the
    // two tests above are about the level and not about glue in general.
    let it = run("\\skip0=10pt plus 2pt \\skip1=\\skip0 \\showthe\\skip1");
    assert_eq!(it.transcript(), "> 10.0pt plus 2.0pt.\n");
}

#[test]
fn rule_success_a_keyword_is_matched_through_expansion() {
    // The conditional between "fil" and "lll" is expanded while the unit is
    // being read, so the unit is filll; and the U of "plUs" is a parameter
    // character, which does not stop it matching "plus".
    let it = run(r"\skip0=10pt plUs5fil\ifdim\hsize<\hsize\fi lllminus 0 fill
          \showthe\skip0");
    assert_eq!(it.transcript(), "> 10.0pt plus 5.0filll.\n");
}

#[test]
fn rule_success_an_integer_is_read_as_units_of_glue() {
    // \skip0=\count1 needs a unit, exactly as \dimen0=\count1 does.
    let it = run("\\count1=2 \\skip0=\\count1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 2.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IllegalUnit));
}

#[test]
fn rule_failure_an_integer_is_read_as_units_of_glue_1() {
    // A written unit is used instead, so nothing is reported.
    let it = run("\\count1=2 \\skip0=\\count1 pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 2.0pt.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_the_stretch_of_a_glue_is_its_stretch() {
    // \gluestretch and friends scan a whole glue specification and answer
    // with one part of it (pdftex.web:39333).  Checked against
    // `pdftex -output-format=dvi`.
    let it = run(r"\skip0=3pt plus2pt minus1pt
        \showthe\gluestretch\skip0 \showthe\glueshrink\skip0
        \showthe\gluestretchorder\skip0 \showthe\glueshrinkorder\skip0");
    assert_eq!(it.transcript(), "> 2.0pt.\n> 1.0pt.\n> 0.\n> 0.\n");
    // The order is the one the specification names, not a count.
    let it = run(r"\skip0=3pt plus2fil \showthe\gluestretchorder\skip0");
    assert_eq!(it.transcript(), "> 1.\n");
}

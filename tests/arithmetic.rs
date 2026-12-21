//! Arithmetic on registers: \advance, \multiply and \divide.
//!
//! Test names follow the obligations in spec/arithmetic.allium: every
//! obligation id, snake-cased, is a test name here.  tools/check-obligations.py
//! fails when one is missing.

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

fn reports(it: &Interpreter, text: &str) -> bool {
    it.diagnostics()
        .iter()
        .any(|d| d.kind.to_string().contains(text))
}

// ----------------------------------------------------------------
// \advance
// ----------------------------------------------------------------

#[test]
fn rule_success_advance_adds_to_a_register() {
    let it = run("\\count0=1 \\advance\\count0 by 5 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 6.\n");

    let it = run("\\dimen0=1pt \\advance\\dimen0 by 2pt \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 3.0pt.\n");

    let it = run("\\skip0=1pt plus 2fil \\advance\\skip0 by 2pt \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 3.0pt plus 2.0fil.\n");
}

#[test]
fn rule_failure_advance_adds_to_a_register_1() {
    // The register named is the one that changes, so its neighbour is left
    // alone: the operand is the right-hand side, never the target.
    let it = run("\\count0=1 \\count1=1 \\advance\\count0 by 5 \\showthe\\count1");
    assert_eq!(it.transcript(), "> 1.\n");
}

#[test]
fn rule_success_advance_is_local() {
    let it = run("\\count0=1 {\\advance\\count0 by 4} \\showthe\\count0");
    assert_eq!(it.transcript(), "> 1.\n");
}

#[test]
fn rule_failure_advance_is_local_1() {
    // Without the group the advance stands.
    let it = run("\\count0=1 \\advance\\count0 by 4 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 5.\n");
}

#[test]
fn rule_success_by_is_optional() {
    let it = run("\\count0=1 \\advance\\count0 5 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 6.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_by_is_optional_1() {
    // With "by" the value is the same, which is what makes the omission a
    // property of the keyword and not of the number.
    let it = run("\\count0=1 \\advance\\count0 by 5 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 6.\n");
}

// ----------------------------------------------------------------
// \multiply and \divide
// ----------------------------------------------------------------

#[test]
fn rule_success_multiply_scales_a_register() {
    // trip.tex line 38: \count200 -5, then multiplied by -100.
    let it = run("\\count200=-5 \\multiply\\count200 by -100 \\showthe\\count200");
    assert_eq!(it.transcript(), "> 500.\n");

    // The sign of the multiplier applies to a dimension too.
    let it = run("\\dimen0=1pt \\multiply\\dimen0 by -3 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> -3.0pt.\n");
}

#[test]
fn rule_failure_multiply_scales_a_register_1() {
    // It multiplies rather than adds: 5 doubled is 10, not 7.
    let it = run("\\count0=5 \\multiply\\count0 by 2 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 10.\n");
}

#[test]
fn rule_success_divide_truncates_toward_zero() {
    let it = run("\\count0=7 \\divide\\count0 by 2 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 3.\n");

    let it = run("\\count0=-7 \\divide\\count0 by 2 \\showthe\\count0");
    assert_eq!(it.transcript(), "> -3.\n");

    // A negative divisor negates the quotient, not the remainder logic.
    let it = run("\\count0=5 \\divide\\count0 by -2 \\showthe\\count0");
    assert_eq!(it.transcript(), "> -2.\n");
}

#[test]
fn rule_failure_divide_truncates_toward_zero_1() {
    // An exact division needs no truncation: 8 divided by 2 is 4.
    let it = run("\\count0=8 \\divide\\count0 by 2 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 4.\n");
}

#[test]
fn rule_success_divide_by_zero_is_reported() {
    let it = run("\\count0=7 \\divide\\count0 by 0 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 7.\n");
    assert!(has(&it, &DiagnosticKind::ArithmeticOverflow));
}

#[test]
fn rule_failure_divide_by_zero_is_reported_1() {
    // A divisor of 1 is not an error.
    let it = run("\\count0=7 \\divide\\count0 by 1 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 7.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_overflow_is_reported() {
    // 2000000000 doubled does not fit in 32 bits, and the register is left
    // alone.
    let it = run("\\count0=2000000000 \\multiply\\count0 by 2 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 2000000000.\n");
    assert!(has(&it, &DiagnosticKind::ArithmeticOverflow));

    // The same for a dimension: 1pt times 100000 overflows.
    let it = run("\\dimen0=1pt \\multiply\\dimen0 by 100000 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
    assert!(has(&it, &DiagnosticKind::ArithmeticOverflow));
}

#[test]
fn rule_failure_overflow_is_reported_1() {
    // A product that fits is not reported.
    let it = run("\\dimen0=1pt \\multiply\\dimen0 by 3 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 3.0pt.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// Glue
// ----------------------------------------------------------------

#[test]
fn rule_success_glue_advance_uses_the_higher_order() {
    // 2fil plus 4fill is 4fill: the higher order wins and replaces the lower
    // one.  trip.tex line 35 does the same with 2fil and 5filll.
    let it = run("\\skip0=1pt plus 2fil \\skip1=3pt plus 4fill minus 5pt \
                  \\advance\\skip0 by \\skip1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 4.0pt plus 4.0fill minus 5.0pt.\n");

    // A zero component has no order, so a zero stretch does not win.
    let it = run("\\skip0=1pt plus 2fil \\skip1=3pt plus 0fill \
                  \\advance\\skip0 by \\skip1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 4.0pt plus 2.0fil.\n");
}

#[test]
fn rule_failure_glue_advance_uses_the_higher_order_1() {
    // Equal orders add, which is the other half of the rule.
    let it = run("\\skip0=1pt plus 2fil \\skip1=1pt plus 3fil \
                  \\advance\\skip0 by \\skip1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 2.0pt plus 5.0fil.\n");
}

#[test]
fn rule_success_glue_multiply_scales_every_component() {
    // trip.tex line 37: the order survives, only the components change.
    let it = run("\\skip0=1pt plus 2fil minus 3fill \\multiply\\skip0 by -2 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> -2.0pt plus -4.0fil minus -6.0fill.\n");
}

#[test]
fn rule_failure_glue_multiply_scales_every_component_1() {
    // \divide scales the same three components.
    let it = run("\\skip0=4pt plus 2fil minus 6fill \\divide\\skip0 by 2 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 2.0pt plus 1.0fil minus 3.0fill.\n");
}

#[test]
fn rule_success_a_zero_glue_is_printed_without_orders() {
    // trap_zero_glue: multiplying by zero leaves zero_glue, not "0.0pt plus
    // 0.0fil".
    let it = run("\\skip0=1pt plus 2fil \\multiply\\skip0 by 0 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 0.0pt.\n");
}

#[test]
fn rule_failure_a_zero_glue_is_printed_without_orders_1() {
    // A non-zero specification keeps its orders when it is multiplied by one.
    let it = run("\\skip0=1pt plus 2fil \\multiply\\skip0 by 1 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt plus 2.0fil.\n");
}

// ----------------------------------------------------------------
// The register itself
// ----------------------------------------------------------------

#[test]
fn rule_success_the_register_must_be_a_register() {
    // "You can't use `\relax' after \advance": the token is consumed and
    // nothing changes.
    let it = run("\\count0=1 \\advance\\relax by 5 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 1.\n");
    assert!(reports(&it, "You can't use"));
    assert!(reports(&it, "after \\advance"));
}

#[test]
fn rule_failure_the_register_must_be_a_register_1() {
    // The primitive counts as a register name, and so does a \countdef alias.
    let it = run("\\countdef\\z=5 \\z=1 \\advance\\z by 5 \\showthe\\count5");
    assert_eq!(it.transcript(), "> 6.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

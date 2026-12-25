//! e-TeX's four expression scanners: `\\numexpr`, `\\dimexpr`,
//! `\\glueexpr` and `\\muexpr`.
//!
//! Test names follow the obligations in spec/expr.allium.

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

// ----------------------------------------------------------------
// rule-success.AnExpressionAddsAndSubtracts
// ----------------------------------------------------------------

#[test]
fn rule_success_an_expression_adds_and_subtracts() {
    // Left to right: 5-2-1 is 2.
    let it = run(r"\message{[\the\numexpr 1+2-3\relax][\the\numexpr 5-2-1\relax]}");
    assert_eq!(it.transcript(), "[0][2]");
}

#[test]
fn rule_failure_an_expression_adds_and_subtracts_1() {
    // Parentheses change the grouping, which is what makes the plain
    // left-to-right order a claim worth testing.
    let it = run(r"\message{[\the\numexpr 5-(2-1)\relax]}");
    assert_eq!(it.transcript(), "[4]");
}

// ----------------------------------------------------------------
// rule-success.AnExpressionMultipliesAndDivides
// ----------------------------------------------------------------

#[test]
fn rule_success_an_expression_multiplies_and_divides() {
    // Half away from zero: 7/2 is 4 and -7/2 is -4.
    let it =
        run(r"\message{[\the\numexpr 2*3\relax][\the\numexpr 7/2\relax][\the\numexpr -7/2\relax]}");
    assert_eq!(it.transcript(), "[6][4][-4]");
}

#[test]
fn rule_failure_an_expression_multiplies_and_divides_1() {
    // An exact division needs no rounding: 8/2 is 4, and truncation would
    // agree, which is why the rounding case above uses 7/2.
    let it = run(r"\message{[\the\numexpr 8/2\relax]}");
    assert_eq!(it.transcript(), "[4]");
}

// ----------------------------------------------------------------
// rule-success.AMultiplicationFollowedByADivisionRoundsOnce
// ----------------------------------------------------------------

#[test]
fn rule_success_a_multiplication_followed_by_a_division_rounds_once() {
    // One step: 8000pt*1000/1000 stays in range and is exactly 8000pt.
    let it = run(r"\message{[\the\dimexpr 8000pt*1000/1000\relax]}");
    assert_eq!(it.transcript(), "[8000.0pt]");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_a_multiplication_followed_by_a_division_rounds_once_1() {
    // Without the division the multiplication alone is out of range, which
    // is what the single step avoids.
    let it = run(r"\message{[\the\dimexpr 8000pt*1000\relax]}");
    assert_eq!(it.transcript(), "[0.0pt]");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::ArithmeticOverflow));
}

// ----------------------------------------------------------------
// rule-success.ParenthesesGroupAnExpression
// ----------------------------------------------------------------

#[test]
fn rule_success_parentheses_group_an_expression() {
    let it = run(r"\message{[\the\numexpr (1+2)*3\relax]}");
    assert_eq!(it.transcript(), "[9]");
}

#[test]
fn rule_failure_parentheses_group_an_expression_1() {
    // Without them multiplication binds tighter: 1+2*3 is 7.
    let it = run(r"\message{[\the\numexpr 1+2*3\relax]}");
    assert_eq!(it.transcript(), "[7]");
}

// ----------------------------------------------------------------
// rule-success.TheResultKeepsTheLevelOfTheExpression
// ----------------------------------------------------------------

#[test]
fn rule_success_the_result_keeps_the_level_of_the_expression() {
    let it = run(
        r"\message{[\the\dimexpr 1pt+2pt\relax][\the\glueexpr 1pt plus 2fil\relax][\the\muexpr 1mu+2mu\relax]}",
    );
    assert_eq!(it.transcript(), "[3.0pt][1.0pt plus 2.0fil][3.0mu]");
}

#[test]
fn rule_failure_the_result_keeps_the_level_of_the_expression_1() {
    // \numexpr has no unit at all.
    let it = run(r"\message{[\the\numexpr 1+2\relax]}");
    assert_eq!(it.transcript(), "[3]");
}

// ----------------------------------------------------------------
// rule-success.AnOverflowIsReportedAndTheResultIsZero
// ----------------------------------------------------------------

#[test]
fn rule_success_an_overflow_is_reported_and_the_result_is_zero() {
    let it = run(r"\message{[\the\numexpr 2000000000*2\relax]}");
    assert_eq!(it.transcript(), "[0]");
    assert_eq!(
        it.diagnostics()
            .iter()
            .filter(|d| d.kind == DiagnosticKind::ArithmeticOverflow)
            .count(),
        1
    );
}

#[test]
fn rule_failure_an_overflow_is_reported_and_the_result_is_zero_1() {
    // Just inside the range: 2000000000+1 is a number, and nothing is said.
    let it = run(r"\message{[\the\numexpr 2000000000+1\relax]}");
    assert_eq!(it.transcript(), "[2000000001]");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// ----------------------------------------------------------------
// rule-success.TheExpressionEndsAtRelax
// ----------------------------------------------------------------

#[test]
fn rule_success_the_expression_ends_at_relax() {
    // The \relax is consumed, so the next expression is read as a new one.
    let it = run(r"\message{[\the\numexpr 1+2\relax][\the\numexpr 3*4\relax]}");
    assert_eq!(it.transcript(), "[3][12]");
}

#[test]
fn rule_failure_the_expression_ends_at_relax_1() {
    // Without it the closing brace ends the expression and is put back, so
    // the message still closes.
    let it = run(r"\message{[\the\numexpr 1+2]}");
    assert_eq!(it.transcript(), "[3]");
}

#[test]
fn an_expression_reads_its_tokens_expanded() {
    // `@<Get the next non-blank non-call token@>` is `get_x_token`
    // (tex.web:8220), so a macro after a number is expanded before the
    // scanner looks at it: `\m` becomes `+2` and the sum goes on.  Reading
    // the token raw ended the expression at `\m`, which is how expl3's
    // `\int_step_function:nnnN` lost its second argument -- it scans
    // `\number\numexpr #2 \expandafter\__int_sep:` and needs the
    // `\expandafter` expanded before the delimiter scan starts.
    let it = run(r"\def\m{+2}\def\p{3}\message{[\the\numexpr 1 \m][\the\numexpr 1 + \p]}");
    assert_eq!(it.transcript(), "[3][4]");
}

// ----------------------------------------------------------------
// rule-success.AnExpressionIsOnlyAValue
// ----------------------------------------------------------------

#[test]
fn rule_success_an_expression_is_only_a_value() {
    // In horizontal mode the scanner is refused, in the mode it was used in,
    // and it reads nothing: \numexpr is a last_item, not a command
    // (tex.web:20430).
    let it = run(r"a\numexpr 1+1\relax b");
    assert_eq!(
        it.diagnostics()[0].kind,
        DiagnosticKind::CantUseInHorizontalMode { name: "numexpr" }
    );
}

#[test]
fn rule_failure_an_expression_is_only_a_value_1() {
    // The same refusal names the vertical mode, so the message follows the
    // mode and not the primitive.
    let it = run(r"\dimexpr 1pt\relax");
    assert_eq!(
        it.diagnostics()[0].kind,
        DiagnosticKind::CantUseInVerticalMode { name: "dimexpr" }
    );
}

// ----------------------------------------------------------------
// AnExpressionIsAUnitOfMeasurement
// ----------------------------------------------------------------

#[test]
fn rule_success_an_expression_is_a_unit_of_measurement() {
    // `scan_dimen` looks for a unit in the internal quantities as well, so
    // the number multiplies the whole expression (tex.web:8965): two of
    // `4pt` are 8pt.  An internal integer is a unit of raw sp
    // (tex.web:8982), so three of `2+2` sp are 12sp = 0.00018pt.
    let it = run(
        concat!(
            r"\message{[\the\dimexpr 2\dimexpr 4pt\relax\relax]",
            r"[\the\dimexpr 3\numexpr 2+2\relax\relax]}"
        ),
    );
    assert_eq!(it.transcript(), "[8.0pt][0.00018pt]");
}

#[test]
fn rule_failure_an_expression_is_a_unit_of_measurement_1() {
    // The factor multiplies the expression's value, not its tokens: the
    // `2` is a dimen factor and the `4pt` inside still a dimension.
    let it = run(r"\dimen0=2\dimexpr 1in\relax \message{[\the\dimen0]}");
    assert_eq!(it.transcript(), "[144.53998pt]");
}

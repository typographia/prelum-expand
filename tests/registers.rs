//! Registers: \count and \dimen, their aliases, and the save stack.
//!
//! Test names follow the obligations in spec/registers.allium.

use prelum_box::Node;
use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

/// max_dimen (tex.web): the largest dimension TeX will produce.
const MAX_DIMEN: i32 = (1 << 30) - 1;

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn count(it: &Interpreter, i: u16) -> i32 {
    it.expander().eqtb().count(i)
}

fn dimen(it: &Interpreter, i: u16) -> i32 {
    it.expander().eqtb().dimen(i)
}

/// The width of the first node of a box register, which must be glue.
fn glue_width(it: &Interpreter, n: u16) -> i32 {
    match it.expander().eqtb().box_register(n).expect("a box") {
        Node::VList(b) => match &b.list[0] {
            Node::Glue(g) => g.width,
            other => panic!("expected glue, got {other:?}"),
        },
        other => panic!("register {n} does not hold a vbox: {other:?}"),
    }
}

// ----------------------------------------------------------------
// \count
// ----------------------------------------------------------------

#[test]
fn rule_success_count_assignment_takes_effect() {
    let it = run("\\count0=5");
    assert_eq!(count(&it, 0), 5);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_count_assignment_takes_effect_1() {
    // Only the named register changes.
    let it = run("\\count1=5");
    // `\count0` is plain's `\pageno`, which stays at its first page
    // number.
    assert_eq!(count(&it, 0), 1);
    assert_eq!(count(&it, 1), 5);
}

#[test]
fn rule_success_count_assignment_is_local() {
    // Back to plain's `\pageno`, which is 1 on the first page.
    let it = run("{\\count0=5}");
    assert_eq!(count(&it, 0), 1);
}

#[test]
fn rule_failure_count_assignment_is_local_1() {
    // Only the assignment inside the group is undone.
    let it = run("\\count0=5\\begingroup\\count0=6\\endgroup");
    assert_eq!(count(&it, 0), 5);
}

#[test]
fn rule_success_global_count_survives_the_group() {
    let it = run("{\\global\\count0=5}");
    assert_eq!(count(&it, 0), 5);
}

#[test]
fn rule_failure_global_count_survives_the_group_1() {
    // \global outside a group is just an assignment.
    let it = run("\\global\\count0=5");
    assert_eq!(count(&it, 0), 5);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_global_count_survives_the_group_2() {
    // A local assignment first leaves a save-stack entry for the register,
    // and the global one still wins (tex.web:6070): pdftex prints 3.
    let it = run("\\count0=1\\begingroup\\count0=2\\global\\count0=3\\endgroup");
    assert_eq!(count(&it, 0), 3);
}

#[test]
fn rule_success_count_def_aliases_a_register() {
    let it = run("\\countdef\\c=3 \\c=7");
    assert_eq!(count(&it, 3), 7);
}

#[test]
fn rule_failure_count_def_aliases_a_register_1() {
    // The alias is slot 3, not slot 0.
    let it = run("\\countdef\\c=3 \\c=7");
    assert_eq!(count(&it, 0), 1);
}

// ----------------------------------------------------------------
// \dimen
// ----------------------------------------------------------------

#[test]
fn rule_success_dimen_assignment_takes_effect() {
    // 1.5pt is 1.5 * 65536 scaled points.
    let it = run("\\dimen0=1.5pt");
    assert_eq!(dimen(&it, 0), 98_304);
}

#[test]
fn rule_failure_dimen_assignment_takes_effect_1() {
    let it = run("\\dimen1=1.5pt");
    assert_eq!(dimen(&it, 0), 0);
    assert_eq!(dimen(&it, 1), 98_304);
}

#[test]
fn rule_success_dimen_unit_conversion_is_exact() {
    // 1in = 72.27pt = 7227/100 pt, which is 4736286sp after rounding.
    let it = run("\\dimen0=1in");
    assert_eq!(dimen(&it, 0), 4_736_286);
}

#[test]
fn rule_failure_dimen_unit_conversion_is_exact_1() {
    // sp needs no conversion at all.
    let it = run("\\dimen0=1sp");
    assert_eq!(dimen(&it, 0), 1);
}

#[test]
fn rule_success_dimen_accepts_a_register_as_its_value() {
    let it = run("\\dimen0=12pt \\dimen1=\\dimen0");
    assert_eq!(dimen(&it, 0), 786_432);
    assert_eq!(dimen(&it, 1), 786_432);
}

#[test]
fn rule_failure_dimen_accepts_a_register_as_its_value_1() {
    // A leading minus applies to the register's value.
    let it = run("\\dimen0=12pt \\dimen1=-\\dimen0");
    assert_eq!(dimen(&it, 1), -786_432);
}

#[test]
fn rule_success_dimen_is_clamped_when_too_large() {
    let it = run("\\dimen0=100000pt");
    assert_eq!(dimen(&it, 0), MAX_DIMEN);
    assert_eq!(it.diagnostics().len(), 1);
}

#[test]
fn rule_failure_dimen_is_clamped_when_too_large_1() {
    let it = run("\\dimen0=10pt");
    assert_eq!(dimen(&it, 0), 655_360);
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// register numbers
// ----------------------------------------------------------------

#[test]
fn rule_success_bad_register_code_becomes_zero() {
    // "I changed this one to zero": the assignment lands on \count0.
    // 32767 is the largest register e-TeX accepts (pdftex.web:39416).
    let it = run("\\count40000=5");
    assert_eq!(count(&it, 0), 5);
    assert_eq!(it.diagnostics().len(), 1);
}

#[test]
fn the_e_tex_register_range_is_accepted() {
    // 256 is past classic TeX's 255 but inside e-TeX's 32767, and LaTeX's
    // allocation scheme starts there (`\count256`).
    for number in [256u16, 300, 32767] {
        let it = run(&format!("\\count{number}=5"));
        assert_eq!(count(&it, number), 5, "\\count{number}");
        assert!(it.diagnostics().is_empty(), "\\count{number}");
    }
}

#[test]
fn rule_failure_bad_register_code_becomes_zero_1() {
    let it = run("\\count3=5");
    assert_eq!(count(&it, 3), 5);
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// the conversion table, checked against pdftex
// ----------------------------------------------------------------

#[test]
fn dimen_units_match_pdftex() {
    // Each value is what pdftex prints for \number\dimen0 after the same
    // assignment.  The ratios are tex.web:9013.
    let cases: &[(&str, i32)] = &[
        ("1in", 4_736_286),
        ("1.5pt", 98_304),
        ("1cm", 1_864_679),
        ("1mm", 186_467),
        ("1bp", 65_781),
        ("1dd", 70_124),
        ("1cc", 841_489),
        ("1pc", 786_432),
        ("1sp", 1),
        ("0.1pt", 6_554),
        ("1.234567pt", 80_909),
    ];
    for (value, expected) in cases {
        let it = run(&format!("\\dimen0={value}"));
        assert_eq!(dimen(&it, 0), *expected, "{value}");
        assert_eq!(it.diagnostics().len(), 0, "{value}");
    }
}

// ----------------------------------------------------------------
// the continental decimal point
// ----------------------------------------------------------------

#[test]
fn rule_success_dimension_accepts_a_comma_as_the_decimal_point() {
    // tex.web:8689: a comma is the European decimal point, so 1,5pt is 1.5pt.
    let it = run("\\dimen0=1,5pt");
    assert_eq!(dimen(&it, 0), 98_304);
    assert_eq!(it.diagnostics().len(), 0);

    // And a leading point means zero, so ,5pt is half a point.
    let it = run("\\dimen0=,5pt");
    assert_eq!(dimen(&it, 0), 32_768);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_dimension_accepts_a_comma_as_the_decimal_point_1() {
    // The comma is a point, not a thousands separator: 15pt is ten times
    // 1,5pt.
    let it = run("\\dimen0=15pt");
    assert_eq!(dimen(&it, 0), 983_040);
}
#[test]
fn rule_success_a_count_is_read_as_points() {
    // An integer is a number of units, so a count with no unit is that many
    // points: 1 * 65536 scaled points, and the missing unit is reported.
    let it = run("\\count0=1 \\dimen0=\\count0");
    assert_eq!(dimen(&it, 0), 65_536);
    assert_eq!(it.diagnostics().len(), 1);
    assert_eq!(it.diagnostics()[0].kind, DiagnosticKind::IllegalUnit);
}

#[test]
fn rule_failure_a_count_is_read_as_points_1() {
    // A unit may still be written, and then nothing is reported: sp keeps the
    // number as scaled points, pt multiplies it.
    let it = run("\\count0=1 \\dimen0=\\count0 sp");
    assert_eq!(dimen(&it, 0), 1);
    assert_eq!(it.diagnostics().len(), 0);

    let it = run("\\count0=1 \\dimen0=\\count0 pt");
    assert_eq!(dimen(&it, 0), 65_536);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_a_dimension_unit_may_be_an_internal() {
    // A dimension internal is the unit, so 2\dimen0 with \dimen0=2pt is 4pt.
    let it = run("\\dimen0=2pt \\setbox0=\\vbox{\\vskip 2\\dimen0}");
    assert_eq!(glue_width(&it, 0), 4 * 65_536);
    // An integer internal is its value in scaled points: 2\count0 with
    // \count0=3 is 6sp, which prints as 0.00009pt (tex.web:8982).
    let it = run("\\count0=3 \\setbox0=\\vbox{\\vskip 2\\count0}");
    assert_eq!(glue_width(&it, 0), 6);
}

// ----------------------------------------------------------------
// rule-success.AnInternalUnitTruncatesTheFraction
// rule-failure.AnInternalUnitTruncatesTheFraction.1
// ----------------------------------------------------------------

#[test]
fn rule_success_an_internal_unit_truncates_the_fraction() {
    // 0.01001 of a 1.001pt unit is 656.7sp, and xn_over_d truncates, so the
    // register holds 656 and prints 0.01001pt (tex.web:8977, pdftex agrees).
    let it = run("\\dimen0=1.001pt \\dimen1=0.01001\\dimen0");
    assert_eq!(dimen(&it, 1), 656);
}

#[test]
fn rule_failure_an_internal_unit_truncates_the_fraction_1() {
    // A whole number of units is nx_plus_y with no fraction, so nothing is
    // truncated: three units of 1.001pt are 3.003pt.
    let it = run("\\dimen0=1.001pt \\dimen1=3\\dimen0");
    assert_eq!(dimen(&it, 1), 196_806);
}

#[test]
fn rule_failure_a_dimension_unit_may_be_an_internal_1() {
    // The fraction is nx_plus_y, so 0.5\dimen0 with 3pt is 1.5pt.
    let it = run("\\dimen0=3pt \\setbox0=\\vbox{\\vskip 0.5\\dimen0}");
    assert_eq!(glue_width(&it, 0), 98_304);
}

// ----------------------------------------------------------------
// \globaldefs
// ----------------------------------------------------------------

#[test]
fn rule_success_globaldefs_makes_assignments_global() {
    // A positive `\globaldefs` makes every assignment global, even inside a
    // group (tex.web:23200).
    let it = run("{\\globaldefs=1 \\count0=5}\\message{\\the\\count0}");
    assert_eq!(count(&it, 0), 5);
    assert_eq!(it.transcript(), "5");
}

#[test]
fn rule_success_negative_globaldefs_makes_global_local() {
    // A negative one makes even `\global` local.
    let it = run("{\\globaldefs=-1 \\global\\count0=7}\\message{\\the\\count0}");
    assert_eq!(count(&it, 0), 1);
    assert_eq!(it.transcript(), "1");
}

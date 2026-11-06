//! Muglue: the mu unit, \muskip and the three mu glue parameters.
//!
//! Test names follow the obligations in spec/muglue.allium.

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// iniTeX before any format: every parameter is zero.
fn run_initex(src: &str) -> Interpreter {
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn has(it: &Interpreter, kind: &DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

// ----------------------------------------------------------------
// The parameters
// ----------------------------------------------------------------

#[test]
fn rule_success_a_mu_glue_parameter_takes_mu_units() {
    // trip.tex line 51, exactly.
    let it = run("\\thinmuskip 1mu plus 2fill minus 3mu \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 1.0mu plus 2.0fill minus 3.0mu.\n");

    // Line 53: a negative width.
    let it = run("\\thickmuskip -4mu \\showthe\\thickmuskip");
    assert_eq!(it.transcript(), "> -4.0mu.\n");
}

#[test]
fn rule_failure_a_mu_glue_parameter_takes_mu_units_1() {
    // Line 52: no stretch, so no "plus".
    let it = run("\\medmuskip 2mu minus 3mu \\showthe\\medmuskip");
    assert_eq!(it.transcript(), "> 2.0mu minus 3.0mu.\n");
}

#[test]
fn rule_success_mu_glue_is_printed_in_mu() {
    let it = run("\\thinmuskip 1mu plus 2fill minus 3mu \\show\\thinmuskip");
    assert_eq!(
        it.transcript(),
        "> \\thinmuskip=1.0mu plus 2.0fill minus 3.0mu.\n"
    );

    let it = run("\\thinmuskip=1mu plus 2fill \\message{\\the\\thinmuskip}");
    assert_eq!(it.transcript(), "1.0mu plus 2.0fill");
}

#[test]
fn rule_failure_mu_glue_is_printed_in_mu_1() {
    // The unit printed is the parameter's, not the one written: pt is legal
    // in a mu scan and the value prints in mu.
    let it = run("\\thinmuskip=1pt \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// The registers
// ----------------------------------------------------------------

#[test]
fn rule_success_a_mu_glue_register_holds_mu_glue() {
    let it = run("\\muskip0=1mu plus 2mu \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 1.0mu plus 2.0mu.\n");

    // \muskipdef aliases one register, and the alias shows as \muskip3.
    let it = run("\\muskipdef\\m=3 \\m=2mu \\showthe\\muskip3 \\show\\m");
    assert_eq!(it.transcript(), "> 2.0mu.\n> \\m=\\muskip3.\n");
}

#[test]
fn rule_failure_a_mu_glue_register_holds_mu_glue_1() {
    // Registers are distinct slots.
    let it = run("\\muskip0=1mu \\showthe\\muskip1");
    assert_eq!(it.transcript(), "> 0.0mu.\n");
}

#[test]
fn rule_success_a_mu_glue_assignment_is_local() {
    let it = run("\\thinmuskip=1mu {\\thinmuskip=2mu} \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 1.0mu.\n");

    let it = run("\\muskip0=1mu {\\muskip0=2mu} \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
}

#[test]
fn rule_failure_a_mu_glue_assignment_is_local_1() {
    let it = run("\\thinmuskip=1mu \\thinmuskip=2mu \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 2.0mu.\n");
}

#[test]
fn rule_success_mu_glue_copies_another_internal() {
    let it = run("\\muskip0=1mu plus 2fil \\muskip1=\\muskip0 \\showthe\\muskip1");
    assert_eq!(it.transcript(), "> 1.0mu plus 2.0fil.\n");

    let it = run("\\muskip0=3mu \\thinmuskip=\\muskip0 \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 3.0mu.\n");

    let it = run("\\thinmuskip=4mu \\muskip0=\\thinmuskip \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 4.0mu.\n");
}

#[test]
fn rule_failure_mu_glue_copies_another_internal_1() {
    // A copy is a copy: changing the source does not reach it.
    let it = run("\\muskip0=1mu \\muskip1=\\muskip0 \\muskip0=2mu \\showthe\\muskip1");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
}

// ----------------------------------------------------------------
// Mixing the units
// ----------------------------------------------------------------

#[test]
fn rule_success_mixing_mu_and_pt_is_reported() {
    // mu into pt: the numbers are kept, so 1mu becomes 1.0pt.
    let it = run("\\muskip0=1mu \\skip0=\\muskip0 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IncompatibleGlueUnits));

    // pt into mu: the same, in the other direction.
    let it = run("\\skip0=1pt \\thinmuskip=\\skip0 \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
    assert!(has(&it, &DiagnosticKind::IncompatibleGlueUnits));
}

#[test]
fn rule_failure_mixing_mu_and_pt_is_reported_1() {
    // Like units are not reported.
    let it = run("\\muskip0=1mu \\muskip1=\\muskip0 \\showthe\\muskip1");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_a_mu_glue_is_its_width_below_the_mu_level() {
    // 2mu is 131072 scaled points, so \dimen0 is 2.0pt and \count0 is
    // 131072 -- and each read reports the mix once.
    let it = run("\\muskip0=2mu \\dimen0=\\muskip0 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 2.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IncompatibleGlueUnits));

    let it = run("\\muskip0=2mu \\count0=\\muskip0 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 131072.\n");
    assert!(has(&it, &DiagnosticKind::IncompatibleGlueUnits));
}

#[test]
fn rule_failure_a_mu_glue_is_its_width_below_the_mu_level_1() {
    // The width, not the stretch.
    let it = run("\\muskip0=2mu plus 3mu \\count0=\\muskip0 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 131072.\n");
}

// ----------------------------------------------------------------
// Arithmetic and the unit itself
// ----------------------------------------------------------------

#[test]
fn rule_success_advance_adds_to_a_mu_glue_register() {
    // The higher order wins, as it does for pt glue.
    let it = run("\\muskip0=1mu plus 2fil \\advance\\muskip0 by 1mu plus 3fill \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 2.0mu plus 3.0fill.\n");

    let it = run("\\thinmuskip=1mu \\advance\\thinmuskip by 2mu \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 3.0mu.\n");
}

#[test]
fn rule_failure_advance_adds_to_a_mu_glue_register_1() {
    // The register named is the one that changes.
    let it = run("\\muskip0=1mu \\advance\\muskip1 by 2mu \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
}

#[test]
fn rule_success_the_mu_unit_exists_only_in_mu_context() {
    // \dimen0=1mu: mu is not a unit here, so TeX reports and uses pt.
    let it = run("\\dimen0=1mu \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IllegalUnit));
}

#[test]
fn rule_failure_the_mu_unit_exists_only_in_mu_context_1() {
    // A point is a point in a dimension scan.
    let it = run("\\dimen0=1pt \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_mu_glue_starts_at_zero() {
    // iniTeX zeroes the whole glue region.  `Interpreter::plain` has
    // plain.tex's values (3mu, 4mu and 5mu), so this asks the constructor
    // the rule is about.
    let it = run_initex("\\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 0.0mu.\n");

    let it = run_initex("\\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 0.0mu.\n");

    let it = run_initex("\\show\\thickmuskip");
    assert_eq!(it.transcript(), "> \\thickmuskip=0.0mu.\n");
}

#[test]
fn rule_failure_mu_glue_starts_at_zero_1() {
    // Once assigned, zero is gone.
    let it = run("\\thinmuskip=1mu \\showthe\\thinmuskip");
    assert_eq!(it.transcript(), "> 1.0mu.\n");
}

// ----------------------------------------------------------------
// The trip.tex block
// ----------------------------------------------------------------

/// Lines 51-53 of trip.tex, verbatim.
#[test]
fn trip_muskip_block_lands() {
    let it = run("\\thinmuskip 1mu plus 2fill minus 3mu\
         \\medmuskip 2mu minus 3mu\
         \\thickmuskip -4mu\
         \\showthe\\thinmuskip \\showthe\\medmuskip \\showthe\\thickmuskip");
    assert_eq!(
        it.transcript(),
        "> 1.0mu plus 2.0fill minus 3.0mu.\n\
         > 2.0mu minus 3.0mu.\n\
         > -4.0mu.\n"
    );
    assert_eq!(it.diagnostics().len(), 0);
}

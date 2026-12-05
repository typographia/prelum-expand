//! The internal parameters: \tolerance, \parindent and \parskip.
//!
//! Test names follow the obligations in spec/parameters.allium: every
//! obligation id, snake-cased, is a test name here.  tools/check-obligations.py
//! fails when one is missing.

use prelum_expand::{DiagnosticKind, FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// cmr10, read from the reference tree, as a font source.
struct Cmr10;

impl FontSource for Cmr10 {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name != b"cmr10" {
            return None;
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm");
        std::fs::read(path).ok()
    }
}

/// A run with cmr10 as the current font, or `None` when the reference tree is
/// not checked out.
fn run_with_cmr10(src: &str) -> Option<Interpreter> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm");
    if !path.exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

fn has(it: &Interpreter, kind: &DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

// ----------------------------------------------------------------
// The three scanners
// ----------------------------------------------------------------

#[test]
fn rule_success_an_integer_parameter_takes_an_integer() {
    let it = run("\\tolerance=10000 \\showthe\\tolerance");
    assert_eq!(it.transcript(), "> 10000.\n");

    // The equals sign is optional.
    let it = run("\\tolerance 10000 \\showthe\\tolerance");
    assert_eq!(it.transcript(), "> 10000.\n");

    // A negative value is an ordinary integer.
    let it = run("\\looseness=-1 \\showthe\\looseness");
    assert_eq!(it.transcript(), "> -1.\n");
}

#[test]
fn rule_failure_an_integer_parameter_takes_an_integer_1() {
    // The assignment names one slot, so its neighbour keeps its own value --
    // plain.tex sets \pretolerance to 100 (plain.tex:281) and the 300 here
    // must not reach it.
    let it = run("\\tolerance=300 \\showthe\\pretolerance");
    assert_eq!(it.transcript(), "> 100.\n");
}

#[test]
fn rule_success_a_dimension_parameter_takes_a_dimension() {
    // trip.tex lines 46-47: \splitmaxdepth -2pt \\boxmaxdepth 1000pt.
    let it = run("\\boxmaxdepth 1000pt \\showthe\\boxmaxdepth");
    assert_eq!(it.transcript(), "> 1000.0pt.\n");

    let it = run("\\splitmaxdepth -2pt \\showthe\\splitmaxdepth");
    assert_eq!(it.transcript(), "> -2.0pt.\n");
}

#[test]
fn rule_failure_a_dimension_parameter_takes_a_dimension_1() {
    // A dimension parameter is not a glue parameter: its neighbour keeps its
    // own value, and \\mathsurround starts at 0pt.
    let it = run("\\parindent=1pt \\showthe\\mathsurround");
    assert_eq!(it.transcript(), "> 0.0pt.\n");
    // \\boxmaxdepth starts at \\maxdimen, as tex.web:2320 sets it.
    let it = run("\\parindent=1pt \\showthe\\boxmaxdepth");
    assert_eq!(it.transcript(), "> 16383.99998pt.\n");
}

#[test]
fn rule_success_a_glue_parameter_takes_three_components() {
    // trip.tex line 44, exactly.  The minus in "-0pt" is a sign on zero, so
    // the width is 0 and prints without one.
    let it = run("\\parskip -0pt plus 42pt minus 8pt \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 0.0pt plus 42.0pt minus 8.0pt.\n");
}

#[test]
fn rule_failure_a_glue_parameter_takes_three_components_1() {
    // A missing minus is a zero shrink, which print_glue omits.
    let it = run("\\baselineskip=10pt plus 41pt \\showthe\\baselineskip");
    assert_eq!(it.transcript(), "> 10.0pt plus 41.0pt.\n");
}

// ----------------------------------------------------------------
// The save stack
// ----------------------------------------------------------------

#[test]
fn rule_success_a_parameter_assignment_is_local() {
    let it = run("\\parskip=1pt {\\parskip=2pt} \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
}

#[test]
fn rule_failure_a_parameter_assignment_is_local_1() {
    // Without the group the assignment stands.
    let it = run("\\parskip=1pt \\parskip=2pt \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 2.0pt.\n");
}

#[test]
fn rule_success_a_global_parameter_survives_the_group() {
    let it = run("\\parskip=1pt {\\global\\parskip=2pt} \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 2.0pt.\n");
}

#[test]
fn rule_failure_a_global_parameter_survives_the_group_1() {
    // A local assignment inside the group is undone.
    let it = run("\\parskip=1pt {\\parskip=2pt} \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
}

// ----------------------------------------------------------------
// The value
// ----------------------------------------------------------------

#[test]
fn rule_success_the_value_may_come_from_another_internal() {
    let it = run("\\skip0=3pt plus 2fil \\parskip=\\skip0 \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 3.0pt plus 2.0fil.\n");

    let it = run("\\dimen0=5pt \\parindent=\\dimen0 \\showthe\\parindent");
    assert_eq!(it.transcript(), "> 5.0pt.\n");
}

#[test]
fn rule_failure_the_value_may_come_from_another_internal_1() {
    // The source is read, not moved: \skip0 keeps its value.
    let it = run("\\skip0=3pt \\parskip=\\skip0 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 3.0pt.\n");
}

#[test]
fn rule_success_the_reads_a_parameter() {
    let it = run("\\tolerance=123 \\message{\\the\\tolerance}");
    assert_eq!(it.transcript(), "123");

    let it = run("\\parskip=1pt plus 2pt \\message{\\the\\parskip}");
    assert_eq!(it.transcript(), "1.0pt plus 2.0pt");
}

#[test]
fn rule_failure_the_reads_a_parameter_1() {
    // \the reads the parameter that follows it, and nothing else.
    let it = run("\\parindent=1pt \\message{\\the\\tolerance}");
    assert_eq!(it.transcript(), "200");
}

#[test]
fn rule_success_a_glue_parameter_is_its_width_below_the_glue_level() {
    let it = run("\\parskip=10pt plus 2fil \\dimen0=\\parskip \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 10.0pt.\n");

    let it = run("\\parskip=10pt plus 2fil \\count0=\\parskip \\showthe\\count0");
    assert_eq!(it.transcript(), "> 655360.\n");
}

#[test]
fn rule_failure_a_glue_parameter_is_its_width_below_the_glue_level_1() {
    // The width, not the stretch: 10pt plus 2fil is 655360sp, not 131072.
    let it = run("\\parskip=10pt plus 2fil \\count0=\\parskip \\showthe\\count0");
    assert_eq!(it.transcript(), "> 655360.\n");
}

// ----------------------------------------------------------------
// \show, \let and the arithmetic commands
// ----------------------------------------------------------------

#[test]
fn rule_success_show_prints_the_parameter_and_its_value() {
    // \parskip starts at 0pt plus 1pt, which \show prints in full.
    let it = run("\\show\\parskip");
    assert_eq!(it.transcript(), "> \\parskip=0.0pt plus 1.0pt.\n");

    let it = run("\\show\\tolerance");
    assert_eq!(it.transcript(), "> \\tolerance=200.\n");

    let it = run("\\show\\parindent");
    assert_eq!(it.transcript(), "> \\parindent=20.0pt.\n");
}

#[test]
fn rule_failure_show_prints_the_parameter_and_its_value_1() {
    // The value shown is the current one, not the initial one.
    let it = run("\\parskip=1pt plus 2pt \\show\\parskip");
    assert_eq!(it.transcript(), "> \\parskip=1.0pt plus 2.0pt.\n");
}

#[test]
fn rule_success_let_copies_a_parameter_meaning() {
    let it = run("\\let\\x=\\parskip \\x=1pt \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 1.0pt.\n");

    let it = run("\\let\\x=\\parskip \\ifx\\x\\parskip \\message{Y}\\else\\message{N}\\fi");
    assert_eq!(it.transcript(), "Y");
}

#[test]
fn rule_failure_let_copies_a_parameter_meaning_1() {
    // Two parameters are different meanings, so \ifx is false.
    let it = run("\\let\\x=\\parskip \\ifx\\x\\baselineskip \\message{Y}\\else\\message{N}\\fi");
    assert_eq!(it.transcript(), "N");
}

#[test]
fn rule_success_advance_adds_to_a_parameter() {
    let it = run("\\tolerance=100 \\advance\\tolerance by 5 \\showthe\\tolerance");
    assert_eq!(it.transcript(), "> 105.\n");

    let it = run("\\parindent=1pt \\advance\\parindent by 2pt \\showthe\\parindent");
    assert_eq!(it.transcript(), "> 3.0pt.\n");

    // Glue keeps the higher order, as it does in a register.
    let it = run("\\parskip=1pt plus 2fil \\advance\\parskip by 1pt plus 3fill \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 2.0pt plus 3.0fill.\n");
}

#[test]
fn rule_failure_advance_adds_to_a_parameter_1() {
    // The parameter named is the one that changes.
    let it = run("\\parskip=1pt \\advance\\baselineskip by 2pt \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 1.0pt.\n");
}

#[test]
fn rule_success_multiply_and_divide_scale_a_parameter() {
    let it = run("\\tolerance=100 \\multiply\\tolerance by 3 \\showthe\\tolerance");
    assert_eq!(it.transcript(), "> 300.\n");

    let it = run("\\parskip=4pt plus 2fil \\divide\\parskip by 2 \\showthe\\parskip");
    assert_eq!(it.transcript(), "> 2.0pt plus 1.0fil.\n");
}

#[test]
fn rule_failure_multiply_and_divide_scale_a_parameter_1() {
    // \divide truncates toward zero, and the divisor is an integer.
    let it = run("\\tolerance=100 \\divide\\tolerance by 3 \\showthe\\tolerance");
    assert_eq!(it.transcript(), "> 33.\n");
}

// ----------------------------------------------------------------
// The initial values
// ----------------------------------------------------------------

#[test]
fn rule_success_parameters_start_at_their_initial_values() {
    // iniTeX zeroes every parameter and then sets eight of the integers
    // (tex.web:5235); the date is fixed at noon on 4 July 1776.
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\message{\\the\\tolerance,\\the\\mag,\\the\\hangafter,\\the\\maxdeadcycles,\\the\\escapechar,\\the\\day,\\the\\month,\\the\\year,\\the\\time}".to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "10000,1000,1,25,92,4,7,1776,720");

    // A dimension and a glue parameter start at zero: the values a document
    // expects are plain.tex's, not iniTeX's.
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\showthe\\baselineskip \\showthe\\parskip \\showthe\\parfillskip \\showthe\\parindent"
            .to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "> 0.0pt.\n> 0.0pt.\n> 0.0pt.\n> 0.0pt.\n");
}

#[test]
fn plain_starts_where_plain_tex_leaves_it() {
    // Until a format can be loaded, Interpreter::plain stands in for
    // plain.tex: it is iniTeX plus the parameters plain.tex assigns.
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\showthe\\baselineskip \\showthe\\parskip \\showthe\\parfillskip \\showthe\\maxdepth"
            .to_vec(),
    )));
    it.run();
    assert_eq!(
        it.transcript(),
        "> 12.0pt.\n> 0.0pt plus 1.0pt.\n> 0.0pt plus 1.0fil.\n> 4.0pt.\n"
    );
}

#[test]
fn rule_failure_parameters_start_at_their_initial_values_1() {
    // Once assigned, the initial value is gone.
    let it = run("\\tolerance=1 \\showthe\\tolerance");
    assert_eq!(it.transcript(), "> 1.\n");
}

// ----------------------------------------------------------------
// The trip.tex block
// ----------------------------------------------------------------

/// Lines 42-49 of trip.tex, verbatim.  The real run stops at \font on line
/// 22, so this block is exercised here instead of through the harness.
#[test]
fn trip_parameter_block_lands() {
    let it = run("\\lineskip 0pt plus 40pt\
         \\baselineskip=10pt plus 41pt\
         \\parskip -0pt plus 42pt minus 8pt\
         \\splittopskip 1pt plus 43pt\
         \\splitmaxdepth -2pt \\boxmaxdepth 1000pt\
         \\belowdisplayskip 3pt plus 44pt minus\\baselineskip \\abovedisplayskip3pt\
         \\abovedisplayshortskip 1pt plus 45pt minus\\dimen100\
         \\belowdisplayshortskip -\\count33sp plus 46pt\
         \\showthe\\lineskip \\showthe\\baselineskip \\showthe\\parskip\
         \\showthe\\splittopskip \\showthe\\splitmaxdepth \\showthe\\boxmaxdepth\
         \\showthe\\belowdisplayskip \\showthe\\abovedisplayskip\
         \\showthe\\abovedisplayshortskip \\showthe\\belowdisplayshortskip");
    assert_eq!(
        it.transcript(),
        "> 0.0pt plus 40.0pt.\n\
         > 10.0pt plus 41.0pt.\n\
         > 0.0pt plus 42.0pt minus 8.0pt.\n\
         > 1.0pt plus 43.0pt.\n\
         > -2.0pt.\n\
         > 1000.0pt.\n\
         > 3.0pt plus 44.0pt minus 10.0pt.\n\
         > 3.0pt.\n\
         > 1.0pt plus 45.0pt.\n\
         > 0.0pt plus 46.0pt.\n"
    );
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// Not a register
// ----------------------------------------------------------------

#[test]
fn rule_success_a_parameter_is_not_a_register_name() {
    // scan_register scans an integer, and \parskip is one: its value, 0,
    // becomes the register number.
    let it = run("\\skipdef\\x=\\parskip \\show\\x");
    assert_eq!(it.transcript(), "> \\x=\\skip0.\n");

    let it = run("\\countdef\\z=\\parindent \\show\\z");
    assert_eq!(it.transcript(), "> \\z=\\count0.\n");
}

#[test]
fn rule_failure_a_parameter_is_not_a_register_name_1() {
    // A non-zero width is not a register code, so it is reported and becomes
    // zero, exactly as scan_eight_bit_int does.
    let it = run("\\parskip=3pt \\skipdef\\x=\\parskip \\show\\x");
    assert_eq!(it.transcript(), "> \\x=\\skip0.\n");
    assert!(has(&it, &DiagnosticKind::BadRegisterCode(196_608)));
}

#[test]
fn rule_success_a_dimension_may_be_given_in_em_or_ex() {
    // `em` is the quad of the current font and `ex` its x-height
    // (tex.web:8977).  cmr10's are 10.00002pt and 4.30554pt, so 2em is
    // 20.00003pt; checked against pdfTeX.
    let Some(it) = run_with_cmr10("\\font\\x=cmr10 \\x \\dimen0=2em \\showthe\\dimen0") else {
        return;
    };
    assert_eq!(it.transcript(), "> 20.00003pt.\n");
}

#[test]
fn rule_failure_a_dimension_may_be_given_in_em_or_ex_1() {
    // A mu scan skips `em` and `ex`: a mu is not a font dimension, so the
    // unit is illegal there (tex.web:8977).
    let Some(it) = run_with_cmr10("\\font\\x=cmr10 \\x \\muskip0=2em \\showthe\\muskip0") else {
        return;
    };
    // The complaint names the measure the scan wanted (TeX prints
    // "(mu inserted)" for `2em` here).
    assert!(
        has(&it, &DiagnosticKind::IllegalMuUnit),
        "{}",
        it.transcript()
    );
}

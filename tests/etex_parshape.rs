//! e-TeX's parshape readers and the conditional level.
//!
//! The expected transcript is `pdftex`'s own output for the same document,
//! including the odd/even clamping rule of `\parshapedimen` past the last
//! line (etex.ch:3455).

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

#[test]
fn mutoglue_reads_mu_glue_as_glue() {
    let it = run("\\muskip0=3mu \\skip0=\\mutoglue\\muskip0 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 3.0pt.\n");
    assert!(!has(&it, &DiagnosticKind::IncompatibleGlueUnits));
}

#[test]
fn gluetomu_reads_glue_as_mu_glue() {
    let it = run("\\skip0=4pt \\muskip0=\\gluetomu\\skip0 \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 4.0mu.\n");
}

#[test]
fn a_mixed_glue_unit_reports_and_keeps_the_numbers() {
    let it = run("\\skip0=4pt \\dimen0=\\gluetomu\\skip0 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 4.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IncompatibleGlueUnits));
}

#[test]
fn parshape_readers_match_the_reference() {
    let it = run(concat!(
        "\\parshape=2 10pt 100pt 20pt 80pt ",
        "\\showthe\\parshapelength1 ",
        "\\showthe\\parshapeindent2 ",
        "\\showthe\\parshapedimen1 ",
        "\\showthe\\parshapedimen2 ",
        "\\showthe\\parshapedimen3 ",
        "\\showthe\\parshapedimen5 ",
        "\\showthe\\parshapedimen6 ",
        "\\showthe\\parshapedimen7 ",
        "\\showthe\\parshapedimen0 ",
        "\\count0=\\parshapedimen2 \\showthe\\count0",
    ));
    assert_eq!(
        it.transcript(),
        concat!(
            "> 100.0pt.\n",
            "> 20.0pt.\n",
            "> 10.0pt.\n",
            "> 100.0pt.\n",
            "> 20.0pt.\n",
            "> 20.0pt.\n",
            "> 80.0pt.\n",
            "> 20.0pt.\n",
            "> 0.0pt.\n",
            "> 6553600.\n",
        )
    );
}

#[test]
fn parshape_readers_are_zero_without_a_shape() {
    let it = run("\\parshape=0 \\showthe\\parshapedimen1 \\showthe\\parshapeindent1");
    assert_eq!(it.transcript(), "> 0.0pt.\n> 0.0pt.\n");
}

#[test]
fn currentiflevel_counts_open_conditionals() {
    let it = run(concat!(
        "\\showthe\\currentiflevel ",
        "\\iftrue \\showthe\\currentiflevel ",
        "\\ifnum1=1 \\showthe\\currentiflevel \\fi ",
        "\\showthe\\currentiflevel \\fi ",
        "\\showthe\\currentiflevel",
    ));
    assert_eq!(it.transcript(), "> 0.\n> 1.\n> 2.\n> 1.\n> 0.\n");
}

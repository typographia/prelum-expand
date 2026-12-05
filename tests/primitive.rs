//! `\primitive` (XeTeX/LuaTeX) and `\pdfprimitive` (pdfTeX).
//!
//! Each runs the primitive meaning of the next control sequence, whatever
//! the name is currently defined to be (pdftex web, line 6872; xetex web,
//! line 6803).  A name that has no primitive is consumed and nothing is done.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn primitive_expands_an_expandable_target() {
    let it = run_for(
        Personality::XeTeX,
        "\\def\\number{n}\\message{a\\primitive\\number 42 b}",
    );
    assert_eq!(it.transcript(), "a42b");
}

#[test]
fn pdfprimitive_expands_an_expandable_target() {
    let it = run_for(
        Personality::PdfTeX,
        "\\def\\number{n}\\message{a\\pdfprimitive\\number 42 b}",
    );
    assert_eq!(it.transcript(), "a42b");
}

#[test]
fn a_scanner_reads_the_primitive_meaning() {
    // `\count0=` scans an integer; the token after it is the primitive's.
    let it = run_for(
        Personality::PdfTeX,
        "\\def\\year{999}\\count0=\\pdfprimitive\\year \\showthe\\count0",
    );
    assert_eq!(it.transcript(), "> 1776.\n");
}

#[test]
fn a_name_without_a_primitive_is_consumed() {
    let it = run_for(Personality::XeTeX, "\\primitive\\nosuchname \\message{after}");
    assert_eq!(it.transcript(), "after");
}

#[test]
fn a_let_copy_install_the_meaning_too() {
    let it = run_for(
        Personality::XeTeX,
        "\\let\\p=\\primitive\\def\\number{n}\\message{\\p\\number 9}",
    );
    assert_eq!(it.transcript(), "9");
}

#[test]
fn a_mark_reads_spacefactor_in_vertical_mode() {
    // trip.tex l.293: the mark's text is expanded while it is scanned, and
    // \spacefactor is illegal in vertical mode (tex.web:8465).
    let it = run_for(Personality::PdfTeX, "\\mark{\\the\\spacefactor}");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, prelum_expand::DiagnosticKind::ImproperSpacefactor)));
}

#[test]
fn each_personality_binds_its_own_name() {
    let pdf = run_for(
        Personality::PdfTeX,
        "\\count0=0 \\ifdefined\\primitive\\count0=1\\fi \\showthe\\count0",
    );
    assert_eq!(pdf.transcript(), "> 0.\n");
    let xetex = run_for(
        Personality::XeTeX,
        "\\count0=0 \\ifdefined\\pdfprimitive\\count0=1\\fi \\showthe\\count0",
    );
    assert_eq!(xetex.transcript(), "> 0.\n");
}

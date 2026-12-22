//! `\leftmarginkern` and `\rightmarginkern` (pdfTeX).
//!
//! A box with no protrusion kern (the default `\pdfprotrudechars=0`) has a
//! 0pt margin; a void register or a vbox is pdfTeX's `marginkern` error and
//! inserts nothing (`left_margin_kern_code`; insertion is covered in
//! `tests/protrusion.rs`).

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn an_hbox_has_no_margin_kern_yet() {
    let it = run("\\setbox0=\\hbox{a}\\message{[\\leftmarginkern0][\\rightmarginkern0]}");
    assert_eq!(it.transcript(), "[0pt][0pt]");
    assert!(!it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::PdfMarginKern)));
}

#[test]
fn a_void_register_reports_and_inserts_nothing() {
    let it = run("\\message{[\\leftmarginkern1]}");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::PdfMarginKern)));
}

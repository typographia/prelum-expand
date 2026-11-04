//! \vadjust: vertical material written in a line.
//!
//! Test names follow the obligations in spec/vadjust.allium.  The expected
//! transcripts are pdftex's, from the same input.

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// A \showbox with the nesting depth opened.
fn shown(src: &str) -> String {
    let it = run(&format!("\\showboxdepth=3 \\showboxbreadth=9 {src}"));
    it.transcript().to_string()
}

#[test]
fn rule_success_a_vadjust_joins_the_list_after_its_line() {
    // pdftex: the vbox is 7pt tall, the line 2pt, and the 5pt skip is
    // spliced in after it.
    let line = shown(
        r"\hsize=100pt\setbox0=\vbox{\noindent\vrule height 2pt width 3pt\vadjust{\vskip 5pt}\par}\showbox0",
    );
    assert!(line.contains("\\vbox(7.0+0.0)x100.0"), "{line}");
    assert!(line.contains(".\\glue 5.0"), "{line}");
    // The skip is a plain glue node, not an insertion.
    assert!(!line.contains("insert"), "{line}");
}

#[test]
fn rule_success_a_vadjust_material_takes_no_interline_glue() {
    // pdftex: the vbox is 2pt tall -- the line alone -- and the adjust box
    // follows it with no baselineskip in between.
    let line = shown(
        r"\hsize=100pt\setbox0=\vbox{\noindent\vrule height 2pt width 3pt\vadjust{\hbox to 10pt{}}\par}\showbox0",
    );
    assert!(line.contains("\\vbox(2.0+0.0)x100.0"), "{line}");
    assert!(!line.contains("baselineskip"), "{line}");
    assert!(line.contains(".\\hbox(0.0+0.0)x10.0"), "{line}");
}

#[test]
fn rule_success_a_vadjust_needs_horizontal_mode() {
    let it = run(r"\vadjust{x}");
    assert!(
        it.diagnostics().iter().any(|d| matches!(
            d.kind,
            DiagnosticKind::CantUseInVerticalMode { name: "vadjust" }
        )),
        "{:?}",
        it.diagnostics()
    );
    // A restricted horizontal list is horizontal mode, so an \hbox keeps
    // the adjust node instead of reporting it (pdftex prints ".\vadjust").
    let line = shown(r"\setbox0=\hbox{a\vadjust{\vskip 3pt}b}\showbox0");
    assert!(line.contains(".\\vadjust"), "{line}");
    assert!(!line.contains("You can't use"), "{line}");
    // The command is reported once and its argument is left to the
    // enclosing list, so nothing is spliced where the line would have been.
    let it = run(r"\vadjust{x}");
    assert_eq!(it.diagnostics().len(), 1, "{:?}", it.diagnostics());
}

#[test]
fn rule_success_a_vadjust_is_not_an_insertion() {
    // pdftex: the 2pt line and the 5pt skip are on the page, and the goal
    // is still \vsize because no insertion claimed room.
    let line = run(r"\topskip=0pt\vsize=200pt\hsize=100pt
          \noindent\vrule height 2pt width 3pt\vadjust{\vskip 5pt}\par
          \showthe\pagegoal\showthe\pagetotal\showthe\insertpenalties")
    .transcript()
    .to_string();
    assert!(line.contains("> 200.0pt."), "{line}");
    assert!(line.contains("> 7.0pt."), "{line}");
    assert!(line.contains("> 0."), "{line}");
}

//! \vsplit and the vertical breaker.
//!
//! Test names follow the obligations in spec/vsplit.allium.  The expected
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

/// Three 6pt boxes with 3pt skips between them, and the glue the vertical
/// list builder adds for the baselines.
const THREE: &str = r"\setbox0=\vbox{\hbox{\vrule height 6pt width 1pt}\vskip 3pt
    \hbox{\vrule height 6pt width 1pt}\vskip 3pt\hbox{\vrule height 6pt width 1pt}}";

#[test]
fn rule_success_a_vsplit_takes_the_top_of_the_box() {
    // 12pt of room: the first box and nothing else, packed at 12pt exactly.
    let line = shown(&format!(
        "\\splittopskip=4pt \\splitmaxdepth=5pt {THREE} \\setbox1=\\vsplit0 to 12pt \\showbox1"
    ));
    assert!(line.contains("\\vbox(12.0+0.0)x1.0"), "{line}");
    assert!(line.contains("\\hbox(6.0+0.0)x1.0"), "{line}");
}

#[test]
fn rule_success_the_remainder_replaces_the_register() {
    // The rest is the two boxes and their skips, with \splittopskip before
    // the first.  The box is 6pt tall and \splittopskip is 4pt, so the glue
    // is 0 rather than negative (tex.web:18891).
    let line = shown(&format!(
        "\\splittopskip=4pt \\splitmaxdepth=5pt {THREE} \\setbox1=\\vsplit0 to 12pt \\showbox0"
    ));
    assert!(line.contains("\\vbox(21.0+0.0)x1.0"), "{line}");
    assert!(line.contains("\\glue(\\splittopskip) 0.0"), "{line}");
    // The glue the vertical list builder put between the boxes is kept.
    assert!(line.contains("\\glue(\\baselineskip) 6.0"), "{line}");
}

#[test]
fn rule_success_an_empty_remainder_leaves_the_box_void() {
    let line = shown(
        r"\setbox0=\vbox{\hbox{\vrule height 2pt width 1pt}}
          \setbox1=\vsplit0 to 100pt \showbox1\showbox0",
    );
    assert!(line.contains("\\vbox(100.0+0.0)x1.0"), "{line}");
    assert!(line.contains("\\box0=void"), "{line}");
}

#[test]
fn rule_success_a_vsplit_needs_a_vbox() {
    let it = run(r"\setbox0=\hbox{\vrule height 2pt width 1pt}
          \setbox1=\vsplit0 to 10pt \showbox1");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::VsplitNeedsVbox),
        "{:?}",
        it.diagnostics()
    );
    assert!(
        it.transcript().contains("\\box1=void"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_success_a_vsplit_needs_its_to() {
    // Without \to the dimension is still read, and the split still happens.
    let it = run(r"\setbox0=\vbox{\hbox{\vrule height 3pt width 1pt}}
          \setbox1=\vsplit0 10pt \showbox1");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::MissingTo),
        "{:?}",
        it.diagnostics()
    );
    assert!(
        it.transcript().contains("\\vbox(10.0+0.0)x1.0"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_success_the_split_depth_is_split_max_depth() {
    // A 10pt deep rule under \splitmaxdepth=5pt: the result is 5pt deep and
    // its height is the 100pt asked for.
    let line = shown(
        r"\setbox0=\vbox{\hbox{\vrule height 2pt depth 10pt}}
          \splitmaxdepth=5pt \setbox1=\vsplit0 to 100pt \showbox1",
    );
    assert!(line.contains("\\vbox(100.0+5.0)x0.4"), "{line}");
}

#[test]
fn rule_success_a_whatsit_before_a_glue_still_allows_a_break() {
    // `precedes_break` is `type(p)<math_node`, so a whatsit is a node a glue
    // may follow (tex.web:3109).  The break before the 10pt of \splittopskip
    // is legal, and a box of height zero takes only the whatsit: the glue and
    // the empty \vbox stay in the register.  Checked against pdfTeX.
    let line = shown(
        r"\setbox0=\vbox to 1000pt{\write16{}\vskip\topskip\vbox{}}
          \setbox1=\vsplit0 to 0pt \showbox1\showbox0",
    );
    assert!(line.contains("\\vbox(0.0+0.0)x0.0\n.\\write*{}"), "{line}");
    assert!(
        line.contains("\\vbox(10.0+0.0)x0.0\n.\\glue(\\splittopskip) 10.0"),
        "{line}"
    );
}

#[test]
fn rule_failure_a_whatsit_before_a_glue_still_allows_a_break_1() {
    // Without the glue there is no breakpoint before the box, so the
    // artificial break at the end of the list wins and the split takes both
    // nodes; the register is left void.  Checked against pdfTeX.
    let line = shown(
        r"\setbox0=\vbox to 1000pt{\write16{}\vbox{}}
          \setbox1=\vsplit0 to 0pt \showbox1\showbox0",
    );
    assert!(
        line.contains("\\vbox(0.0+0.0)x0.0\n.\\write*{}\n.\\vbox(0.0+0.0)x0.0"),
        "{line}"
    );
    assert!(line.contains("\\box0=void"), "{line}");
}

// AVsplitKeepsTheBoxsLevel
// ----------------------------------------------------------------

#[test]
fn rule_success_a_vsplit_keeps_the_boxs_level() {
    // \setbox255 saves the old box; \vsplit rewrites the register without a
    // save of its own and without superseding that one, so the group puts the
    // page back and TeX can report an output routine that did not empty it.
    let it = run(r"\setbox255=\vbox{\hbox{A}}
          {\setbox255=\copy255 \vsplit255 to 1pt}
          \ifvoid255 \message{VOID}\else\message{SET}\fi");
    assert_eq!(it.transcript(), "SET");
}

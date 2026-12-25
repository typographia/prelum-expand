//! \leaders, \cleaders and \xleaders.
//!
//! Test names follow the obligations in spec/leaders.allium.  The expected
//! transcripts are pdftex's, from the same input.  Where the copies are
//! placed is the DVI writer's business, so those obligations are tested in
//! crates/prelum-dvi/tests.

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
fn rule_success_a_leader_is_a_glue_node() {
    // The node prints as its kind and the glue's specification, and the box
    // is as wide as the glue, not as the pattern.
    let line = shown(r"\setbox0=\hbox{\leaders\hbox to 4pt{}\hskip 12pt}\showbox0");
    assert!(line.contains("\\hbox(0.0+0.0)x12.0"), "{line}");
    assert!(line.contains("\\leaders 12.0"), "{line}");
    assert!(line.contains("\\hbox(0.0+0.0)x4.0"), "{line}");
}

#[test]
fn rule_success_the_pattern_sizes_the_box() {
    // \hbox{\leaders\hrule\hskip10pt}: the rule is 0.4pt high, so the box
    // is too, though the glue it fills is 10pt wide.  In a \vbox the
    // pattern's width is what the box is wide.
    let line = shown(r"\setbox0=\hbox{\leaders\hrule\hskip10pt}\showbox0");
    assert!(line.contains("\\hbox(0.4+0.0)x10.0"), "{line}");
    let line = shown(r"\setbox0=\vbox{\leaders\hbox to 4pt{}\vskip 10pt}\showbox0");
    assert!(line.contains("\\vbox(10.0+0.0)x4.0"), "{line}");
}

#[test]
fn rule_success_a_pattern_rule_needs_no_mode_check() {
    // Inside an \hbox the mode is restricted horizontal, where \hrule is
    // illegal; after \leaders it is scanned where it stands, as pdftex does.
    let it = run(r"\showboxdepth=3 \showboxbreadth=9
          \setbox0=\hbox{\leaders\hrule width 5pt height 2pt depth 1pt\hskip 10pt}\showbox0");
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::CantUseInHorizontalMode { name: "hrule" }),
        "{:?}",
        it.diagnostics()
    );
    assert!(it.transcript().contains("\\hbox(2.0+1.0)x10.0"));
}

#[test]
fn rule_success_a_cleaders_is_marked_as_one() {
    let line = shown(r"\setbox0=\hbox{\cleaders\hbox to 4pt{}\hskip 12pt}\showbox0");
    assert!(line.contains("\\cleaders 12.0"), "{line}");
    let line = shown(r"\setbox0=\hbox{\xleaders\hbox to 4pt{}\hskip 12pt}\showbox0");
    assert!(line.contains("\\xleaders 12.0"), "{line}");
}

#[test]
fn rule_success_a_leader_needs_glue_after_it() {
    // "Leaders not followed by proper glue": the pattern is dropped and the
    // kern after it is all that joins the list.
    let it = run(r"\setbox0=\hbox{\leaders\hbox to 4pt{}\kern 3pt}");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::LeadersNeedGlue),
        "{:?}",
        it.diagnostics()
    );
    let line = shown(r"\setbox0=\hbox{\leaders\hbox to 4pt{}\kern 3pt}\showbox0");
    assert!(line.contains("\\hbox(0.0+0.0)x3.0"), "{line}");
    assert!(!line.contains("leaders"), "{line}");
}

#[test]
fn rule_success_a_leader_in_the_wrong_mode_is_reported() {
    // A \vskip cannot be the glue of a leader inside an \hbox: the pattern
    // is dropped as "Leaders not followed by proper glue" (tex.web:20922),
    // and the misplaced \vskip takes its usual restricted-horizontal
    // recovery (`head_for_vmode` calls `off_save`, tex.web:21165).
    let it = run(r"\setbox0=\hbox{\leaders\hbox{}\vskip 3pt}");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::LeadersNeedGlue),
        "{:?}",
        it.diagnostics()
    );
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::MissingRightBrace)),
        "{:?}",
        it.diagnostics()
    );
    let line = shown(r"\setbox0=\hbox{\leaders\hbox{}\vskip 3pt}\showbox0");
    assert!(!line.contains("leaders"), "{line}");
}

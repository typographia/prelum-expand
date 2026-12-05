//! Box shifts: \moveleft, \moveright, \raise and \lower.
//!
//! Test names follow the obligations in spec/shift.allium.  The shift is read
//! back from \showbox, which prints `, shifted N` after the dimensions, and
//! the signs are pdftex's: `\raise 10pt` stores `-10.0` because a shift is
//! measured downwards (tex.web:21035).

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The transcript of a \showbox, with the nesting depth opened so that the
/// inner box is printed.
fn shown(src: &str) -> String {
    let it = run(&format!("\\showboxdepth=1 \\showboxbreadth=9 {src}"));
    assert!(
        it.diagnostics().is_empty(),
        "the run reports nothing: {:?}",
        it.diagnostics()
    );
    it.transcript().to_string()
}

#[test]
fn rule_success_a_move_left_moves_the_next_box_left() {
    // The dimensions are the box's own; only the shift is negative.
    let line = shown(r"\setbox0=\vbox{\moveleft10pt\hbox{}}\showbox0");
    assert!(line.contains("shifted -10.0"), "{line}");
    assert!(line.contains("\\hbox(0.0+0.0)x0.0"), "{line}");
}

#[test]
fn rule_success_a_move_right_moves_the_next_box_right() {
    let line = shown(r"\setbox0=\vbox{\moveright10pt\hbox{}}\showbox0");
    assert!(line.contains("shifted 10.0"), "{line}");
}

#[test]
fn rule_success_a_raise_raises_the_next_box() {
    // A raised box makes its parent taller and stores a negative shift.
    let line = shown(r"\setbox0=\hbox{\raise10pt\hbox{}}\showbox0");
    assert!(line.contains("shifted -10.0"), "{line}");
    assert!(line.contains("\\hbox(10.0+0.0)x0.0"), "{line}");
}

#[test]
fn rule_success_a_lower_lowers_the_next_box() {
    let line = shown(r"\setbox0=\hbox{\lower10pt\hbox{}}\showbox0");
    assert!(line.contains("shifted 10.0"), "{line}");
    assert!(line.contains("\\hbox(0.0+10.0)x0.0"), "{line}");
}

#[test]
fn rule_success_a_shift_is_forgotten_after_one_box() {
    // Two boxes, one \moveleft: only the first is shifted.
    let line = shown(r"\setbox0=\vbox{\moveleft10pt\hbox{}\hbox{}}\showbox0");
    assert_eq!(
        line.matches("shifted").count(),
        1,
        "one box takes the shift: {line}"
    );
}

#[test]
fn rule_success_a_shift_belongs_to_the_box_it_scans() {
    // \moveright reads the box that follows, so the shift belongs to that
    // \vbox and not to the \hbox inside it.  A vertical box is as wide as the
    // shifted box, so the outer box is 20pt plus the inner width.
    let line = shown(r"\setbox0=\vbox{\moveright20pt\vbox{\hbox{\vrule width 5pt}}}\showbox0");
    assert!(line.contains("\\vbox(0.0+0.0)x5.0, shifted 20.0"), "{line}");
    assert!(line.contains("\\vbox(0.0+0.0)x25.0"), "{line}");
    assert_eq!(
        line.matches("shifted").count(),
        1,
        "only the scanned box moves: {line}"
    );
}

#[test]
fn rule_success_a_shift_needs_its_mode() {
    // \moveleft in horizontal mode, and \raise in vertical mode, are both
    // reported and neither shifts anything.
    let it = run(r"\showboxdepth=1 \setbox0=\hbox{\moveleft10pt\hbox{}}\showbox0");
    assert!(
        it.diagnostics()
            .iter()
            // Inside an `\hbox`, which is a restricted horizontal list.
            .any(|d| d.kind
                == DiagnosticKind::CantUseInRestrictedHorizontalMode { name: "moveleft" }),
        "{:?}",
        it.diagnostics()
    );
    assert!(!it.transcript().contains("shifted"), "{}", it.transcript());

    let it = run(r"\showboxdepth=1 \setbox0=\vbox{\raise10pt\hbox{}}\showbox0");
    assert!(
        it.diagnostics()
            .iter()
            // Inside a `\vbox`, which is an internal vertical list.
            .any(|d| d.kind
                == DiagnosticKind::CantUseInInternalVerticalMode { name: "raise" }),
        "{:?}",
        it.diagnostics()
    );
    assert!(!it.transcript().contains("shifted"), "{}", it.transcript());
}

#[test]
fn rule_failure_a_shift_needs_its_mode_1() {
    // The right mode is not reported: \moveleft in a vbox and \raise in an
    // hbox both go through.
    let it = run(r"\setbox0=\vbox{\moveleft10pt\hbox{}}\showbox0");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let it = run(r"\setbox0=\hbox{\raise10pt\hbox{}}\showbox0");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

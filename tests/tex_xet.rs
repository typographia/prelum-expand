//! e-TeX's TeX-XeT switch and direction directives, and XeTeX's
//! `\creationdate`.
//!
//! `\TeXXeTstate` gates `\beginL`/`\endL`/`\beginR`/`\endR`: with it off the
//! directive is `Improper` (etex.ch:3873), with it on the directive appends a
//! marker the writers read: the scene and DVI writers lay a marked run from its
//! right edge and report unmatched directives (`etex.ch:3979-3984`).  The
//! internal `\beginM`/`\endM` formula markers are still open in `TODO.md`.
//! `\creationdate` is the same fixed date pdfTeX reports; the engine must not
//! read the host clock.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn creationdate_is_the_fixed_date() {
    let it = run_for(Personality::XeTeX, "\\message{\\creationdate}");
    assert_eq!(it.transcript(), "D:17760704120000+00'00'");
}

#[test]
fn tex_xet_state_is_an_int() {
    let it = run_for(
        Personality::PdfTeX,
        "\\TeXXeTstate=1 \\showthe\\TeXXeTstate",
    );
    assert_eq!(it.transcript(), "> 1.\n");
}

#[test]
fn predisplaydirection_is_left_to_right() {
    let it = run_for(Personality::PdfTeX, "\\showthe\\predisplaydirection");
    assert_eq!(it.transcript(), "> 0.\n");
}

fn reports(it: &Interpreter, text: &str) -> bool {
    it.diagnostics()
        .iter()
        .any(|d| d.kind.to_string().contains(text))
}

// ---------------------------------------------------------------- direction

#[test]
fn rule_success_a_direction_directive_needs_the_switch() {
    // e-TeX: with `\TeXXeTstate` not positive the directive is "Improper"
    // (etex.ch:3873-3882) and nothing is appended.
    let it = run_for(Personality::PdfTeX, "\\beginL");
    assert!(reports(&it, "Improper \\beginL"), "{}", it.transcript());
    let it = run_for(Personality::PdfTeX, "\\endR");
    assert!(reports(&it, "Improper \\endR"));
}

#[test]
fn rule_success_a_direction_directive_is_a_marker() {
    // With the switch on, the directive appends a marker and the list keeps
    // the source order: `\showbox` shows it where the document put it.
    let it = run_for(
        Personality::PdfTeX,
        "\\TeXXeTstate=1 \\showboxdepth=100 \\showboxbreadth=100 \\setbox0=\\hbox{\\vrule width 1pt height 1pt\
         \\beginR\\vrule width 2pt height 1pt\\endR}\\showbox0",
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let transcript = it.transcript();
    assert!(transcript.contains("\\beginR"), "{transcript}");
    assert!(transcript.contains("\\endR"), "{transcript}");
    assert!(
        transcript.find("\\beginR") < transcript.find("\\endR"),
        "the markers keep the source order: {transcript}"
    );
}
#[test]
fn rule_failure_a_direction_directive_needs_the_switch_1() {
    // The rule's failure branch: with the switch on there is no "Improper".
    let it = run_for(
        Personality::PdfTeX,
        "\\TeXXeTstate=1 \\setbox0=\\hbox{\\beginL\\endL}",
    );
    assert!(!reports(&it, "Improper"), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_a_direction_directive_is_a_marker_1() {
    // The rule's failure branch: with the switch off nothing is appended, so
    // the box holds no direction marker at all.
    let it = run_for(
        Personality::PdfTeX,
        "\\showboxdepth=100 \\showboxbreadth=100 \\setbox0=\\hbox{\\beginL\\endL}\\showbox0",
    );
    assert!(reports(&it, "Improper"));
    assert!(!it.transcript().contains("\\beginL"), "{}", it.transcript());
}
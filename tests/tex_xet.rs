//! e-TeX's TeX-XeT switch and display direction, and XeTeX's `\creationdate`.
//!
//! `\TeXXeTstate` stores the switch; the direction directives it would
//! enable are not implemented, so `\predisplaydirection` is left-to-right
//! (0).  `\creationdate` is the same fixed date pdfTeX reports; the engine
//! must not read the host clock.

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

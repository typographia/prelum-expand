//! The xetex personality: which names exist, and how input bytes become
//! characters.
//!
//! The design is docs/12-opentype-and-xetex.md sections 2 and 3; the decisions
//! are F1, F4 and F7 in docs/08-open-decisions.md.  Nothing here needs a font:
//! phase 0 stops at the token, and a glyph is phase 1's exit check.

use prelum_expand::{Interpreter, Stop};
use prelum_input::{BytesSource, Catcode, CatcodeTable, Personality, Token};

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    let _ = it.run();
    it
}

/// The characters the loop read, without the endline space.
fn text(it: &Interpreter) -> String {
    let s: String = it
        .tokens()
        .iter()
        .map(|t| match t {
            Token::Char(c, _) => *c,
            _ => '?',
        })
        .collect();
    s.trim_end_matches(' ').to_string()
}

#[test]
fn the_pdftex_identity_is_defined_and_the_xetex_one_is_not() {
    // \ifdefined is the test a package makes; docs/08 F4 says the xetex run
    // does not have \pdfoutput at all.
    let src = r"\message{[\ifdefined\pdfoutput T\else F\fi\ifdefined\pdftexversion T\else F\fi\ifdefined\XeTeXversion T\else F\fi\ifdefined\XeTeXrevision T\else F\fi]}";
    let pdf = run_for(Personality::PdfTeX, src);
    assert_eq!(pdf.transcript(), "[TTFF]");
    let xe = run_for(Personality::XeTeX, src);
    assert_eq!(xe.transcript(), "[FFTT]");
}

#[test]
fn the_xetex_versions_report_their_reference_values() {
    // XeTeX_version is 0 and XeTeX_revision is .999998 (xetex.web:321-322).
    // The revision is a convert, so it expands to characters and needs no
    // \the.
    let it = run_for(
        Personality::XeTeX,
        r"\message{[\the\XeTeXversion][\XeTeXrevision]}",
    );
    assert_eq!(it.transcript(), "[0][.999998]");
}

#[test]
fn one_utf8_character_is_one_token_under_xetex_and_two_under_pdftex() {
    // U+00E9 is the bytes C3 A9.  pdftex reads bytes, so the two are
    // characters of their own; xetex decodes the sequence into one scalar.
    let pdf = run_for(Personality::PdfTeX, "caf\u{e9}");
    assert_eq!(text(&pdf), "caf\u{c3}\u{a9}");
    let xe = run_for(Personality::XeTeX, "caf\u{e9}");
    assert_eq!(text(&xe), "caf\u{e9}");
}

#[test]
fn the_character_constant_reads_the_scalar_under_xetex() {
    // `\u{e9} is one character: 233 under xetex, and 195 (the first of
    // its two bytes) under pdftex.
    let src = "\\count1=`\u{e9} \\message{[\\the\\count1]}";
    assert_eq!(run_for(Personality::XeTeX, src).transcript(), "[233]");
    assert_eq!(run_for(Personality::PdfTeX, src).transcript(), "[195]");
}

#[test]
fn a_catcode_above_255_exists_under_xetex() {
    // U+1F600 is 128512: the sparse part of the table (docs/08 F7).  The
    // emoji is made active, defined, and run once.
    let src = "\\count2=0 \\catcode`\u{1F600}=13 \\def \u{1F600}{\\advance\\count2 by5}\u{1F600}\\message{[\\the\\count2][\\the\\catcode`\u{1F600}]}";
    let it = run_for(Personality::XeTeX, src);
    assert_eq!(it.transcript(), "[5][13]");
    assert_eq!(
        it.expander().lexer().catcodes().get(0x1F600),
        Catcode::Active
    );
}

#[test]
fn a_wide_catcode_is_restored_by_leaving_the_group() {
    let src = "\\catcode`\u{1F600}=13 \\begingroup\\catcode`\u{1F600}=12\\endgroup\\message{[\\the\\catcode`\u{1F600}]}";
    let it = run_for(Personality::XeTeX, src);
    assert_eq!(it.transcript(), "[13]");
}

#[test]
fn the_run_stops_normally_under_either_personality() {
    assert_eq!(
        run_for(Personality::PdfTeX, r"\end").stop(),
        Some(Stop::EndOfInput)
    );
    assert_eq!(
        run_for(Personality::XeTeX, r"\end").stop(),
        Some(Stop::EndOfInput)
    );
}

#[test]
fn the_luatex_personality_drops_pdf_names_and_adds_luatex_ones() {
    // LuaTeX has its own name surface: the old pdfTeX names do not exist,
    // its native names do, the lexer is UTF-8, and \outputmode is an
    // assignable integer.
    let src = r"\outputmode=1 \message{[\ifdefined\pdfoutput T\else F\fi][\ifdefined\pdftexversion T\else F\fi][\ifdefined\luatexversion T\else F\fi][\the\outputmode]}";
    let it = run_for(Personality::LuaTeX, src);
    assert_eq!(it.transcript(), "[F][F][T][1]");
    let utf8 = run_for(Personality::LuaTeX, "caf\u{e9}");
    assert_eq!(text(&utf8), "caf\u{e9}");
    let page = run_for(Personality::LuaTeX, r"\message{[\the\pagewidth][\the\pageheight]}");
    assert_eq!(page.transcript(), "[597.50787pt][845.04684pt]");
    let mode = run_for(Personality::LuaTeX, r"\message{[\the\outputmode]}");
    assert_eq!(mode.transcript(), "[1]");
}

//! XeTeX's own primitive surface: the names a package tests with
//! \\ifdefined, the settings it stores, and what the rest answer.
//!
//! The design is docs/12-opentype-and-xetex.md section 3 and phase 3; the
//! policy is docs/08 F6: implement what a package reads, let the rest exist
//! and stop the run with Unsupported when called.

use prelum_expand::{Interpreter, Meaning, Stop};
use prelum_input::{BytesSource, CatcodeTable, Personality};

/// The 65 XeTeX names xetex.web binds.
const NAMES: &[&str] = &[
    "XeTeXlinebreakskip",
    "XeTeXlinebreakpenalty",
    "XeTeXprotrudechars",
    "XeTeXdelimiter",
    "XeTeXmathaccent",
    "XeTeXmathcharnum",
    "XeTeXmathchar",
    "XeTeXradical",
    "XeTeXmathcharnumdef",
    "XeTeXmathchardef",
    "XeTeXmathcodenum",
    "XeTeXmathcode",
    "XeTeXcharclass",
    "XeTeXdelcodenum",
    "XeTeXdelcode",
    "XeTeXpicfile",
    "XeTeXpdffile",
    "XeTeXglyph",
    "XeTeXlinebreaklocale",
    "XeTeXinterchartoks",
    "XeTeXversion",
    "XeTeXrevision",
    "XeTeXcountglyphs",
    "XeTeXcountvariations",
    "XeTeXvariation",
    "XeTeXfindvariationbyname",
    "XeTeXvariationmin",
    "XeTeXvariationmax",
    "XeTeXvariationdefault",
    "XeTeXcountfeatures",
    "XeTeXfeaturecode",
    "XeTeXfindfeaturebyname",
    "XeTeXisexclusivefeature",
    "XeTeXcountselectors",
    "XeTeXselectorcode",
    "XeTeXfindselectorbyname",
    "XeTeXisdefaultselector",
    "XeTeXvariationname",
    "XeTeXfeaturename",
    "XeTeXselectorname",
    "XeTeXOTcountscripts",
    "XeTeXOTcountlanguages",
    "XeTeXOTcountfeatures",
    "XeTeXOTscripttag",
    "XeTeXOTlanguagetag",
    "XeTeXOTfeaturetag",
    "XeTeXcharglyph",
    "XeTeXglyphindex",
    "XeTeXglyphbounds",
    "XeTeXglyphname",
    "XeTeXfonttype",
    "XeTeXfirstfontchar",
    "XeTeXlastfontchar",
    "XeTeXpdfpagecount",
    "XeTeXupwardsmode",
    "XeTeXuseglyphmetrics",
    "XeTeXinterchartokenstate",
    "XeTeXdashbreakstate",
    "XeTeXinputnormalization",
    "XeTeXtracingfonts",
    "XeTeXinterwordspaceshaping",
    "XeTeXgenerateactualtext",
    "XeTeXhyphenatablelength",
    "XeTeXinputencoding",
    "XeTeXdefaultencoding",
];

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    let _ = it.run();
    it
}

fn defined(it: &Interpreter, name: &str) -> bool {
    let interner = it.expander().lexer().interner();
    let Some(cs) = interner
        .names()
        .find(|(_, n, _)| *n == name.as_bytes())
        .map(|(cs, _, _)| cs)
    else {
        return false;
    };
    !matches!(it.expander().eqtb().get(cs), Meaning::Undefined)
}

#[test]
fn all_65_names_exist_only_under_xetex() {
    assert_eq!(NAMES.len(), 65);
    let xe = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    let pdf = Interpreter::plain_with_personality(Personality::PdfTeX, CatcodeTable::plain());
    for name in NAMES {
        assert!(defined(&xe, name), "{name} must exist under xetex");
        assert!(!defined(&pdf, name), "{name} must not exist under pdftex");
    }
}

#[test]
fn the_state_variables_are_stored_and_read_back() {
    let it = run_for(
        Personality::XeTeX,
        r"\XeTeXuseglyphmetrics=1 \XeTeXdashbreakstate=2 \XeTeXupwardsmode=3
          \XeTeXgenerateactualtext=4 \XeTeXinterwordspaceshaping=1
          \message{[\the\XeTeXuseglyphmetrics][\the\XeTeXdashbreakstate][\the\XeTeXupwardsmode][\the\XeTeXgenerateactualtext][\the\XeTeXinterwordspaceshaping]}",
    );
    assert_eq!(it.transcript(), "[1][2][3][4][1]");
}

#[test]
fn the_settings_keep_their_initial_values() {
    // XeTeX_hyphenatable_length is 63 (xetex.web:34278); the rest start at 0.
    let it = run_for(
        Personality::XeTeX,
        r"\message{[\the\XeTeXhyphenatablelength][\the\XeTeXuseglyphmetrics][\the\XeTeXlinebreakpenalty][\the\XeTeXprotrudechars]}",
    );
    assert_eq!(it.transcript(), "[63][0][0][0]");
}

#[test]
fn a_group_restores_the_state_variables() {
    let it = run_for(
        Personality::XeTeX,
        r"\XeTeXuseglyphmetrics=1
          \begingroup \XeTeXuseglyphmetrics=7 \XeTeXhyphenatablelength=10 \endgroup
          \message{[\the\XeTeXuseglyphmetrics][\the\XeTeXhyphenatablelength]}",
    );
    assert_eq!(it.transcript(), "[1][63]");
}

#[test]
fn the_glue_setting_is_a_real_parameter() {
    let it = run_for(
        Personality::XeTeX,
        r"\XeTeXlinebreakskip=3pt plus 1pt minus 1pt
          \begingroup \XeTeXlinebreakskip=1pt \endgroup
          \message{[\the\XeTeXlinebreakskip][\the\sfcode`A]}",
    );
    assert_eq!(it.transcript(), "[3.0pt plus 1.0pt minus 1.0pt][999]");
}

#[test]
fn interchartoks_is_keyed_by_the_two_classes() {
    let it = run_for(
        Personality::XeTeX,
        r"\XeTeXinterchartoks 1 2={ab}
          \begingroup \XeTeXinterchartoks 1 2={cd} \endgroup
          \message{[\the\XeTeXinterchartoks 1 2][\the\XeTeXinterchartoks 2 1]}",
    );
    assert_eq!(it.transcript(), "[ab][]");
}

#[test]
fn charclass_writes_the_space_factor_table() {
    // XeTeX stores the inter-character class in sf_code (xetex.web:27887).
    let it = run_for(
        Personality::XeTeX,
        r"\XeTeXcharclass`A=3 \message{[\the\sfcode`A][\the\XeTeXcharclass`A]}",
    );
    assert_eq!(it.transcript(), "[3][3]");
}

#[test]
fn the_font_inquiries_answer_without_a_native_font() {
    let it = run_for(
        Personality::XeTeX,
        r"\message{[\the\XeTeXfonttype\nullfont][\the\XeTeXcharglyph`A][\the\XeTeXcountglyphs\nullfont][\the\XeTeXglyphbounds1 0]}",
    );
    assert_eq!(it.transcript(), "[0][0][0][0.0pt]");
}

#[test]
fn an_unimplemented_extension_stops_the_run() {
    let it = run_for(Personality::XeTeX, r"\XeTeXlinebreaklocale");
    assert!(matches!(it.stop(), Some(Stop::Unsupported(_))));
}

struct PicFile(Vec<u8>);

impl prelum_expand::FileSource for PicFile {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        (name == "tiny.png").then(|| self.0.clone())
    }
}

#[test]
fn xetex_picfile_places_a_scaled_image_box() {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0, 0, 0, 13]);
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&[0, 0, 0, 2, 0, 0, 0, 3, 8, 2, 0, 0, 0]);
    png.extend_from_slice(&[0, 0, 0, 0]);
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.set_file_source(Box::new(PicFile(png)));
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\shipout\\hbox{\\XeTeXpicfile \"tiny.png\" width 40pt height 20pt}"
            .to_vec(),
    )));
    let stop = it.run();
    assert!(!matches!(stop, Stop::Unsupported(_)), "the primitive runs");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(it.pages().len(), 1);
    fn find_special(nodes: &[prelum_box::Node]) -> Option<Vec<u8>> {
        for node in nodes {
            match node {
                prelum_box::Node::Special(special) => return Some(special.text.clone()),
                prelum_box::Node::HList(block) => {
                    if let Some(found) = find_special(&block.list) {
                        return Some(found);
                    }
                }
                prelum_box::Node::VList(block) => {
                    if let Some(found) = find_special(&block.list) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    let special = find_special(std::slice::from_ref(&it.pages()[0]))
        .expect("an image special was placed");
    assert!(special.starts_with(b"\0prelum-image\0"));
    let body = special
        .strip_prefix(b"\0prelum-image\0")
        .expect("the prefix")
        .get(1..)
        .expect("the kind byte");
    let width = i32::from_le_bytes(body[0..4].try_into().expect("width"));
    let height = i32::from_le_bytes(body[4..8].try_into().expect("height"));
    assert_eq!(width, 40 * 65_536);
    assert_eq!(height, 20 * 65_536);
}

#[test]
fn xetex_missing_image_uses_the_xetex_diagnostic_and_help() {
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.set_file_source(Box::new(PicFile(Vec::new())));
    it.push_source(Box::new(BytesSource::new(
        "test",
        br#"\XeTeXpicfile "missing.png" width 1pt height 1pt"#.to_vec(),
    )));
    let _ = it.run();
    assert_eq!(it.diagnostics().len(), 1, "{:?}", it.diagnostics());
    assert_eq!(
        it.diagnostics()[0].kind.to_string(),
        "Unable to load picture or PDF file 'missing.png'."
    );
}

#[test]
fn detokenize_keeps_a_unicode_scalar_whole() {
    let it = run_for(
        Personality::XeTeX,
        "\\message{[\\detokenize{foo€€.eps}]}",
    );
    assert!(
        it.transcript().contains("[foo\u{20AC}\u{20AC}.eps]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn string_of_a_unicode_csname_keeps_scalars() {
    let it = run_for(
        Personality::XeTeX,
        "\\message{[\\expandafter\\string\\csname foo€bar\\endcsname]}",
    );
    assert!(
        it.transcript().contains("[\\foo\u{20AC}bar]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn xetex_missing_character_appends_the_hex_annotation() {
    let it = run_for(
        Personality::XeTeX,
        "\\tracinglostchars=1 \\setbox0=\\hbox{\u{20AC}}",
    );
    assert_eq!(
        it.diagnostics()[0].kind.to_string(),
        "Missing character: There is no \u{20AC} (\"20AC) in font nullfont!"
    );
}

struct PdfFile(Vec<u8>);

impl prelum_expand::FileSource for PdfFile {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        (name == "doc.pdf").then(|| self.0.clone())
    }
}

#[test]
fn xetex_pdffile_records_the_selected_page_and_places_the_image() {
    let pdf = b"%PDF-1.4\n2 0 obj\n<< /Type /Pages /Count 3 >>\nendobj\n\
                3 0 obj\n<< /Type /Page /MediaBox [0 0 100 50] >>\nendobj\n"
        .to_vec();
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.set_file_source(Box::new(PdfFile(pdf)));
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\shipout\\hbox{\\XeTeXpdffile \"doc.pdf\" page 2 width 30pt height 15pt}"
            .to_vec(),
    )));
    let stop = it.run();
    assert!(!matches!(stop, Stop::Unsupported(_)), "the primitive runs");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(it.pages().len(), 1);
    fn find_special(nodes: &[prelum_box::Node]) -> Option<Vec<u8>> {
        for node in nodes {
            match node {
                prelum_box::Node::Special(special) => return Some(special.text.clone()),
                prelum_box::Node::HList(block) => {
                    if let Some(found) = find_special(&block.list) {
                        return Some(found);
                    }
                }
                prelum_box::Node::VList(block) => {
                    if let Some(found) = find_special(&block.list) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    let special = find_special(std::slice::from_ref(&it.pages()[0]))
        .expect("an image special was placed");
    let body = special
        .strip_prefix(b"\0prelum-image\0")
        .expect("the prefix");
    assert_eq!(body[0], 2, "the payload is a PDF image");
    let width = i32::from_le_bytes(body[1..5].try_into().expect("width"));
    let height = i32::from_le_bytes(body[5..9].try_into().expect("height"));
    let page = i32::from_le_bytes(body[13..17].try_into().expect("page"));
    assert_eq!(width, 30 * 65_536);
    assert_eq!(height, 15 * 65_536);
    assert_eq!(page, 2);
}

struct BadBmp(Vec<u8>);

impl prelum_expand::FileSource for BadBmp {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        (name == "badbmp.bmp").then(|| self.0.clone())
    }
}

#[test]
fn xetex_badbmp_uses_the_xetex_diagnostic() {
    // A malformed BMP header is a picture XeTeX cannot decode; the reference
    // test only asks for "Unable to load picture or PDF file 'badbmp.bmp'"
    // (xetexdir/tests/badbmp.tex).
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.set_file_source(Box::new(BadBmp(b"BM not a bitmap".to_vec())));
    it.push_source(Box::new(BytesSource::new(
        "test",
        br#"\XeTeXpicfile "badbmp.bmp""#.to_vec(),
    )));
    let _ = it.run();
    assert_eq!(it.diagnostics().len(), 1, "{:?}", it.diagnostics());
    assert_eq!(
        it.diagnostics()[0].kind.to_string(),
        "Unable to load picture or PDF file 'badbmp.bmp'."
    );
}

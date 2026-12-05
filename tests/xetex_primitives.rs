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
    let it = run_for(Personality::XeTeX, r"\XeTeXpicfile");
    assert!(matches!(it.stop(), Some(Stop::Unsupported(_))));
}

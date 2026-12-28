//! The shaping seam under `xetex` (docs/12 6.1): a word is set once by the
//! shaper and becomes a [`prelum_box::Word`], not one glyph per character.
//!
//! The font is Lin Libertine from tectonic's test assets: its GSUB ligature
//! table names `f_i` and its GPOS table kerns `AV`.

use std::path::Path as FsPath;

use prelum_box::Node;
use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality};

const FONT: &str = "LinLibertine_R_G.ttf";

fn refs(name: &str) -> Option<Vec<u8>> {
    let path = FsPath::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/tectonic/tests/assets")
        .join(name);
    std::fs::read(path).ok()
}

struct Fonts;

impl FontSource for Fonts {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name == FONT.as_bytes() {
            return refs(FONT);
        }
        None
    }
}

/// Set `body` in the font and return the hbox's nodes.
fn set(body: &str) -> Option<Vec<Node>> {
    refs(FONT)?;
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.set_font_source(Box::new(Fonts));
    let src = format!(r#"\catcode`\_=11 \font\x="[{FONT}]" \setbox0=\hbox{{{body}}}"#);
    it.push_source(Box::new(BytesSource::new("test", src.into_bytes())));
    it.run();
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    match it.expander().eqtb().box_register(0).expect("a box") {
        Node::HList(b) => Some(b.list.clone()),
        other => panic!("register 0 does not hold a box: {other:?}"),
    }
}

#[test]
fn fi_is_one_shaped_word() {
    let Some(nodes) = set(r"\x fi") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let word = match nodes.as_slice() {
        [Node::Word(word)] => word,
        other => panic!("expected one native word, got {other:?}"),
    };
    assert_eq!(word.chars, vec![u32::from('f'), u32::from('i')]);
    let bytes = refs(FONT).expect("the font is there");
    let font = prelum_font_otf::Font::parse(&bytes).expect("a valid font");
    let ligature = font.glyph_id(b"f_i").expect("post names f_i");
    assert_eq!(word.glyphs.len(), 1, "the ligature is one glyph");
    assert_eq!(word.glyphs[0].glyph, ligature);
    assert_eq!(word.glyphs[0].cluster, 0);
    assert_eq!(
        i64::from(word.dims.width),
        i64::from(font.advance(ligature).expect("hmtx has f_i")) * 320,
        "the width is the ligature's advance at 10pt"
    );
}

#[test]
fn a_kerning_pair_is_one_word_with_two_glyphs() {
    let Some(nodes) = set(r"\x AV") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let word = match nodes.as_slice() {
        [Node::Word(word)] => word,
        other => panic!("expected one native word, got {other:?}"),
    };
    assert_eq!(word.chars.len(), 2);
    assert_eq!(word.glyphs.len(), 2);
    let bytes = refs(FONT).expect("the font is there");
    let font = prelum_font_otf::Font::parse(&bytes).expect("a valid font");
    let a = font.glyph_id(b"A").expect("post names A");
    let v = font.glyph_id(b"V").expect("post names V");
    assert_eq!(word.glyphs[0].glyph, a);
    assert_eq!(word.glyphs[1].glyph, v);
    // Value1.XAdvance for the class pair (A, V) is -229 units; at 10pt with
    // 2048 units per em one unit is 320 scaled points.
    let kerned = font.advance(a).expect("hmtx has A") - 229;
    assert_eq!(word.glyphs[0].advance, kerned * 320);
    assert_eq!(word.glyphs[1].advance, font.advance(v).expect("hmtx has V") * 320);
}

#[test]
fn xetexglyph_sets_a_native_glyph_by_id_with_its_metrics() {
    let Some(bytes) = refs(FONT) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let font = prelum_font_otf::Font::parse(&bytes).expect("a valid font");
    let gid = font.glyph_id(b"A").expect("post names A");
    let Some(nodes) = set(&format!(
        r"\XeTeXuseglyphmetrics=1 \x \XeTeXglyph{gid}"
    )) else {
        return;
    };
    let [Node::Glyph(glyph)] = nodes.as_slice() else {
        panic!("expected one native glyph, got {nodes:?}");
    };
    assert_eq!(glyph.ch, u32::from(gid));
    let otf = prelum_font_otf::OtfFont::parse(&bytes, prelum_font::DESIGN_SIZE)
        .expect("a valid OpenType font");
    let info = otf.glyph_info(gid).expect("hmtx has A");
    assert_eq!(
        glyph.dims,
        prelum_box::Dimensions::new(info.width, info.height, info.depth)
    );
}

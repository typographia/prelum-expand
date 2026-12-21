//! pdfTeX's `\letterspacefont`: a widened copy of a font.
//!
//! Test names follow the obligations in spec/fonts.allium.

use prelum_expand::eqtb::Letterspace;
use prelum_expand::{Font, FontSource, Interpreter};
use prelum_font::Tag;
use prelum_input::{BytesSource, CatcodeTable};

struct Cmr10;

impl FontSource for Cmr10 {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name != b"cmr10" {
            return None;
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm");
        std::fs::read(path).ok()
    }
}

fn run_with_cmr10(src: &str) -> Option<Interpreter> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm");
    if !path.exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

fn named(it: &Interpreter, name: &[u8]) -> Option<Font> {
    let eqtb = it.expander().eqtb();
    (0..eqtb.font_count())
        .map(|id| eqtb.font(u16::try_from(id).unwrap()).clone())
        .find(|font| font.name.as_ref() == name)
}

#[test]
fn rule_success_a_letterspaced_font_widens_its_characters() {
    let Some(it) = run_with_cmr10(
        "\\font\\a=cmr10 at 10pt \\letterspacefont\\b=\\a 100 \\message{\\the\\fontdimen6\\b}",
    ) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let source = named(&it, b"cmr10").expect("the source font");
    let spaced = named(&it, b"cmr10+100ls").expect("the letterspaced font");
    assert_eq!(spaced.base_name.as_ref(), b"cmr10");
    assert_eq!(spaced.letterspace, Some(Letterspace { delta: 65536, shift: 32768 }));
    // The source em is 10pt = 655360sp, so 100 thousandths is 65536sp of
    // extra width and half of that of ink shift (pdftex.web:17724, 17766).
    let before = source.metrics.as_ref().unwrap().metrics().char_info(65).unwrap();
    let after = spaced.metrics.as_ref().unwrap().metrics().char_info(65).unwrap();
    assert_eq!(after.width - before.width, 65536);
    assert_eq!(after.height, before.height);
    assert_eq!(after.depth, before.depth);
}

#[test]
fn rule_success_a_negative_amount_narrows_and_keeps_its_sign_in_the_name() {
    let Some(it) = run_with_cmr10(
        "\\font\\a=cmr10 at 10pt \\letterspacefont\\b=\\a -50",
    ) else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let spaced = named(&it, b"cmr10-50ls").expect("the narrowed font");
    assert_eq!(
        spaced.letterspace,
        Some(Letterspace { delta: -32768, shift: -16384 })
    );
    let source = named(&it, b"cmr10").expect("the source font");
    let before = source.metrics.as_ref().unwrap().metrics().char_info(65).unwrap();
    let after = spaced.metrics.as_ref().unwrap().metrics().char_info(65).unwrap();
    assert_eq!(after.width - before.width, -32768);
}

#[test]
fn rule_success_nolig_clears_the_ligature_tags() {
    let Some(it) = run_with_cmr10(
        "\\font\\a=cmr10 at 10pt \\letterspacefont\\b=\\a 100 nolig",
    ) else {
        return;
    };
    let source = named(&it, b"cmr10").expect("the source font");
    let spaced = named(&it, b"cmr10+100ls").expect("the letterspaced font");
    let before = source.metrics.as_ref().unwrap().metrics().char_info(102).unwrap();
    let after = spaced.metrics.as_ref().unwrap().metrics().char_info(102).unwrap();
    assert_eq!(before.tag, Tag::Ligature);
    assert_eq!(after.tag, Tag::None);
}

#[test]
fn rule_failure_a_letterspaced_font_widens_its_characters_1() {
    // The source font keeps its own widths: the copy is a new record.
    let Some(it) = run_with_cmr10(
        "\\font\\a=cmr10 at 10pt \\letterspacefont\\b=\\a 100",
    ) else {
        return;
    };
    let source = named(&it, b"cmr10").expect("the source font");
    assert!(source.letterspace.is_none());
    let before = source.metrics.as_ref().unwrap().metrics().char_info(65).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm");
    let base = prelum_font_tfm::Tfm::parse(&std::fs::read(path).unwrap())
        .unwrap()
        .at(source.size);
    let original = base.char_info(65).unwrap();
    assert_eq!(before.width, original.width);
}

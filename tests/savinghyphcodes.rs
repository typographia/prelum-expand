//! e-TeX's `\savinghyphcodes`: `\patterns` may keep the `\lccode` values
//! that were in force when it ran, and hyphenation then uses them instead
//! of the document's current ones (etex.ch:6230, 6289).

use prelum_box::Node;
use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

struct Cmr10;

impl FontSource for Cmr10 {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name != b"cmr10" {
            return None;
        }
        std::fs::read(tfm_path()).ok()
    }
}

fn tfm_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm")
}

fn run(src: &str) -> Option<Interpreter> {
    if !tfm_path().exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

/// How many hyphen glyphs (the test font writes them as `X`, code 88) the
/// page's lines hold.
fn hyphens(it: &Interpreter) -> usize {
    fn in_list(list: &[Node]) -> usize {
        list.iter()
            .map(|node| match node {
                Node::Glyph(g) if g.ch == 88 => 1,
                Node::HList(b) => in_list(&b.list),
                Node::VList(b) => in_list(&b.list),
                _ => 0,
            })
            .sum()
    }
    in_list(it.list())
}

/// Each `aaaa` is 20pt wide; three of them in 60pt leave no room for two
/// words, so the line needs a hyphen break.
const PARAMS: &str = r"\font\a=cmr10 \hyphenchar\a=88 \a \lefthyphenmin=1 \righthyphenmin=1
    \pretolerance=-1 \tolerance=10000 \hsize=6em \parindent=0pt \vsize=200pt ";

#[test]
fn rule_success_saved_codes_hyphenate_after_lccode_changes() {
    // The codes saved with the patterns say `a` is `a`, so the word still
    // hyphenates after the document zeroes its \lccode.
    let src = format!(
        "{PARAMS}\\savinghyphcodes=1 \\lccode`a=`a \\patterns{{a1a}} \\lccode`a=0 aaaa aaaa aaaa\\par"
    );
    let Some(it) = run(&src) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(hyphens(&it) > 0, "the saved code hyphenates the word");
}

#[test]
fn rule_success_without_saving_the_current_codes_are_used() {
    // Without \savinghyphcodes the patterns were entered with no saved
    // codes, and the zeroed \lccode makes every character a non-letter: no
    // word forms, so no hyphen is inserted.
    let src = format!(
        "{PARAMS}\\lccode`a=`a \\patterns{{a1a}} \\lccode`a=0 aaaa aaaa aaaa\\par"
    );
    let Some(it) = run(&src) else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(hyphens(&it), 0, "no saved codes, no hyphenation");
}

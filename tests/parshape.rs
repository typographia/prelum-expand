//! The shape of a paragraph: \parshape and \hangindent.
//!
//! Test names follow the obligations in spec/parshape.allium: every
//! obligation id, snake-cased, is a test name here.  tools/check-obligations.py
//! fails when one is missing.

use prelum_box::Node;
use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

/// cmr10, read from the reference tree, as a font source.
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

/// Run a document with cmr10 available, or `None` when the reference tree is
/// not checked out.
fn run(src: &str) -> Option<Interpreter> {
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

/// The width and the shift of every line box the run shipped.
///
/// \vsize is large enough that the paragraph stays on one page, and the lines
/// are collected across every page in case it does not.
fn lines(it: &Interpreter) -> Vec<(i32, i32)> {
    it.pages()
        .iter()
        .filter_map(|node| match node {
            Node::VList(page) => Some(&page.list),
            _ => None,
        })
        .flatten()
        .filter_map(|node| match node {
            Node::HList(box_) => Some((box_.dims.width, box_.shift)),
            _ => None,
        })
        .collect()
}

/// Thirty words, so that the paragraph is several lines at any width these
/// tests use.
const WORDS: &str = "a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a";

#[test]
fn rule_success_a_paragraph_shape_sets_each_lines_width() {
    // Two shaped lines of 60pt and 40pt, then the last entry for every line
    // after them (tex.web:16743).
    let Some(it) = run(&format!(
        "\\font\\a=cmr10 \\hsize=100pt \\vsize=200pt \\parindent=0pt \
         \\parshape 2 10pt 60pt 20pt 40pt \\a {WORDS}\\par\\end"
    )) else {
        return;
    };
    let lines = lines(&it);
    assert!(
        lines.len() >= 3,
        "the paragraph has several lines: {lines:?}"
    );
    assert_eq!(lines[0].0, 60 * 65_536, "the first line's width");
    assert_eq!(lines[1].0, 40 * 65_536, "the second line's width");
    assert_eq!(lines[2].0, 40 * 65_536, "the last entry repeats");
}

#[test]
fn rule_success_a_hanging_indent_narrows_the_lines_it_applies_to() {
    // \hangafter=1 leaves the first line at \hsize and narrows the rest by
    // \hangindent (tex.web:16720).
    let Some(it) = run(&format!(
        "\\font\\a=cmr10 \\hsize=100pt \\vsize=200pt \\parindent=0pt \
         \\hangindent=20pt \\hangafter=1 \\a {WORDS}\\par\\end"
    )) else {
        return;
    };
    let lines = lines(&it);
    assert!(
        lines.len() >= 3,
        "the paragraph has several lines: {lines:?}"
    );
    assert_eq!(lines[0].0, 100 * 65_536, "the first line is not hanging");
    assert_eq!(lines[1].0, 80 * 65_536, "the second line hangs");
    assert_eq!(lines[2].0, 80 * 65_536, "and so does every line after it");
}

#[test]
fn rule_success_a_paragraph_shape_ends_with_its_group() {
    // The shape is a pointer in TeX, and eq_define saves it (tex.web:23285),
    // so a list environment's shape goes away with its group.
    let Some(it) = run("{\\parshape 1 10pt 50pt}\\showthe\\parshape") else {
        return;
    };
    assert_eq!(it.transcript(), "> 0.\n");
}

#[test]
fn rule_success_a_paragraph_shape_reads_as_its_line_count() {
    let Some(it) = run("\\parshape 2 10pt 50pt 20pt 60pt \\showthe\\parshape") else {
        return;
    };
    assert_eq!(it.transcript(), "> 2.\n");
    let Some(it) = run("\\parshape 0 \\showthe\\parshape") else {
        return;
    };
    assert_eq!(it.transcript(), "> 0.\n");
}

#[test]
fn rule_success_a_paragraph_shape_ends_with_the_paragraph() {
    // normal_paragraph resets the three parameters after the lines are made
    // (tex.web:20756), so a shape set outside a group does not carry over.
    let Some(it) = run(&format!(
        "\\font\\a=cmr10 \\hsize=100pt \\vsize=200pt \\parindent=0pt \
         \\hangindent=20pt \\hangafter=1 \\a {WORDS}\\par \
         \\showthe\\hangindent \\showthe\\hangafter \\showthe\\parshape"
    )) else {
        return;
    };
    assert_eq!(it.transcript(), "> 0.0pt.\n> 1.\n> 0.\n");
}

#[test]
fn rule_success_a_line_is_packed_to_its_own_width() {
    // The indent is the box's shift, not part of the line: post_line_break
    // packs to the width and shifts the box (tex.web:17429).
    let Some(it) = run(&format!(
        "\\font\\a=cmr10 \\hsize=100pt \\vsize=200pt \\parindent=0pt \
         \\parshape 2 10pt 60pt 20pt 40pt \\a {WORDS}\\par\\end"
    )) else {
        return;
    };
    let lines = lines(&it);
    assert!(
        lines.len() >= 3,
        "the paragraph has several lines: {lines:?}"
    );
    assert_eq!(lines[0].1, 10 * 65_536, "the first line's indent");
    assert_eq!(lines[1].1, 20 * 65_536, "the second line's indent");
    assert_eq!(lines[2].1, 20 * 65_536, "the last entry repeats");
}

#[test]
fn rule_success_an_insertion_starts_with_the_normal_shape() {
    // \insert opens its own group and calls normal_paragraph (tex.web:21209),
    // so the note it holds is set full width even inside a shaped paragraph,
    // and the enclosing shape is back once the group ends.
    let Some(it) = run(r"\font\a=cmr10 \hsize=100pt \parshape 1 20pt 60pt
          \insert0{\showthe\parshape x}\showthe\parshape\par")
    else {
        return;
    };
    assert_eq!(it.transcript(), "> 0.\n> 1.\n");
}

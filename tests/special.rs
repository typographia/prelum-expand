//! \special: a whatsit for the output driver.
//!
//! Test names follow the obligations in spec/special.allium.  Where the bytes
//! land in the DVI is tested in crates/prelum-dvi/tests.

use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

/// cmsy10 and cmex10, for the one test that sets a formula: math refuses
/// to run without a symbol font and an extension font (tex.web:22435).
struct Reference;

impl FontSource for Reference {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let path = match name {
            b"cmsy10" => "refs/engines/texlive-source/texk/dvipsk/testdata/cmsy10.tfm",
            b"cmex10" => "refs/engines/texlive-source/texk/dvipsk/testdata/cmex10.tfm",
            _ => return None,
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        std::fs::read(root.join(path)).ok()
    }
}

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Reference));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// A \showbox with the nesting depth opened.
fn shown(src: &str) -> String {
    // The math fonts are there for the formula test; the others ignore them.
    let it = run(&format!(
        concat!(
            r"\showboxdepth=3 \showboxbreadth=9 \font\tensy=cmsy10 ",
            r"\font\tenex=cmex10 \textfont2=\tensy \scriptfont2=\tensy ",
            r"\scriptscriptfont2=\tensy \textfont3=\tenex \scriptfont3=\tenex ",
            r"\scriptscriptfont3=\tenex {}"
        ),
        src
    ));
    it.transcript().to_string()
}

#[test]
fn rule_success_a_special_is_a_whatsit() {
    // It takes no room, and the box prints the bytes it carries.
    let line = shown(r"\setbox0=\hbox{\special{hello}}\showbox0");
    assert!(line.contains("\\hbox(0.0+0.0)x0.0"), "{line}");
    assert!(line.contains("\\special{hello}"), "{line}");
}

#[test]
fn rule_success_a_special_joins_its_line() {
    // The whatsit is inside the paragraph's line box, not beside it.
    let line = shown(
        r"\hsize=100pt\setbox0=\vbox{\noindent\vrule height 2pt width 3pt\special{hi}\par}\showbox0",
    );
    let hbox = line.find("\\hbox(2.0+0.0)x100.0").expect("the line box");
    let special = line.find("\\special{hi}").expect("the whatsit");
    assert!(hbox < special, "{line}");
    assert!(line[special..].starts_with("\\special{hi}\n"), "{line}");
}

/// Whether the reference fonts this test needs are on disk.
///
/// They live under the (gitignored) `refs/` tree; a fresh worktree or a
/// checkout without it would otherwise report the formula's deletion for
/// missing fonts as a wrong formula, so the test is skipped instead.
fn reference_fonts_available() -> bool {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    [
        "refs/engines/texlive-source/texk/dvipsk/testdata/cmsy10.tfm",
        "refs/engines/texlive-source/texk/dvipsk/testdata/cmex10.tfm",
    ]
    .iter()
    .all(|path| root.join(path).is_file())
}

#[test]
fn rule_success_a_special_in_a_formula_joins_the_mlist() {
    // A formula is an mlist, not a node list: the whatsit has to become an
    // item of it, as a \vrule does, or it is lost when the mlist is
    // converted back to a box.  `$a \color{black}= b$` is the case that
    // found it.
    if !reference_fonts_available() {
        return;
    }
    let line = shown(r"\setbox0=\hbox{$\vrule height2pt width3pt \special{c}$}\showbox0");
    let rule = line.find("\\rule").unwrap_or_else(|| panic!("no rule in {line}"));
    let special = line
        .find("\\special{c}")
        .unwrap_or_else(|| panic!("no whatsit in {line}"));
    assert!(rule < special, "{line}");
}

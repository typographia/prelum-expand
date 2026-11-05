//! The current font.
//!
//! Test names follow the obligations in spec/curfont.allium.

use prelum_expand::{FontSource, Interpreter, Meaning};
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

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn font_id(it: &mut Interpreter, name: &[u8]) -> u16 {
    let cs = it.expander_mut().lexer_mut().interner_mut().intern(name);
    match it.expander().eqtb().get(cs) {
        Meaning::Font(f) => f,
        other => panic!(
            "{} should be a font, got {other:?}",
            String::from_utf8_lossy(name)
        ),
    }
}

#[test]
fn rule_success_every_run_starts_with_the_null_font() {
    assert_eq!(run("\\showthe\\font").transcript(), "> \\nullfont .\n");
}

#[test]
fn rule_failure_every_run_starts_with_the_null_font_1() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\showthe\\font") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a .\n");
}

#[test]
fn rule_success_a_font_identifier_selects_the_font() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 \\a\\b\\showthe\\font") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\b .\n");
}

#[test]
fn rule_failure_a_font_identifier_selects_the_font_1() {
    // Selecting is not a copy: the slot holds the font number, so a second
    // selection replaces it.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a\\a\\showthe\\font") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a .\n");
}

#[test]
fn rule_success_the_current_font_is_a_font_where_a_font_is_expected() {
    let Some(mut it) = run_with_cmr10(
        "\\font\\a=cmr10 \\a \\fontdimen2\\font=5pt \\message{\\the\\fontdimen2\\font}",
    ) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "5.0pt");
    let a = font_id(&mut it, b"a");
    assert_eq!(it.expander().eqtb().font(a).params[1], 5 * 65_536);
}

#[test]
fn rule_failure_the_current_font_is_a_font_where_a_font_is_expected_1() {
    // Before any selection \font is the null font, so the write lands there.
    let it = run("\\fontdimen2\\font=5pt");
    assert_eq!(it.expander().eqtb().font(0).params[1], 5 * 65_536);
}

#[test]
fn rule_success_a_group_restores_the_current_font() {
    // Two sizes, because two identifiers for one file at one size share a
    // record and the second one renames it: \\a would then print as \\b.
    let Some(it) =
        run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 at 12pt \\a{\\b}\\showthe\\font")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a .\n");
}

#[test]
fn rule_failure_a_group_restores_the_current_font_1() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 {\\a}\\showthe\\font") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\nullfont .\n");
}

#[test]
fn selecting_a_font_is_an_assignment() {
    // set_font is in the Assignments section, so the hook fires.
    let Some(it) =
        run_with_cmr10("\\font\\a=cmr10 \\def\\x{\\message{after}}\\afterassignment\\x\\a")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "after");
}

#[test]
fn rule_success_fontname_names_the_font() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\message{[\\fontname\\a]}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "[cmr10]");
    // The null font has a name too, and it is what \font means before any
    // font is selected.
    assert_eq!(
        run("\\message{[\\fontname\\font]}").transcript(),
        "[nullfont]"
    );
}

#[test]
fn rule_success_a_font_used_at_another_size_says_so() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 at 7pt \\message{[\\fontname\\a]}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "[cmr10 at 7.0pt]");
}

#[test]
fn rule_failure_a_font_used_at_another_size_says_so_1() {
    // At the design size there is nothing to add.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\message{[\\fontname\\a]}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "[cmr10]");
}

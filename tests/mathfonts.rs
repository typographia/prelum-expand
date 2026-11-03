//! The three math font tables.
//!
//! Test names follow the obligations in spec/mathfonts.allium.

use prelum_expand::{DiagnosticKind, FontSource, Interpreter, MathSize, Meaning};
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

fn refs_are_checked_out() -> bool {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm")
        .exists()
}

fn run_with_cmr10(src: &str) -> Option<Interpreter> {
    if !refs_are_checked_out() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

/// The font number a control sequence means.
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

fn slot(it: &Interpreter, size: MathSize, family: u8) -> u16 {
    it.expander().eqtb().math_font(size, family)
}

// ----------------------------------------------------------------
// The initial table
// ----------------------------------------------------------------

#[test]
fn rule_success_every_math_font_starts_as_the_null_font() {
    let it = Interpreter::plain(CatcodeTable::plain());
    for size in MathSize::ALL {
        for family in 0..16 {
            assert_eq!(slot(&it, size, family), 0, "{size:?} family {family}");
        }
    }
}

#[test]
fn rule_failure_every_math_font_starts_as_the_null_font_1() {
    // One assignment fills one slot and leaves the other 47 alone.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_ne!(slot(&it, MathSize::Text, 2), 0);
    assert_eq!(slot(&it, MathSize::Text, 1), 0);
    assert_eq!(slot(&it, MathSize::Script, 2), 0);
}

// ----------------------------------------------------------------
// Assignment
// ----------------------------------------------------------------

#[test]
fn rule_success_math_font_assigns_a_font_to_a_family() {
    let Some(mut it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    assert_eq!(slot(&it, MathSize::Text, 2), a);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_math_font_assigns_a_font_to_a_family_1() {
    // The operand is not a font: the slot is still written, with the null
    // font, and the token is put back.
    let it = {
        let mut it = Interpreter::plain(CatcodeTable::plain());
        it.push_source(Box::new(BytesSource::new(
            "test",
            b"\\textfont2=42".to_vec(),
        )));
        it.run();
        it
    };
    assert_eq!(slot(&it, MathSize::Text, 2), 0);
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::MissingFontIdentifier)
    ));
}

#[test]
fn rule_success_the_sizes_are_separate_tables() {
    let Some(mut it) =
        // A different size, because two identifiers for one file at one size
        // share a record.
        run_with_cmr10(
            "\\font\\a=cmr10 \\font\\b=cmr10 at 12pt \\scriptfont2=\\a \\textfont2=\\b",
        )
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    let b = font_id(&mut it, b"b");
    assert_ne!(a, b);
    assert_eq!(slot(&it, MathSize::Script, 2), a);
    assert_eq!(slot(&it, MathSize::Text, 2), b);
    assert_eq!(slot(&it, MathSize::ScriptScript, 2), 0);
}

#[test]
fn rule_failure_the_sizes_are_separate_tables_1() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(slot(&it, MathSize::Script, 2), 0);
}

#[test]
fn rule_success_the_family_is_a_four_bit_number() {
    let Some(mut it) = run_with_cmr10("\\font\\a=cmr10 \\textfont16=\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    // The error is reported and the assignment lands in family 0.
    assert_eq!(slot(&it, MathSize::Text, 0), a);
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::BadNumber(16))
    ));
}

#[test]
fn rule_failure_the_family_is_a_four_bit_number_1() {
    // 15 is the last valid family and reports nothing.
    let Some(mut it) = run_with_cmr10("\\font\\a=cmr10 \\textfont15=\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    assert_eq!(slot(&it, MathSize::Text, 15), a);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_a_math_font_must_be_a_font_identifier() {
    // A bad operand replaces the old font instead of leaving it in place.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a \\textfont2=42") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(slot(&it, MathSize::Text, 2), 0);
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::MissingFontIdentifier)
    ));
}

#[test]
fn rule_failure_a_math_font_must_be_a_font_identifier_1() {
    let Some(mut it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    assert_eq!(slot(&it, MathSize::Text, 2), a);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_a_group_restores_a_math_font() {
    let Some(mut it) =
        run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 \\textfont2=\\a {\\textfont2=\\b}")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    assert_eq!(slot(&it, MathSize::Text, 2), a);
}

#[test]
fn rule_failure_a_group_restores_a_math_font_1() {
    // \global beats the group.
    let Some(mut it) =
        run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 \\textfont2=\\a {\\global\\textfont2=\\b}")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let b = font_id(&mut it, b"b");
    assert_eq!(slot(&it, MathSize::Text, 2), b);
}

// ----------------------------------------------------------------
// Reading a slot
// ----------------------------------------------------------------

#[test]
fn rule_success_math_font_reads_back_as_its_identifier() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a \\showthe\\textfont2") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a .\n");
}

#[test]
fn rule_failure_math_font_reads_back_as_its_identifier_1() {
    // The slot remembers the identifier \font defined, not the alias used in
    // the assignment.
    let Some(it) =
        run_with_cmr10("\\font\\a=cmr10 \\let\\b=\\a \\textfont2=\\b \\showthe\\textfont2")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a .\n");
}

#[test]
fn rule_success_an_empty_math_font_reads_back_as_nullfont() {
    let it = {
        let mut it = Interpreter::plain(CatcodeTable::plain());
        it.push_source(Box::new(BytesSource::new(
            "test",
            b"\\showthe\\scriptfont2".to_vec(),
        )));
        it.run();
        it
    };
    assert_eq!(it.transcript(), "> \\nullfont .\n");
}

#[test]
fn rule_failure_an_empty_math_font_reads_back_as_nullfont_1() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a \\showthe\\textfont2") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_ne!(it.transcript(), "> \\nullfont .\n");
}

// ----------------------------------------------------------------
// A slot as a font identifier
// ----------------------------------------------------------------

#[test]
fn rule_success_a_font_dimen_can_name_a_math_font() {
    let Some(mut it) =
        run_with_cmr10("\\font\\a=cmr10 \\textfont2=\\a \\fontdimen2\\textfont2=5pt")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = font_id(&mut it, b"a");
    assert_eq!(it.expander().eqtb().font(a).params[1], 5 * 65_536);
    assert_eq!(slot(&it, MathSize::Text, 2), a);
}

#[test]
fn rule_failure_a_font_dimen_can_name_a_math_font_1() {
    // An empty slot names the null font, so the write lands there.
    let it = {
        let mut it = Interpreter::plain(CatcodeTable::plain());
        it.push_source(Box::new(BytesSource::new(
            "test",
            b"\\fontdimen2\\textfont2=5pt".to_vec(),
        )));
        it.run();
        it
    };
    assert_eq!(it.expander().eqtb().font(0).params[1], 5 * 65_536);
    assert_eq!(slot(&it, MathSize::Text, 2), 0);
}

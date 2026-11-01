//! Font identifiers and \fontdimen.
//!
//! Test names follow the obligations in spec/fonts.allium.

use prelum_expand::{DiagnosticKind, Font, Interpreter, Meaning};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn font(it: &Interpreter, id: u16) -> &Font {
    it.expander().eqtb().font(id)
}

/// A font that is not the null font, for the cases where the null font is no
/// longer the last one.
fn second_font() -> Font {
    Font {
        name: Box::from(&b"other"[..]),
        params: vec![0; 7],
        hyphen_char: 0,
        skew_char: -1,
        size: 0,
    }
}

// ----------------------------------------------------------------
// the null font
// ----------------------------------------------------------------

#[test]
fn rule_success_null_font_is_the_first_font() {
    let it = run("");
    assert_eq!(it.expander().eqtb().font_count(), 1);
    assert_eq!(&*font(&it, 0).name, b"nullfont");
    assert_eq!(font(&it, 0).params.len(), 7);
    assert!(font(&it, 0).params.iter().all(|p| *p == 0));
}

#[test]
fn rule_failure_null_font_is_the_first_font_1() {
    // A font added later is a different number, so font 0 stays the null font.
    let mut it = run("");
    let id = it.expander_mut().eqtb_mut().add_font(second_font());
    assert_eq!(id, 1);
    assert_ne!(font(&it, id).name, font(&it, 0).name);
}

// ----------------------------------------------------------------
// \fontdimen
// ----------------------------------------------------------------

#[test]
fn rule_success_font_dimen_assigns_a_parameter() {
    // 7pt is 7 * 65536 scaled points.
    let it = run("\\fontdimen3\\nullfont=7pt");
    assert_eq!(font(&it, 0).params[2], 458_752);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_font_dimen_assigns_a_parameter_1() {
    // Only that parameter changes.
    let it = run("\\fontdimen3\\nullfont=7pt");
    assert_eq!(font(&it, 0).params[0], 0);
    assert_eq!(font(&it, 0).params[3], 0);
}

#[test]
fn rule_success_font_dimen_grows_the_last_font() {
    // 13pt, the value trip.tex gives the null font's twelfth parameter.
    let it = run("\\fontdimen12\\nullfont=13pt");
    assert_eq!(font(&it, 0).params.len(), 12);
    assert_eq!(font(&it, 0).params[11], 851_968);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_font_dimen_grows_the_last_font_1() {
    // Growing does not disturb the parameters that were already there.
    let it = run("\\fontdimen1\\nullfont=5pt \\fontdimen12\\nullfont=13pt");
    assert_eq!(font(&it, 0).params.len(), 12);
    assert_eq!(font(&it, 0).params[0], 327_680);
}

#[test]
fn rule_success_font_dimen_reports_a_font_that_is_full() {
    // Once another font exists, the null font may not grow.
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.expander_mut().eqtb_mut().add_font(second_font());
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\fontdimen12\\nullfont=13pt".to_vec(),
    )));
    it.run();

    assert_eq!(it.diagnostics().len(), 1);
    assert_eq!(font(&it, 0).params.len(), 7);
}

#[test]
fn rule_failure_font_dimen_reports_a_font_that_is_full_1() {
    // The last font may still grow.
    let mut it = Interpreter::new(CatcodeTable::plain());
    let id = it.expander_mut().eqtb_mut().add_font(second_font());
    let other = it
        .expander_mut()
        .lexer_mut()
        .interner_mut()
        .intern_multi(b"other");
    it.expander_mut()
        .eqtb_mut()
        .set(other, Meaning::Font(id), true);
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\fontdimen12\\other=13pt".to_vec(),
    )));
    it.run();

    assert_eq!(it.diagnostics().len(), 0);
    assert_eq!(font(&it, 1).params.len(), 12);
    assert_eq!(font(&it, 1).params[11], 851_968);
}

#[test]
fn rule_success_font_dimen_rejects_zero() {
    let it = run("\\fontdimen0\\nullfont=1pt");
    assert_eq!(it.diagnostics().len(), 1);
    assert_eq!(font(&it, 0).params.len(), 7);
    // The value was still scanned, and scan_dimen takes the space that ends
    // it, so nothing at all is left over.
    assert_eq!(it.tokens().len(), 0);
}

#[test]
fn rule_failure_font_dimen_rejects_zero_1() {
    // Parameter 1 is the first valid one.
    let it = run("\\fontdimen1\\nullfont=1pt");
    assert_eq!(it.diagnostics().len(), 0);
    assert_eq!(font(&it, 0).params[0], 65_536);
}

#[test]
fn rule_success_font_dimen_requires_a_font_identifier() {
    let it = run("\\fontdimen1 x=1pt");
    // x is not a font: the null font is used, so the parameter is still
    // written -- with zero, because the dimension scan then fails as well.
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(&d.kind, DiagnosticKind::MissingFontIdentifier)));
    assert_eq!(font(&it, 0).params[0], 0);
    // x was put back and 1pt was never reached, so all of it is read as text.
    assert_eq!(it.tokens().len(), 6, "x, =, 1, p, t, and the endline space");
}

#[test]
fn rule_failure_font_dimen_requires_a_font_identifier_1() {
    let it = run("\\fontdimen1\\nullfont=1pt");
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// groups
// ----------------------------------------------------------------

#[test]
fn rule_success_font_parameters_are_not_saved_by_groups() {
    let it = run("{\\fontdimen1\\nullfont=5pt}");
    assert_eq!(font(&it, 0).params[0], 327_680);
}

#[test]
fn rule_failure_font_parameters_are_not_saved_by_groups_1() {
    // The group is real: a register assigned in it is restored, while the
    // font parameter is not.
    let it = run("{\\count0=5\\fontdimen1\\nullfont=5pt}");
    assert_eq!(it.expander().eqtb().count(0), 0);
    assert_eq!(font(&it, 0).params[0], 327_680);
}
// ----------------------------------------------------------------
// \hyphenchar and \skewchar
// ----------------------------------------------------------------

/// The characters the loop recorded, without the endline space.
fn inserted(it: &Interpreter) -> String {
    let mut s: String = it
        .tokens()
        .iter()
        .map(|t| match t {
            prelum_input::Token::Char(c, _) => char::from(*c),
            _ => '?',
        })
        .collect();
    if s.ends_with(' ') {
        s.pop();
    }
    s
}

#[test]
fn rule_success_font_integer_assignment_takes_effect() {
    let it = run("\\hyphenchar\\nullfont=1 \\the\\hyphenchar\\nullfont");
    assert_eq!(inserted(&it), "1");
    assert_eq!(font(&it, 0).hyphen_char, 1);
    assert_eq!(it.diagnostics().len(), 0);

    let it = run("\\skewchar\\nullfont=\u{60}B \\the\\skewchar\\nullfont");
    assert_eq!(inserted(&it), "66");
    assert_eq!(font(&it, 0).skew_char, 66);
}

#[test]
fn rule_failure_font_integer_assignment_takes_effect_1() {
    // The two integers are independent, and the null font starts with a
    // hyphen (45) for one and -1 for the other.
    let it = run("\\hyphenchar\\nullfont=1");
    assert_eq!(font(&it, 0).hyphen_char, 1);
    assert_eq!(font(&it, 0).skew_char, -1);
    assert_eq!(inserted(&run("\\the\\hyphenchar\\nullfont")), "45");
}

#[test]
fn rule_success_font_integers_are_not_saved_by_groups() {
    let it = run("{\\hyphenchar\\nullfont=1}");
    assert_eq!(font(&it, 0).hyphen_char, 1);
}

#[test]
fn rule_failure_font_integers_are_not_saved_by_groups_1() {
    // A register assigned in the same group *is* undone, which is what makes
    // the font integer's survival a fact about the save stack.
    let it = run("{\\count0=5\\hyphenchar\\nullfont=1}");
    assert_eq!(it.expander().eqtb().count(0), 0);
    assert_eq!(font(&it, 0).hyphen_char, 1);
}

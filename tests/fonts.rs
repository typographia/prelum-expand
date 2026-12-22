//! Font identifiers and \fontdimen.
//!
//! Test names follow the obligations in spec/fonts.allium.

use prelum_expand::{DiagnosticKind, Font, FontSource, Interpreter, Meaning};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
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
        id: None,
        name: Box::from(&b"other"[..]),
        base_name: Box::from(&b"other"[..]),
        params: vec![0; 7],
        hyphen_char: 0,
        skew_char: -1,
        char_codes: Default::default(),
        size: 0,
        metrics: None,
        letterspace: None,
    }
}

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
    it.capture_tokens();
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

// ----------------------------------------------------------------
// \font
// ----------------------------------------------------------------

#[test]
fn rule_success_font_loads_a_metric_file() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\message{\\the\\fontdimen2\\a}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "3.33333pt");
    assert_eq!(it.diagnostics().len(), 0);
    // The identifier names the font, and the font carries its metrics.
    assert_eq!(&*font(&it, 1).name, b"cmr10");
    assert!(font(&it, 1).metrics.is_some());

    // The target is defined before the file name is scanned
    // (tex.web:23367), so the `\a` written right after the name is already a
    // font identifier: `scan_keyword("at")` reads it, puts it back, and the
    // `A` that follows is set in the new font.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}") else {
        return;
    };
    let node = it
        .expander()
        .eqtb()
        .box_register(0)
        .expect("box 0 is set");
    let glyph = match node {
        prelum_box::Node::HList(h) => h.list.first().cloned(),
        other => panic!("box 0 should be an hbox, got {other:?}"),
    };
    match glyph {
        Some(prelum_box::Node::Glyph(g)) => {
            assert_eq!(g.font, 1, "the glyph is set in \\a");
        }
        other => panic!("the box should hold a glyph, got {other:?}"),
    }
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_font_loads_a_metric_file_1() {
    let Some(it) = run_with_cmr10("\\font\\a=nosuch \\message{\\the\\fontdimen2\\a}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "0.0pt");
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::FontNotLoadable { found: false, .. })
    ));
}

#[test]
fn rule_success_font_at_size_scales_the_metrics() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 at 12pt \\message{\\the\\fontdimen2\\a}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "4.0pt");
}

#[test]
fn rule_failure_font_at_size_scales_the_metrics_1() {
    // Without an at size the design size is used.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\message{\\the\\fontdimen2\\a}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "3.33333pt");
}

#[test]
fn rule_success_font_scaled_scales_the_metrics() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 scaled 500 \\message{\\the\\fontdimen2\\a}")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "1.66666pt");
}

#[test]
fn rule_failure_font_scaled_scales_the_metrics_1() {
    // scaled 1000 is the design size.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 scaled 1000 \\message{\\the\\fontdimen2\\a}")
    else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "3.33333pt");
}

#[test]
fn rule_success_a_failed_load_leaves_the_null_font() {
    let Some(mut it) = run_with_cmr10("\\font\\a=nosuch") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let a = it
        .expander_mut()
        .lexer_mut()
        .interner_mut()
        .intern_single(u32::from(b'a'));
    assert_eq!(it.expander().eqtb().get(a), Meaning::Font(0));
    assert_eq!(it.expander().eqtb().font_count(), 1);
}

#[test]
fn rule_failure_a_failed_load_leaves_the_null_font_1() {
    // A file that is there but malformed is reported the same way, with the
    // reason saying so.
    struct Bad;
    impl FontSource for Bad {
        fn read(&mut self, _: &[u8]) -> Option<Vec<u8>> {
            Some(vec![0, 1, 2])
        }
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.set_font_source(Box::new(Bad));
    it.push_source(Box::new(BytesSource::new("test", b"\\font\\a=x".to_vec())));
    it.run();
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::FontNotLoadable { found: true, .. })
    ));
}

// ----------------------------------------------------------------
// reusing a record
// ----------------------------------------------------------------

#[test]
fn rule_success_a_font_already_loaded_is_reused() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 \\b \\showthe\\font") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    // The null font and one record for cmr10, not two.
    assert_eq!(it.expander().eqtb().font_count(), 2);
    // common_ending still runs, so the shared record answers to \b now.
    // (TeX prints a space after a control word here, as `\showthe\font`
    // does: `> \b .`.)
    assert_eq!(it.transcript(), "> \\b .\n");
}

#[test]
fn rule_failure_a_font_already_loaded_is_reused_1() {
    // A second size is not a reuse.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 at 12pt") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.expander().eqtb().font_count(), 3);
}

#[test]
fn rule_success_a_font_at_another_size_is_a_second_record() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10 at 12pt") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(font(&it, 1).size, 10 * 65_536);
    assert_eq!(font(&it, 2).size, 12 * 65_536);
    // Two records, so two sets of parameters: the space of cmr10 at 12pt is
    // larger than at 10pt.
    assert_ne!(font(&it, 1).params[1], font(&it, 2).params[1]);
}

#[test]
fn rule_failure_a_font_at_another_size_is_a_second_record_1() {
    // The same size finds the first record instead of making another.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\font\\b=cmr10") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.expander().eqtb().font_count(), 2);
}

#[test]
fn rule_success_font_is_local_to_its_group() {
    let Some(it) = run_with_cmr10("{\\font\\a=cmr10}\\show\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a=undefined.\n");
}

#[test]
fn rule_failure_font_is_local_to_its_group_1() {
    // Outside a group the identifier survives.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\show\\a") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(it.transcript(), "> \\a=select font cmr10.\n");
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
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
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
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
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
    // plain's `\pageno` is `\count0` and starts at 1 (plain.tex:1144), so
    // the group puts back 1, not the 5 the cell assigned.
    assert_eq!(it.expander().eqtb().count(0), 1);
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
            prelum_input::Token::Char(c, _) => *c,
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
    // 1 is plain's first page number, which is what `\count0` held before
    // the group.
    assert_eq!(it.expander().eqtb().count(0), 1);
    assert_eq!(font(&it, 0).hyphen_char, 1);
}

// ----------------------------------------------------------------
// \fontcharwd, \fontcharht, \fontchardp, \fontcharic
// ----------------------------------------------------------------

/// The metrics cmr10 gives a character, straight from the metric file.
fn cmr10_info(ch: u8) -> Option<prelum_font_tfm::CharInfo> {
    let bytes = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm"),
    )
    .ok()?;
    prelum_font_tfm::Tfm::parse(&bytes).ok()?.char_info(u16::from(ch))
}

#[test]
fn font_char_ht_reads_the_height_of_a_character() {
    // e-TeX reads a font identifier and a character (etex.ch:3444); the
    // height is what the TFM says, and amsmath sizes \Mathstrutbox@ from
    // exactly this under XeTeX.  \number prints scaled points.
    let Some(info) = cmr10_info(b'(') else {
        return;
    };
    let Some(it) = run_with_cmr10(r#"\font\a=cmr10 \message{\number\fontcharht\a"28}"#) else {
        return;
    };
    assert_eq!(it.transcript().trim(), info.height.to_string());
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn font_char_dp_reads_the_depth_of_a_character() {
    let Some(info) = cmr10_info(b'(') else {
        return;
    };
    let Some(it) = run_with_cmr10(r#"\font\a=cmr10 \message{\number\fontchardp\a"28}"#) else {
        return;
    };
    assert_eq!(it.transcript().trim(), info.depth.to_string());
}

#[test]
fn font_char_wd_and_ic_read_the_other_two_metrics() {
    let Some(info) = cmr10_info(b'(') else {
        return;
    };
    let Some(it) = run_with_cmr10(
        r#"\font\a=cmr10 \message{\number\fontcharwd\a"28,\number\fontcharic\a"28}"#,
    ) else {
        return;
    };
    assert_eq!(
        it.transcript().trim(),
        format!("{},{}", info.width, info.italic)
    );
}

#[test]
fn font_char_ht_is_zero_for_a_character_the_font_lacks() {
    // A code outside the font's range reads zero rather than reporting
    // (etex.ch:3450).
    let Some(it) = run_with_cmr10(r#"\font\a=cmr10 \message{\number\fontcharht\a"FF}"#) else {
        return;
    };
    assert_eq!(it.transcript().trim(), "0");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn font_char_ht_is_a_dimension() {
    // It is read at dimen level, so it is a unit and an assignment works; at
    // int level it converts to scaled points.
    let Some(info) = cmr10_info(b'(') else {
        return;
    };
    let Some(it) = run_with_cmr10(
        r#"\font\a=cmr10 \dimen0=\fontcharht\a"28 \count0=\fontcharht\a"28
           \message{\the\count0}"#,
    ) else {
        return;
    };
    assert_eq!(it.transcript().trim(), info.height.to_string());
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn font_char_iffonthchar_tests_whether_the_font_has_the_character() {
    // e-TeX's conditional (etex.ch:3444): cmr10 has `(` and no character
    // outside its range, and each test keeps the branch it names.
    // `\relax` ends the `\font` assignment's `scan_keyword("at")`, which
    // expands what follows while the name still means the null font; TeX
    // reads a `\iffontchar` there against font 0 too.
    let Some(it) = run_with_cmr10(
        r#"\font\a=cmr10 \relax%
           \iffontchar\a"28 \message{has}\else\message{lacks}\fi%
           \iffontchar\a"FF \message{has}\else\message{lacks}\fi"#,
    ) else {
        return;
    };
    assert_eq!(it.transcript().split_whitespace().collect::<Vec<_>>(), ["has", "lacks"]);
    assert_eq!(it.diagnostics().len(), 0);
}
/// Latin Modern Roman, as a native OpenType font.
const LM_ROMAN: &str = "/usr/share/texmf/fonts/opentype/public/lm/lmroman10-regular.otf";

struct LmRoman;

impl FontSource for LmRoman {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name == LM_ROMAN.as_bytes() {
            return std::fs::read(LM_ROMAN).ok();
        }
        None
    }
}

fn run_with_lm_roman(src: &str) -> Option<Interpreter> {
    if !std::path::Path::new(LM_ROMAN).exists() {
        return None;
    }
    let mut it = Interpreter::plain_with_personality(
        prelum_input::Personality::XeTeX,
        CatcodeTable::plain(),
    );
    it.capture_tokens();
    it.set_font_source(Box::new(LmRoman));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

#[test]
fn font_char_ht_takes_a_character_code_for_a_native_font() {
    // A native font's metrics are keyed by glyph id but the primitive takes a
    // character code, so the cmap runs first.  xelatex reads the same font the
    // same way: the height of "A" is positive, and asking for the glyph id the
    // cmap gives reads zero, because a glyph id is not a character.
    let Some(it) = run_with_lm_roman(
        &format!(
            r#"\font\a="[{LM_ROMAN}]" at 10pt
               \message{{\number\fontcharht\a"41|\number\fontcharht\a\XeTeXcharglyph"41}}"#
        ),
    ) else {
        return;
    };
    let text = it.transcript();
    let (height, by_glyph) = text.trim().split_once('|').expect("two numbers");
    assert!(
        height.parse::<i32>().expect("a height") > 0,
        "the height of A must be positive: {text}"
    );
    assert_eq!(by_glyph, "0", "a glyph id must not be read as a character");
}

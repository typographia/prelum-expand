//! e-TeX's parshape readers and the conditional level.
//!
//! The expected transcript is `pdftex`'s own output for the same document,
//! including the odd/even clamping rule of `\parshapedimen` past the last
//! line (etex.ch:3455).

use prelum_expand::{DiagnosticKind, FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn has(it: &Interpreter, kind: &DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

/// cmr10, read from the reference tree.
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

#[test]
fn mutoglue_reads_mu_glue_as_glue() {
    let it = run("\\muskip0=3mu \\skip0=\\mutoglue\\muskip0 \\showthe\\skip0");
    assert_eq!(it.transcript(), "> 3.0pt.\n");
    assert!(!has(&it, &DiagnosticKind::IncompatibleGlueUnits));
}

#[test]
fn gluetomu_reads_glue_as_mu_glue() {
    let it = run("\\skip0=4pt \\muskip0=\\gluetomu\\skip0 \\showthe\\muskip0");
    assert_eq!(it.transcript(), "> 4.0mu.\n");
}

#[test]
fn a_mixed_glue_unit_reports_and_keeps_the_numbers() {
    let it = run("\\skip0=4pt \\dimen0=\\gluetomu\\skip0 \\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 4.0pt.\n");
    assert!(has(&it, &DiagnosticKind::IncompatibleGlueUnits));
}

#[test]
fn parshape_readers_match_the_reference() {
    let it = run(concat!(
        "\\parshape=2 10pt 100pt 20pt 80pt ",
        "\\showthe\\parshapelength1 ",
        "\\showthe\\parshapeindent2 ",
        "\\showthe\\parshapedimen1 ",
        "\\showthe\\parshapedimen2 ",
        "\\showthe\\parshapedimen3 ",
        "\\showthe\\parshapedimen5 ",
        "\\showthe\\parshapedimen6 ",
        "\\showthe\\parshapedimen7 ",
        "\\showthe\\parshapedimen0 ",
        "\\count0=\\parshapedimen2 \\showthe\\count0",
    ));
    assert_eq!(
        it.transcript(),
        concat!(
            "> 100.0pt.\n",
            "> 20.0pt.\n",
            "> 10.0pt.\n",
            "> 100.0pt.\n",
            "> 20.0pt.\n",
            "> 20.0pt.\n",
            "> 80.0pt.\n",
            "> 20.0pt.\n",
            "> 0.0pt.\n",
            "> 6553600.\n",
        )
    );
}

#[test]
fn parshape_readers_are_zero_without_a_shape() {
    let it = run("\\parshape=0 \\showthe\\parshapedimen1 \\showthe\\parshapeindent1");
    assert_eq!(it.transcript(), "> 0.0pt.\n> 0.0pt.\n");
}

#[test]
fn currentiflevel_counts_open_conditionals() {
    let it = run(concat!(
        "\\showthe\\currentiflevel ",
        "\\iftrue \\showthe\\currentiflevel ",
        "\\ifnum1=1 \\showthe\\currentiflevel \\fi ",
        "\\showthe\\currentiflevel \\fi ",
        "\\showthe\\currentiflevel",
    ));
    assert_eq!(it.transcript(), "> 0.\n> 1.\n> 2.\n> 1.\n> 0.\n");
}

#[test]
fn font_char_codes_have_the_reference_defaults() {
    let Some(it) = run_with_cmr10(
        "\\font\\f=cmr10 \\showthe\\efcode\\f`a \\showthe\\lpcode\\f`a \\showthe\\tagcode\\f`a",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "> 1000.\n> 0.\n> 1.\n");
}

#[test]
fn font_char_codes_are_per_character_and_shared_by_the_font() {
    let Some(it) = run_with_cmr10(
        "\\font\\f=cmr10 \\lpcode\\f`a=100 \\efcode\\f`b=900 \\showthe\\lpcode\\f`a \\showthe\\efcode\\f`b \\font\\g=cmr10 \\showthe\\lpcode\\g`a",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "> 100.\n> 900.\n> 100.\n");
}

#[test]
fn a_group_does_not_restore_a_font_char_code() {
    let Some(it) = run_with_cmr10(
        "\\font\\f=cmr10 \\begingroup\\lpcode\\f`a=5\\endgroup \\showthe\\lpcode\\f`a",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "> 5.\n");
}

#[test]
fn penalty_arrays_read_like_the_reference() {
    let it = run(concat!(
        "\\clubpenalties=3 11 22 33 ",
        "\\showthe\\clubpenalties0 \\showthe\\clubpenalties1 ",
        "\\showthe\\clubpenalties3 \\showthe\\clubpenalties4 ",
        "\\showthe\\clubpenalties-1 ",
        "\\clubpenalties=0 \\showthe\\clubpenalties0 \\showthe\\clubpenalties1 ",
        "\\interlinepenalties=1 77 \\widowpenalties=2 88 99 ",
        "\\displaywidowpenalties=1 55 ",
        "\\showthe\\interlinepenalties1 \\showthe\\widowpenalties2 ",
        "\\showthe\\displaywidowpenalties1",
    ));
    assert_eq!(
        it.transcript(),
        concat!(
            "> 3.\n", "> 11.\n", "> 33.\n", "> 33.\n", "> 0.\n",
            "> 0.\n", "> 0.\n",
            "> 77.\n", "> 99.\n", "> 55.\n",
        )
    );
}

#[test]
fn a_group_restores_a_penalty_array() {
    let it = run(concat!(
        "\\clubpenalties=1 5 ",
        "\\begingroup\\clubpenalties=1 9\\endgroup ",
        "\\showthe\\clubpenalties1 ",
        "\\global\\clubpenalties=1 7 \\showthe\\clubpenalties1",
    ));
    assert_eq!(it.transcript(), "> 5.\n> 7.\n");
}

#[test]
fn showtokens_displays_a_general_text() {
    let it = run(concat!(
        "\\showtokens{a\\b c} ",
        "\\showtokens{\\def\\x{y}#1} ",
        "\\showtokens{ab}",
    ));
    assert_eq!(
        it.transcript(),
        "> a\\b c.\n> \\def \\x {y}##1.\n> ab.\n"
    );
}

#[test]
fn currentiftype_names_the_conditional_like_the_reference() {
    let it = run(concat!(
        "\\iftrue\\showthe\\currentiftype\\fi ",
        "\\iffalse\\else\\showthe\\currentiftype\\fi ",
        "\\ifnum1=1 \\showthe\\currentiftype\\fi ",
        "\\ifdim1pt>0pt \\showthe\\currentiftype\\fi ",
        "\\ifodd1 \\showthe\\currentiftype\\fi ",
        "\\ifx\\relax\\relax \\showthe\\currentiftype\\fi ",
        "\\ifdefined\\relax \\showthe\\currentiftype\\fi ",
        "\\ifcsname relax\\endcsname \\showthe\\currentiftype\\fi ",
        "\\ifcase0 \\showthe\\currentiftype\\fi ",
        "\\unless\\iftrue\\else\\showthe\\currentiftype\\fi",
    ));
    assert_eq!(
        it.transcript(),
        concat!(
            "> 15.\n", "> 16.\n", "> 3.\n", "> 4.\n", "> 5.\n",
            "> 13.\n", "> 18.\n", "> 19.\n", "> 17.\n", "> -15.\n",
        )
    );
}

#[test]
fn currentifbranch_names_the_executing_branch() {
    let it = run(concat!(
        "\\iftrue\\showthe\\currentifbranch\\fi ",
        "\\iffalse\\else\\showthe\\currentifbranch\\fi ",
        "\\ifcase0 \\showthe\\currentifbranch\\fi ",
        "\\ifcase1 \\or\\showthe\\currentifbranch\\else\\fi ",
        "\\ifcase5 \\or\\else\\showthe\\currentifbranch\\fi ",
        "\\unless\\iftrue\\else\\showthe\\currentifbranch\\fi ",
        "\\unless\\iffalse \\showthe\\currentifbranch\\fi",
    ));
    assert_eq!(
        it.transcript(),
        "> 1.\n> -1.\n> 1.\n> 1.\n> -1.\n> -1.\n> 1.\n"
    );
}

#[test]
fn absolute_comparisons_ignore_the_signs() {
    let it = run(concat!(
        "\\count0=0 \\ifpdfabsnum -3 < 4 \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfabsnum -3 > 4 \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfabsnum -3 = 3 \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfabsdim -1pt < 2pt \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfabsdim -1pt > 2pt \\count0=1\\fi \\showthe\\count0 ",
        "\\ifpdfabsnum 1=1 \\showthe\\currentiftype\\fi ",
        "\\ifpdfabsdim 1pt=1pt \\showthe\\currentiftype\\fi",
    ));
    assert_eq!(
        it.transcript(),
        "> 1.\n> 0.\n> 1.\n> 1.\n> 0.\n> 23.\n> 24.\n"
    );
}

#[test]
fn ifpdfprimitive_tests_the_meaning_under_its_own_name() {
    let it = run(concat!(
        "\\count0=0 \\ifpdfprimitive\\relax \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfprimitive\\count \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfprimitive\\tolerance \\count0=1\\fi \\showthe\\count0 ",
        "\\let\\x=\\count \\count0=0 \\ifpdfprimitive\\x \\count0=1\\fi \\showthe\\count0 ",
        "\\def\\y{} \\count0=0 \\ifpdfprimitive\\y \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfprimitive a \\count0=1\\fi \\showthe\\count0 ",
        "\\count0=0 \\ifpdfprimitive\\undefinedthing \\count0=1\\fi \\showthe\\count0",
    ));
    assert_eq!(
        it.transcript(),
        "> 1.\n> 1.\n> 1.\n> 0.\n> 0.\n> 0.\n> 0.\n"
    );
}

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn ignoreprimitiveerror_is_an_integer_parameter() {
    let it = run("\\ignoreprimitiveerror=3 \\showthe\\ignoreprimitiveerror");
    assert_eq!(it.transcript(), "> 3.\n");
}

fn has_font_error(it: &Interpreter) -> bool {
    it.diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::FontNotLoadable { .. }))
}

#[test]
fn suppressfontnotfounderror_hides_a_missing_font() {
    let quiet = run_for(
        Personality::XeTeX,
        "\\suppressfontnotfounderror=1 \\font\\x=nosuchfont \\message{after}",
    );
    assert!(!has_font_error(&quiet));
    let loud = run_for(Personality::XeTeX, "\\font\\x=nosuchfont");
    assert!(has_font_error(&loud));
}

#[test]
fn showifs_lists_the_open_conditionals() {
    let it = run(concat!(
        "\\showifs\n",
        "\\iftrue \\showifs \\ifnum1=1 \\showifs \\fi \\showifs \\fi",
    ));
    assert_eq!(
        it.transcript(),
        concat!(
            "### no active conditionals\n",
            "### level 1: \\iftrue entered on line 2\n",
            "### level 2: \\ifnum entered on line 2\n",
            "### level 1: \\iftrue entered on line 2\n",
            "### level 1: \\iftrue entered on line 2\n",
        )
    );
}

#[test]
fn showifs_names_unless_and_the_else_branch() {
    let it = run("\\unless\\iftrue\\else\\showifs\\fi");
    assert_eq!(
        it.transcript(),
        "### level 1: \\unless\\iftrue\\else entered on line 1\n"
    );
}

/// `\showgroups` (etex.ch:3490): a blank line, one
/// `### <kind> group (level N)` per open level, innermost first, then the
/// bottom level (`print_group`, etex.ch:3304, for the wording).
#[test]
fn showgroups_lists_the_open_groups() {
    let it = run("\\showgroups{\\showgroups}{\\showgroups}");
    assert_eq!(
        it.transcript(),
        concat!(
            "\n### bottom level\n",
            "\n### simple group (level 1) entered at line 1 ({)\n### bottom level\n",
            "\n### simple group (level 1) entered at line 1 ({)\n### bottom level\n",
        )
    );
}
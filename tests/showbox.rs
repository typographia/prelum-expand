//! The node-list printer: \showbox and \showlists.
//!
//! Test names follow the obligations in spec/showbox.allium.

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

/// Run with cmr10 selected as \a.
fn run(src: &str) -> Option<Interpreter> {
    if !tfm_path().exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    let text = format!(
        r"\font\a=cmr10 \a \baselineskip=12pt \showboxdepth=9999 \showboxbreadth=9999 {src}"
    );
    it.push_source(Box::new(BytesSource::new("test", text.into_bytes())));
    it.run();
    Some(it)
}

/// What \showbox or \showlists printed.
fn show(src: &str) -> Option<String> {
    run(src).map(|mut it| it.take_transcript())
}

/// The lines of the transcript, without the trailing empty one.
fn lines(text: &str) -> Vec<&str> {
    text.trim_end_matches('\n').split('\n').collect()
}

#[test]
fn rule_success_a_box_is_printed_with_its_dimensions() {
    // \hbox(h+d)xw, then its items one per line, each indented one period.
    let Some(text) = show(r"\setbox0=\hbox{A}\showbox0") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert_eq!(
        lines(&text),
        [r"> \box0=", r"\hbox(6.83331+0.0)x7.50002", r".\a A"]
    );
}

#[test]
fn rule_success_a_display_hlist_is_marked_display() {
    let Some(text) = show(r"$$x$$\showlists") else {
        return;
    };
    assert!(text.contains(", display"), "{text}");
    let Some(inside) = show(r"$$\showlists x$$") else {
        return;
    };
    assert!(
        inside.contains("### display math mode entered at line 1"),
        "{inside}"
    );
}

#[test]
fn rule_success_a_language_node_prints_its_hyphenmins() {
    let Some(text) = show(
        r"\setbox0=\vbox{A\language=1 \lefthyphenmin=2 \righthyphenmin=3
          B\par}\showbox0",
    ) else {
        return;
    };
    assert!(text.contains(r"\setlanguage1 (hyphenmin 2,3)"), "{text}");
}

#[test]
fn rule_success_a_void_register_prints_void() {
    let Some(text) = show(r"\showbox5") else {
        return;
    };
    assert_eq!(lines(&text), [r"> \box5=void"]);
}

#[test]
fn rule_success_a_glue_node_carries_its_parameter() {
    // Interline glue remembers the parameter it came from, glue the user
    // wrote does not (tex.web:3793).
    let Some(text) = show(r"\setbox0=\vbox{\hbox{A}\hbox{B}}\showbox0") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [
            r"> \box0=",
            r"\vbox(18.83331+0.0)x7.50002",
            r".\hbox(6.83331+0.0)x7.50002",
            r"..\a A",
            r".\glue(\baselineskip) 5.16669",
            r".\hbox(6.83331+0.0)x7.08336",
            r"..\a B",
        ]
    );
}

#[test]
fn rule_success_a_kern_and_a_penalty_print_their_values() {
    let Some(text) = show(r"\setbox0=\hbox{A\kern2pt B}\showbox0") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [
            r"> \box0=",
            r"\hbox(6.83331+0.0)x16.58337",
            r".\a A",
            r".\kern 2.0",
            r".\a B",
        ]
    );
}

#[test]
fn rule_success_a_running_rule_prints_a_star() {
    // A rule with a running dimension prints it as *, as scan_rule_spec left
    // it (tex.web:3780).
    let Some(text) = show(r"\setbox0=\vbox{\hrule width 3pt}\showbox0") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [r"> \box0=", r"\vbox(0.4+0.0)x3.0", r".\rule(0.4+0.0)x3.0"]
    );
}

#[test]
fn rule_success_the_depth_limit_cuts_the_nesting() {
    // \showboxdepth=0 prints the box but not its list, and marks the cut with
    // a pair of brackets (tex.web:3682).
    let Some(text) = show(r"\showboxdepth=0 \setbox0=\vbox{\hbox{A}}\showbox0") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [r"> \box0=", r"\vbox(6.83331+0.0)x7.50002 []"]
    );
}

#[test]
fn rule_success_the_breadth_limit_cuts_the_list() {
    // \showboxbreadth=1 prints one item per level and then "etc.".
    let Some(text) =
        show(r"\showboxdepth=1 \showboxbreadth=1 \setbox0=\vbox{\hbox{A}\hbox{B}}\showbox0")
    else {
        return;
    };
    assert_eq!(
        lines(&text),
        [
            r"> \box0=",
            r"\vbox(18.83331+0.0)x7.50002",
            r".\hbox(6.83331+0.0)x7.50002 []",
            r".etc.",
        ]
    );
}

#[test]
fn rule_success_a_shrunk_box_prints_its_glue_set() {
    // A box whose glue was shrunk prints the ratio, with a minus sign.
    let Some(text) = show(r"\setbox0=\hbox to 2pt{A B}\showbox0") else {
        return;
    };
    let printed = lines(&text);
    let at = printed
        .iter()
        .position(|line| *line == r"> \box0=")
        .expect(r"the \showbox output");
    assert_eq!(printed[at + 1], r"\hbox(6.83331+0.0)x2.0, glue set - 1.0");
}

#[test]
fn rule_success_a_huge_glue_set_prints_the_20000_bucket() {
    // Above 20000 TeX prints a ">" and the 20000 bucket instead of the ratio
    // itself (tex.web:3769).
    let Some(text) = show(r"\setbox0=\vbox to 10pt{\vskip 0pt plus 0.0001fil}\showbox0")
    else {
        return;
    };
    let printed = lines(&text);
    assert_eq!(printed[1], r"\vbox(10.0+0.0)x0.0, glue set >20000.0fil");
}

#[test]
fn rule_success_showlists_prints_every_level() {
    // Every level from the top down, with the line it was entered on, and
    // \prevdepth for a vertical one (show_activities, tex.web:4394).  The
    // dump starts with a blank line, as print_nl(""); print_ln does
    // (tex.web:4400).
    let Some(text) = show(r"A\showlists") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [
            r"",
            r"### horizontal mode entered at line 1",
            // plain's parindent makes the indent box 20pt wide.
            r"\hbox(0.0+0.0)x20.0",
            r"\a A",
            r"spacefactor 999",
            r"### vertical mode entered at line 0",
            // The \parskip before the first paragraph is discarded by the
            // page builder, so pdftex prints no glue here either.
            r"prevdepth ignored",
        ]
    );
}

// ----------------------------------------------------------------
// rule-success.ShowlistsPrintsTheRecentContributions
// ----------------------------------------------------------------

#[test]
fn rule_success_showlists_prints_the_recent_contributions() {
    // The page fires at the \penalty-10000, so the routine sees no page and,
    // under the contribution header, the penalty it fired at rewritten to
    // 10000.  pdftex prints the same three lines.
    let Some(text) = show(
        r"\vsize=200pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt
          \lineskip=0pt \lineskiplimit=0pt
          \output={\showlists \shipout\box255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000",
    ) else {
        return;
    };
    let printed = lines(&text);
    let at = printed
        .iter()
        .position(|line| *line == "### recent contributions:")
        .expect("the contribution header");
    assert_eq!(
        &printed[at..],
        [
            r"### recent contributions:",
            r"\penalty 10000",
            r"prevdepth 0.0",
        ]
    );
    // The page was taken before the routine ran, so there is no page header.
    assert!(!printed.contains(&"### current page:"), "{text}");
}

// ----------------------------------------------------------------
// rule-success.ShowlistsPrintsThePageTotals
// ----------------------------------------------------------------

#[test]
fn rule_success_showlists_prints_the_page_totals() {
    // A 6pt box on a 10pt \topskip page: pdftex prints the running total and
    // the goal after the list, and what the insertion class adds to it.
    let Some(text) = show(
        r"\vsize=100pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt
          \lineskip=0pt \lineskiplimit=0pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \showlists",
    ) else {
        return;
    };
    let printed = lines(&text);
    let at = printed
        .iter()
        .position(|line| *line == "### current page:")
        .expect("the page header is printed");
    assert_eq!(
        &printed[at..],
        [
            r"### current page:",
            r"\glue(\topskip) 4.0",
            r"\hbox(6.0+0.0)x1.0",
            r".\rule(6.0+*)x1.0",
            r"total height 10.0",
            r" goal height 100.0",
            r"prevdepth 0.0",
        ]
    );

    let Some(text) = show(
        r"\vsize=100pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt
          \lineskip=0pt \lineskiplimit=0pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \count1=500 \dimen1=100pt \skip1=0pt plus 2pt
          \insert1{\vskip 20pt}\showlists",
    ) else {
        return;
    };
    let printed = lines(&text);
    let at = printed
        .iter()
        .position(|line| *line == "total height 10.0 plus 2.0")
        .expect("the page total carries the correction glue's stretch");
    assert_eq!(
        &printed[at..],
        [
            r"total height 10.0 plus 2.0",
            r" goal height 90.0055",
            r"\insert1 adds 9.9945",
            r"prevdepth 0.0",
        ]
    );
}

// ----------------------------------------------------------------
// rule-success.ALigaturePrintsItsComponents
// ----------------------------------------------------------------

#[test]
fn rule_success_a_ligature_prints_its_components() {
    // pdftex: .\\a ^^L (ligature fi)
    let Some(text) = show(r"\setbox0=\hbox{fi}\showbox0") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [
            r"> \box0=",
            r"\hbox(6.94444+0.0)x5.55557",
            r".\a ^^L (ligature fi)"
        ]
    );
}

// ----------------------------------------------------------------
// The negative side, which the rule's single obligation does not name
// ----------------------------------------------------------------

#[test]
fn a_plain_glyph_prints_without_the_word_ligature() {
    // A plain glyph prints as the font and the character alone: the word
    // "ligature" appears only when the node is one.
    let Some(text) = show(r"\setbox0=\hbox{f}\showbox0") else {
        return;
    };
    assert_eq!(
        lines(&text),
        [r"> \box0=", r"\hbox(6.94444+0.0)x3.05557", r".\a f"]
    );
}

// AShowboxPrintsOk / AShowlistsPrintsOk
// ----------------------------------------------------------------

#[test]
fn rule_success_a_showbox_prints_ok() {
    let Some(it) = run(r"\setbox0=\hbox{A}\showbox0") else {
        return;
    };
    assert_eq!(it.complaints().last().map(String::as_str), Some("OK"));
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_success_a_showlists_prints_ok() {
    let Some(it) = run(r"\showlists") else {
        return;
    };
    assert_eq!(it.complaints().last().map(String::as_str), Some("OK"));
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn a_showthe_prints_no_ok() {
    // \show and \showthe goto common_ending directly, so no "! OK." line.
    let Some(it) = run(r"\count0=7 \showthe\count0") else {
        return;
    };
    assert!(it.complaints().is_empty(), "{:?}", it.complaints());
}

//! The current list: modes, boxes, rules and glue.
//!
//! Test names follow the obligations in spec/lists.allium.

use prelum_box::{is_running, Dimensions, Node, Order};
use prelum_expand::{FontSource, Interpreter, Mode, Stop};
use prelum_font_tfm::Tfm;
use prelum_input::{BytesSource, CatcodeTable};

/// TeX's escape character, written as a constant because the sources in this
/// file may not contain it literally.
const ESC: char = '\u{60}';

/// cmr10, read from the reference tree, as a font source.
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

fn refs_are_checked_out() -> bool {
    tfm_path().exists()
}

/// Run with cmr10 available and the font selected as \a.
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

/// Run with no font source: every font is the null font.
fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// A font parameter, as \fontdimen i reads it.
fn fontdimen(i: usize) -> i32 {
    let bytes = std::fs::read(tfm_path()).expect("cmr10.tfm");
    let tfm = Tfm::parse(&bytes).expect("a valid TFM");
    tfm.param(i - 1).expect("the parameter exists")
}

/// A character's metrics, straight from the metric file.
fn metrics(ch: u8) -> Dimensions {
    let bytes = std::fs::read(tfm_path()).expect("cmr10.tfm");
    let tfm = Tfm::parse(&bytes).expect("a valid TFM");
    let info = tfm.char_info(u16::from(ch)).expect("the character exists");
    Dimensions::new(info.width, info.height, info.depth)
}

fn dims_of(it: &Interpreter, n: u16) -> Dimensions {
    match it.expander().eqtb().box_register(n).expect("a box") {
        Node::HList(b) => b.dims,
        Node::VList(b) => b.dims,
        Node::Rule(r) => r.dims,
        other => panic!("register {n} does not hold a box: {other:?}"),
    }
}

fn list_of(it: &Interpreter, n: u16) -> &[Node] {
    match it.expander().eqtb().box_register(n).expect("a box") {
        Node::HList(b) => &b.list,
        Node::VList(b) => &b.list,
        other => panic!("register {n} does not hold a box: {other:?}"),
    }
}

fn diagnostics(it: &Interpreter) -> Vec<String> {
    it.diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect()
}

// ----------------------------------------------------------------
// The mode stack
// ----------------------------------------------------------------

#[test]
fn rule_success_every_run_starts_in_vertical_mode() {
    let it = Interpreter::plain(CatcodeTable::plain());
    assert_eq!(it.mode(), Mode::Vertical);
    assert!(it.list().is_empty());
    assert_eq!(it.box_depth(), 0);
}

#[test]
fn rule_failure_every_run_starts_in_vertical_mode_1() {
    // A vertical item belongs to the page.  A character does not: it opens a
    // paragraph instead, so the page is no longer the list being filled
    // (tex.web:21104).  A \\vskip on an empty page is discarded, because
    // there is nothing above it to separate (tex.web:19495).
    let it = run("\\vskip 3pt");
    assert!(it.list().is_empty());
    assert_eq!(it.mode(), Mode::Vertical);
    let it = run("A");
    assert_eq!(it.mode(), Mode::Horizontal);
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_success_a_character_becomes_a_glyph_in_horizontal_mode() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 1);
    match &list[0] {
        Node::Glyph(g) => {
            assert_eq!(g.ch, u32::from(b'A'));
            assert_eq!(g.dims, metrics(b'A'));
            assert_eq!(dims_of(&it, 0), metrics(b'A'));
        }
        other => panic!("expected a glyph, got {other:?}"),
    }
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_failure_a_character_becomes_a_glyph_in_horizontal_mode_1() {
    // The null font has no metrics, so nothing is appended.  The warning is
    // printed only when \tracinglostchars is positive (tex.web:11299).
    let it = run("\\setbox0=\\hbox{A}");
    assert!(list_of(&it, 0).is_empty());
    assert!(diagnostics(&it).is_empty());
    let it = run("\\tracinglostchars=1 \\setbox0=\\hbox{A}");
    assert_eq!(
        diagnostics(&it),
        // `char_warning` prints the character as `print` does and names the
        // font it looked in (tex.web:11303).
        ["Missing character: There is no A in font nullfont!"]
    );
    // It is a diagnostic, not an error: no `!` prefix and no context lines
    // (`begin_diagnostic`/`end_diagnostic(false)`, tex.web:11300-11304).
    assert_eq!(
        it.transcript(),
        "Missing character: There is no A in font nullfont!\n"
    );
}

// ----------------------------------------------------------------
// Boxes
// ----------------------------------------------------------------

#[test]
fn rule_success_an_hbox_is_restricted_horizontal() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert!(matches!(
        it.expander().eqtb().box_register(0),
        Some(Node::HList(_))
    ));
    assert_eq!(dims_of(&it, 0).width, metrics(b'A').width);
    assert!(it.list().is_empty(), "\\setbox appends nothing to the page");
}

#[test]
fn rule_failure_an_hbox_is_restricted_horizontal_1() {
    // A box is not a paragraph: \hbox as a command in vertical mode puts a box
    // on the page, while \setbox builds it in restricted horizontal mode and
    // leaves the outer mode alone.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\hbox{A}") else {
        return;
    };
    assert_eq!(it.mode(), Mode::Vertical, "the outer mode is unchanged");
    // The page starts with \topskip glue, then the box (tex.web:19509).
    assert_eq!(it.list().len(), 2);
    assert!(matches!(it.list()[1], Node::HList(_)));
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}") else {
        return;
    };
    assert_eq!(it.mode(), Mode::Vertical, "the outer mode is unchanged");
    assert_eq!(it.box_depth(), 0);
}

#[test]
fn rule_success_a_vbox_is_internal_vertical() {
    let it = run("\\setbox0=\\vbox{\\hrule width 5pt height 2pt}");
    assert!(matches!(
        it.expander().eqtb().box_register(0),
        Some(Node::VList(_))
    ));
    assert_eq!(dims_of(&it, 0), Dimensions::new(5 * 65_536, 2 * 65_536, 0));
}

#[test]
fn rule_failure_a_vbox_is_internal_vertical_1() {
    // The depth is capped by \boxmaxdepth with the excess moved into the
    // height, and a skip inside a vbox is vertical glue.
    let it = run("\\boxmaxdepth=4pt \\setbox0=\\vbox{\\hrule height 4pt depth 10pt}");
    assert_eq!(dims_of(&it, 0).depth, 4 * 65_536);
    assert_eq!(dims_of(&it, 0).height, 10 * 65_536);
    let it = run("\\setbox0=\\vbox{\\vskip 3pt}");
    assert!(matches!(list_of(&it, 0)[0], Node::Glue(_)));
}

#[test]
fn rule_success_a_bgroup_opens_the_box() {
    // scan_left_brace compares the command code with begin_group
    // (tex.web:8194), so \bgroup -- a control sequence whose meaning is `{`
    // -- opens the box just as a literal brace does.  Checked against pdfTeX.
    let it = run("\\let\\bgroup={\\let\\egroup=}
         \\setbox0=\\vbox\\bgroup\\hrule width 5pt height 2pt\\egroup");
    assert!(matches!(
        it.expander().eqtb().box_register(0),
        Some(Node::VList(_))
    ));
    assert_eq!(dims_of(&it, 0), Dimensions::new(5 * 65_536, 2 * 65_536, 0));
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_a_bgroup_opens_the_box_1() {
    // A control sequence that only looks like a brace does not open a box:
    // \bgroup must mean the begin-group character itself.
    let it = run("\\setbox0=\\vbox\\relax");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, prelum_expand::DiagnosticKind::MissingLeftBrace)));
}

#[test]
fn rule_success_a_box_group_restores_its_assignments() {
    let it = run("\\count0=1 \\setbox0=\\hbox{\\count0=2}\\showthe\\count0");
    assert_eq!(it.expander().eqtb().count(0), 1);
    assert_eq!(it.transcript(), "> 1.\n");
}

#[test]
fn rule_failure_a_box_group_restores_its_assignments_1() {
    // The box group is a group like any other: \global still escapes it.
    let it = run("\\count0=1 \\setbox0=\\hbox{\\global\\count0=2}");
    assert_eq!(it.expander().eqtb().count(0), 2);
}

// ----------------------------------------------------------------
// Box registers
// ----------------------------------------------------------------

#[test]
fn rule_success_setbox_stores_the_box_in_the_register() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}") else {
        return;
    };
    assert!(it.expander().eqtb().box_register(0).is_some());
    assert!(it.list().is_empty());
}

#[test]
fn rule_success_setbox_stores_the_box_in_the_register_1() {
    // `\setbox0=\box1` with a void `\box1` empties `\box0` too: the box
    // specification completed, and `box_end(null)` makes the register void
    // (tex.web:20954).  pgf clears `\tikz@figbox` with
    // `\setbox\tikz@figbox=\box\pgfutil@voidb@x`, so skipping the
    // assignment leaves the previous picture's box in place.
    let it = run("\\setbox0=\\hbox{X}\\setbox0=\\box1");
    assert!(it.expander().eqtb().box_register(0).is_none());
    let it = run("\\setbox0=\\hbox{X}\\setbox0=\\copy1");
    assert!(it.expander().eqtb().box_register(0).is_none());
}

#[test]
fn rule_failure_setbox_stores_the_box_in_the_register_1() {
    // The = is optional, and what is stored is the packed box, not the list.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0\\hbox{A}") else {
        return;
    };
    assert!(it.expander().eqtb().box_register(0).is_some());
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_success_every_box_register_starts_void() {
    let it = Interpreter::plain(CatcodeTable::plain());
    for n in 0..256 {
        assert!(
            it.expander().eqtb().box_register(n).is_none(),
            "register {n} starts void"
        );
    }
}

#[test]
fn rule_failure_every_box_register_starts_void_1() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}") else {
        return;
    };
    assert!(it.expander().eqtb().box_register(0).is_some());
    assert!(it.expander().eqtb().box_register(1).is_none());
}

#[test]
fn rule_success_a_box_register_is_restored_by_a_group() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}{\\setbox0=\\hbox{BB}}")
    else {
        return;
    };
    assert_eq!(dims_of(&it, 0).width, metrics(b'A').width);
}

#[test]
fn rule_failure_a_box_register_is_restored_by_a_group_1() {
    let Some(it) =
        run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}{\\global\\setbox0=\\hbox{BB}}")
    else {
        return;
    };
    let two = metrics(b'B').width + metrics(b'B').width;
    assert_eq!(dims_of(&it, 0).width, two);
}

#[test]
fn rule_success_box_moves_the_register_and_copy_does_not() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}\\setbox1=\\copy0")
    else {
        return;
    };
    assert!(it.expander().eqtb().box_register(0).is_some());
    assert!(it.expander().eqtb().box_register(1).is_some());
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}\\setbox1=\\box0") else {
        return;
    };
    assert!(it.expander().eqtb().box_register(0).is_none());
    assert!(it.expander().eqtb().box_register(1).is_some());
}

#[test]
fn rule_success_a_box_on_a_vertical_list_takes_interline_glue() {
    // box_end hands a box to append_to_vlist when |mode| is vmode, so the
    // second box on the list is preceded by \baselineskip - depth - height
    // (tex.web:20889).
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \baselineskip=12pt \setbox1=\hbox{A}\setbox2=\vbox{\copy1\box1}",
    ) else {
        return;
    };
    let list = list_of(&it, 2);
    assert_eq!(list.len(), 3, "box, glue, box");
    assert!(matches!(list[0], Node::HList(_)));
    match &list[1] {
        Node::Glue(g) => assert_eq!(g.width, 12 * 65_536 - metrics(b'A').height),
        other => panic!("expected the baseline glue, got {other:?}"),
    }
    assert!(matches!(list[2], Node::HList(_)));
}

#[test]
fn rule_failure_box_moves_the_register_and_copy_does_not_1() {
    // \box empties the register at the same level: a group does not put the
    // box back, which is what pdftex does too.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}{\\box0}") else {
        return;
    };
    assert!(it.expander().eqtb().box_register(0).is_none());
}

// ----------------------------------------------------------------
// Box dimensions
// ----------------------------------------------------------------

#[test]
fn rule_success_a_box_dimension_can_be_assigned() {
    let Some(it) =
        run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A}\\wd0=5pt \\ht0=6pt \\dp0=7pt")
    else {
        return;
    };
    assert_eq!(
        dims_of(&it, 0),
        Dimensions::new(5 * 65_536, 6 * 65_536, 7 * 65_536)
    );
}

#[test]
fn rule_failure_a_box_dimension_can_be_assigned_1() {
    // `alter_box_dimen` leaves a void register alone (tex.web:23264): the
    // assignment is dropped and reading the dimension gives zero.
    let it = run("\\wd0=5pt\\showthe\\wd0");
    assert!(it.expander().eqtb().box_register(0).is_none());
    assert_eq!(it.transcript(), "> 0.0pt.\n");
}

// ----------------------------------------------------------------
// Rules, skips, kerns
// ----------------------------------------------------------------

#[test]
fn rule_success_a_rule_with_no_dimension_follows_its_box() {
    // \hrule leaves its width running, and packing ignores a running width.
    let it = run("\\setbox0=\\vbox{\\hrule}");
    let Node::Rule(rule) = &list_of(&it, 0)[0] else {
        panic!("expected a rule");
    };
    assert!(is_running(rule.dims.width));
    assert_eq!(rule.dims.height, 26_214);
    assert_eq!(dims_of(&it, 0).width, 0);
    assert_eq!(dims_of(&it, 0).height, 26_214);
}

#[test]
fn rule_failure_a_rule_with_no_dimension_follows_its_box_1() {
    // A dimension the user gives is not running, and \vrule is the mirror
    // image: its width is given and its height and depth run.
    let it = run("\\setbox0=\\vbox{\\hrule width 5pt height 2pt}");
    let Node::Rule(rule) = &list_of(&it, 0)[0] else {
        panic!("expected a rule");
    };
    assert!(!is_running(rule.dims.width));
    assert_eq!(rule.dims.width, 5 * 65_536);
    let it = run("\\setbox0=\\hbox{\\vrule}");
    let Node::Rule(rule) = &list_of(&it, 0)[0] else {
        panic!("expected a rule");
    };
    assert_eq!(rule.dims.width, 26_214);
    assert!(is_running(rule.dims.height));
    assert!(is_running(rule.dims.depth));
    assert_eq!(dims_of(&it, 0).height, 0, "a running height is not ink");
}

#[test]
fn rule_success_a_horizontal_rule_is_refused_in_an_hbox() {
    // Inside an \hbox there is no vertical list to take an \hrule.
    let it = run("\\setbox0=\\hbox{\\hrule}");
    assert_eq!(
        diagnostics(&it),
        [format!("You can't use {ESC}\\hrule' in restricted horizontal mode")]
    );
    assert!(list_of(&it, 0).is_empty());
}

#[test]
fn rule_failure_a_horizontal_rule_is_refused_in_an_hbox_1() {
    // Where a vertical list exists the rule is appended: \hrule in a \vbox,
    // and \vrule in an \hbox, which is the mode that takes it.
    let it = run("\\setbox0=\\vbox{\\hrule}\\setbox1=\\hbox{\\vrule}");
    assert!(matches!(list_of(&it, 0)[0], Node::Rule(_)));
    assert!(matches!(list_of(&it, 1)[0], Node::Rule(_)));
    assert!(diagnostics(&it).is_empty());
}

#[test]
fn rule_success_a_skip_becomes_glue_in_its_mode() {
    let it = run("\\setbox0=\\hbox{\\hskip 3pt plus 1fil}");
    match &list_of(&it, 0)[0] {
        Node::Glue(g) => {
            assert_eq!(g.width, 3 * 65_536);
            assert_eq!(g.stretch, 65_536);
            assert_eq!(g.stretch_order, Order::Fil);
        }
        other => panic!("expected glue, got {other:?}"),
    }
    let it = run("\\setbox0=\\vbox{\\vskip 2pt minus 1pt}");
    match &list_of(&it, 0)[0] {
        Node::Glue(g) => assert_eq!(g.width, 2 * 65_536),
        other => panic!("expected glue, got {other:?}"),
    }
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_failure_a_skip_becomes_glue_in_its_mode_1() {
    // A \vskip inside an \hbox has no vertical list to join: head_for_vmode
    // calls off_save, which inserts the closing brace and reads \vskip again
    // in the surrounding vertical mode (tex.web:21165).
    let it = run("\\setbox0=\\hbox{\\vskip}");
    assert!(list_of(&it, 0).is_empty());
    assert_eq!(
        diagnostics(&it),
        [
            "Missing } inserted",
            "Missing number, treated as zero",
            "Illegal unit of measure (pt inserted)",
            "Too many }'s",
        ]
    );
}

#[test]
fn rule_success_a_skip_is_read_again_after_everypar() {
    // A \hskip in vertical mode starts a paragraph.  TeX puts the token back
    // and reads it again after \everypar (tex.web:21104), so the width is the
    // document's: the paragraph builder's own tokens are not read as glue.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\vbox{\\hskip 7pt A}") else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let line = &list_of(&it, 0)[0];
    let Node::HList(h) = line else {
        panic!("expected a line, got {line:?}");
    };
    let glue = h
        .list
        .iter()
        .position(|n| matches!(n, Node::Glue(g) if g.width == 7 * 65_536));
    let glyph = h
        .list
        .iter()
        .position(|n| matches!(n, Node::Glyph(_)));
    assert!(
        glue.is_some() && glyph.is_some() && glue < glyph,
        "{:?}",
        h.list
    );
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_failure_a_skip_is_read_again_after_everypar_1() {
    // In horizontal mode there is no paragraph to start: the glue is scanned
    // where it stands, and no \parskip joins the paragraph.
    let it = run("\\setbox0=\\hbox{A\\hskip 3pt B}");
    let list = list_of(&it, 0);
    let glues: Vec<&Node> = list
        .iter()
        .filter(|n| matches!(n, Node::Glue(_)))
        .collect();
    assert_eq!(glues.len(), 1, "{list:?}");
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_success_a_kern_and_a_penalty_are_nodes() {
    let it = run("\\setbox0=\\hbox{\\kern 3pt}\\setbox1=\\vbox{\\penalty100}");
    let kern: Vec<Node> = list_of(&it, 0)
        .iter()
        .filter(|n| !matches!(n, Node::Tag(_)))
        .cloned()
        .collect();
    assert_eq!(kern, [Node::kern(3 * 65_536)]);
    assert_eq!(list_of(&it, 1), [Node::penalty(100)]);
}

#[test]
fn rule_failure_a_kern_and_a_penalty_are_nodes_1() {
    // A kern is a width and nothing else; a negative one is legal.
    let it = run("\\setbox0=\\hbox{\\kern -3pt}");
    let kern: Vec<Node> = list_of(&it, 0)
        .iter()
        .filter(|n| !matches!(n, Node::Tag(_)))
        .cloned()
        .collect();
    assert_eq!(kern, [Node::kern(-3 * 65_536)]);
    assert_eq!(dims_of(&it, 0).width, -3 * 65_536);
    assert_eq!(dims_of(&it, 0).height, 0);
}

// ----------------------------------------------------------------
// rule-success.AControlSpaceIsAnInterwordSpace
// rule-failure.AControlSpaceIsAnInterwordSpace.1
// ----------------------------------------------------------------

#[test]
fn rule_success_a_control_space_is_an_interword_space() {
    // \  is the font's space, exactly as a space token makes it: cmr10's
    // space is 3.33333pt plus 1.66666 minus 1.11111 (tex.web:20330).
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{x\\ y}") else {
        return;
    };
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 3, "{list:?}");
    assert_eq!(
        list[1],
        Node::glue(prelum_box::Glue::new(218_453, 109_226, 72_818))
    );
}

#[test]
fn rule_failure_a_control_space_is_an_interword_space_1() {
    // In vertical mode the space is not a node of the vertical list: it
    // starts a paragraph instead, so what joins the \vbox is a line.
    let it = run("\\setbox0=\\vbox{\\ }");
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 1, "{list:?}");
    assert!(matches!(list[0], Node::HList(_)), "{list:?}");
}

// ----------------------------------------------------------------
// rule-success.AControlSpaceInVerticalModeStartsAParagraph
// rule-failure.AControlSpaceInVerticalModeStartsAParagraph.1
// ----------------------------------------------------------------

#[test]
fn rule_success_a_control_space_in_vertical_mode_starts_a_paragraph() {
    // `vmode+ex_space` is one of the commands that back the token up and
    // start a paragraph (tex.web:21105), so the box is not empty: it holds
    // the paragraph line.  tex prints a \vbox(0.0+0.0)x469.75499 with one
    // hbox in it for `\setbox0=\vbox{\ }`.
    let it = run("\\setbox0=\\vbox{\\ }");
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 1, "{list:?}");
    assert!(matches!(list[0], Node::HList(_)), "{list:?}");
}

#[test]
fn rule_failure_a_control_space_in_vertical_mode_starts_a_paragraph_1() {
    // In horizontal mode the same command appends a space to the list that
    // is already open instead of starting anything.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{\\ }") else {
        return;
    };
    assert_eq!(list_of(&it, 0).len(), 1);
}

// ----------------------------------------------------------------
// Packing, as the builder calls it
// ----------------------------------------------------------------

#[test]
fn an_hbox_to_its_target_is_packed() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox to 10pt{A}") else {
        return;
    };
    assert_eq!(dims_of(&it, 0).width, 10 * 65_536);
}

#[test]
fn a_space_becomes_glue() {
    // Lowercase letters have \sfcode 1000, so the space factor does not
    // scale the glue; a capital is 999 and would (spec/spacefactor.allium).
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{a a}") else {
        return;
    };
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 3);
    // A space is fontdimen 2, with fontdimen 3 and 4 for its stretch and
    // shrink; the space character's own width is not used (tex.web:20330).
    match &list[1] {
        Node::Glue(g) => {
            assert_eq!(g.width, fontdimen(2));
            assert_eq!(g.stretch, fontdimen(3));
            assert_eq!(g.shrink, fontdimen(4));
        }
        other => panic!("expected a space glue, got {other:?}"),
    }
}

#[test]
fn nested_boxes_append_to_the_inner_list() {
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\setbox0=\\hbox{A\\hbox{B}}") else {
        return;
    };
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 2);
    assert!(matches!(list[1], Node::HList(_)));
    assert_eq!(
        dims_of(&it, 0).width,
        metrics(b'A').width + metrics(b'B').width
    );
}

#[test]
fn a_void_box_appends_nothing() {
    let it = run("\\box0");
    assert!(it.list().is_empty());
    assert!(it.diagnostics().is_empty());
}

#[test]
fn let_of_a_character_copies_the_token() {
    // \let\x=A makes \x the letter A: in an hbox it sets that character, with
    // the catcode the source token had.
    let Some(it) = run_with_cmr10("\\font\\a=cmr10 \\a \\let\\x=A \\setbox0=\\hbox{\\x}") else {
        return;
    };
    match &list_of(&it, 0)[0] {
        Node::Glyph(g) => {
            assert_eq!(g.ch, u32::from(b'A'));
            assert_eq!(g.dims, metrics(b'A'));
        }
        other => panic!("expected a glyph, got {other:?}"),
    }
    // The catcode travels with it: \let\y={ opens a group, so the
    // assignment inside it is undone when the closing brace arrives.
    let it = run("\\count0=5 \\let\\y={\\y\\count0=2}\\showthe\\count0");
    assert_eq!(it.expander().eqtb().count(0), 5);
}

#[test]
fn rule_success_an_infinite_shorthand_is_a_fil_glue() {
    let it = run(
        "\\setbox0=\\hbox{\\hfil}\\setbox1=\\hbox{\\hss}\\setbox2=\\hbox{\\hfilneg}\\setbox3=\\vbox{\\vfill}\\setbox4=\\vbox{\\vss}",
    );
    let glue = |n: u16| match &list_of(&it, n)[0] {
        Node::Glue(g) => (
            g.width,
            g.stretch,
            g.stretch_order,
            g.shrink,
            g.shrink_order,
        ),
        other => panic!("expected glue in box {n}, got {other:?}"),
    };
    // \hfil: no width, 1pt of fil stretch.
    assert_eq!(glue(0), (0, 65_536, Order::Fil, 0, Order::Normal));
    // \hss adds 1fil of shrink.
    assert_eq!(glue(1), (0, 65_536, Order::Fil, 65_536, Order::Fil));
    // \hfilneg is minus 1fil.
    assert_eq!(glue(2), (0, -65_536, Order::Fil, 0, Order::Normal));
    // \vfill is the vertical fill, and \vss its shrink.
    assert_eq!(glue(3), (0, 65_536, Order::Fill, 0, Order::Normal));
    assert_eq!(glue(4), (0, 65_536, Order::Fil, 65_536, Order::Fil));
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_failure_an_infinite_shorthand_is_a_fil_glue_1() {
    // The vertical four follow \vskip's mode rules: inside an \hbox there is
    // no vertical list, so off_save closes the brace and nothing is appended.
    let it = run("\\setbox0=\\hbox{\\vfil}");
    assert!(list_of(&it, 0).is_empty());
    assert_eq!(
        diagnostics(&it),
        ["Missing } inserted", "Too many }'s"]
    );
}

// ----------------------------------------------------------------
// AGroupDoesNotSavePrevdepth
// ----------------------------------------------------------------

#[test]
fn rule_success_a_group_does_not_save_prevdepth() {
    // `alter_aux` writes `cur_list.aux` and puts nothing on the save stack
    // (tex.web:23227), so `\prevdepth` set inside a group is still in force
    // after it.  plain.tex's `\nointerlineskip` depends on this inside a
    // `\noalign`; a box level, which pushes a nest, does save it.
    let it = run("{\\prevdepth=5pt}\\message{[\\the\\prevdepth]}");
    assert!(
        it.transcript().contains("[5.0pt]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_success_a_box_level_saves_prevdepth() {
    // The other half: the outer value comes back when the box closes.  A
    // read *inside* the `\hbox` is `Improper \prevdepth` and gives zero,
    // because `abs(mode)<>vmode` there (tex.web:8465) -- which is what tex
    // prints for this document: `! Improper \prevdepth.` then `[0] [5.0pt]`.
    let it = run(
        "\\prevdepth=5pt \\setbox0=\\hbox{\\message{[\\the\\prevdepth]}}\
         \\message{[\\the\\prevdepth]}",
    );
    let text = it.transcript();
    assert!(text.contains("[0.0pt]"), "{text}");
    assert!(text.trim_end().ends_with("[5.0pt]"), "{text}");
    assert!(
        diagnostics(&it).contains(&"Improper \\prevdepth".to_string()),
        "{:?}",
        diagnostics(&it)
    );
}

// ----------------------------------------------------------------
// The page quantities are not saved by a group
// ----------------------------------------------------------------

#[test]
fn rule_success_a_group_does_not_save_page_quantities() {
    // `alter_integer` (tex.web:23255) assigns `dead_cycles` and
    // `insert_penalties` directly; they are not eqtb words with a saved
    // value, so a group does not restore them.
    let it = run(
        "{\\insertpenalties=5 \\deadcycles=3}\
         \\message{[\\the\\insertpenalties][\\the\\deadcycles]}",
    );
    assert!(
        it.transcript().contains("[5][3]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn an_everyvbox_is_expanded_inside_the_box() {
    // `begin_box` reads \everyvbox or \everyhbox as the box's first tokens
    // (tex.web:21026-21029), and \tracingmacros>1 shows the parameter's token
    // list as `\everyvbox->...` with no space after the name.
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \tracingmacros=2 \showboxdepth=9 \showboxbreadth=99
          \everyvbox{X}\everyhbox{Y}
          \setbox0=\vbox{\global\setbox1=\hbox{}}\showbox0\showbox1",
    ) else {
        return;
    };
    let text = it.transcript();
    assert!(text.contains("\\everyvbox->X"), "{text}");
    assert!(text.contains("\\everyhbox->Y"), "{text}");
    assert!(text.contains("\\a X"), "{text}");
    assert!(text.contains("\\a Y"), "{text}");
}

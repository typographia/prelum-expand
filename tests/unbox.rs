//! Unboxing: \unhbox, \unhcopy, \unvbox and \unvcopy.
//!
//! Test names follow the obligations in spec/unbox.allium.

use prelum_box::{Dimensions, Node};
use prelum_expand::{FontSource, Interpreter, Mode};
use prelum_font_tfm::Tfm;
use prelum_input::{BytesSource, CatcodeTable};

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

/// Run with cmr10 available and the font selected as \a.
fn run_with_cmr10(src: &str) -> Option<Interpreter> {
    if !tfm_path().exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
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

/// The characters of the glyphs in a register's list, in order.
fn glyphs_of(it: &Interpreter, n: u16) -> Vec<u32> {
    list_of(it, n)
        .iter()
        .filter_map(|node| match node {
            Node::Glyph(g) => Some(g.ch),
            _ => None,
        })
        .collect()
}

fn diagnostics(it: &Interpreter) -> Vec<String> {
    it.diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect()
}

// ----------------------------------------------------------------
// The box list joins the current list
// ----------------------------------------------------------------

#[test]
fn rule_success_an_unbox_appends_the_box_list() {
    // \unhbox empties the register, \unhcopy leaves it: the two glyphs of box
    // 0 end up in box 1 and, by copy, in box 2.
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \setbox0=\hbox{AB}\setbox1=\hbox{\unhbox0}\setbox2=\hbox{\unhcopy1}",
    ) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert!(
        it.expander().eqtb().box_register(0).is_none(),
        "\\unhbox emptied 0"
    );
    assert_eq!(glyphs_of(&it, 1), [u32::from(b'A'), u32::from(b'B')]);
    assert_eq!(glyphs_of(&it, 2), [u32::from(b'A'), u32::from(b'B')]);
    assert_eq!(
        dims_of(&it, 1).width,
        metrics(b'A').width + metrics(b'B').width,
        "the spliced glyphs pack into the hbox"
    );
    assert_eq!(dims_of(&it, 1), dims_of(&it, 2));
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_success_a_void_box_is_not_unboxed() {
    // Box 0 was never set, so \unhbox0 is a no-op: box 1 keeps only its X.
    let Some(it) = run_with_cmr10(r"\font\a=cmr10 \a \setbox1=\hbox{X\unhbox0}") else {
        return;
    };
    assert_eq!(glyphs_of(&it, 1), [u32::from(b'X')]);
    assert!(it.expander().eqtb().box_register(0).is_none());
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_success_an_incompatible_list_is_refused() {
    // An \hbox cannot join a vertical list, nor a \vbox a horizontal one.
    let Some(it) = run_with_cmr10(
        r"\setbox0=\vbox{\hrule width 3pt height 2pt}\setbox1=\hbox{\unhbox0}\setbox2=\hbox{A}\setbox3=\vbox{\unvbox2}",
    ) else {
        return;
    };
    assert_eq!(
        diagnostics(&it),
        [
            "Incompatible list can't be unboxed",
            "Incompatible list can't be unboxed"
        ]
    );
    assert!(list_of(&it, 1).is_empty(), "nothing joins the hbox");
    assert!(matches!(
        it.expander().eqtb().box_register(0),
        Some(Node::VList(_))
    ));
    assert!(list_of(&it, 3).is_empty(), "nothing joins the vbox");
    assert!(matches!(
        it.expander().eqtb().box_register(2),
        Some(Node::HList(_))
    ));
}

// ----------------------------------------------------------------
// The mode transitions
// ----------------------------------------------------------------

#[test]
fn rule_success_an_unhbox_starts_a_paragraph_in_vertical_mode() {
    // vmode+un_hbox calls new_graf, so the box is unboxed into a paragraph.
    let Some(it) = run_with_cmr10(r"\font\a=cmr10 \a \setbox0=\hbox{AB}\unhbox0") else {
        return;
    };
    assert_eq!(it.mode(), Mode::Horizontal);
    assert!(it.expander().eqtb().box_register(0).is_none());
    let glyphs: Vec<u32> = it
        .list()
        .iter()
        .filter_map(|node| match node {
            Node::Glyph(g) => Some(g.ch),
            _ => None,
        })
        .collect();
    assert_eq!(glyphs, [u32::from(b'A'), u32::from(b'B')]);
}

#[test]
fn rule_success_an_unvbox_ends_the_paragraph() {
    // hmode+un_vbox inserts \par: the paragraph's line box comes first and the
    // box's rule follows it on the page.
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \hsize=100pt \parfillskip=0pt plus 1fil \setbox0=\vbox{\hrule width 3pt height 2pt}A\unvbox0\showlists",
    ) else {
        return;
    };
    assert_eq!(it.mode(), Mode::Vertical);
    assert!(it.expander().eqtb().box_register(0).is_none());
    let list = it.list();
    // The page has \topskip and the line box; the unboxed rule waits on the
    // contribution list until the next command builds the page
    // (tex.web:21357).
    assert_eq!(list.len(), 2, "topskip and one line box");
    assert!(matches!(list[0], Node::Glue(_)));
    assert!(matches!(list[1], Node::HList(_)));
    assert!(
        it.transcript().contains("\\rule(2.0+0.0)x3.0"),
        "the unboxed rule is a recent contribution: {}",
        it.transcript()
    );
}

#[test]
fn rule_success_an_unvbox_in_an_hbox_closes_the_box() {
    // `head_for_vmode` in restricted horizontal mode is `off_save`
    // (tex.web:21160): TeX inserts the `}` that closes the \hbox, re-reads
    // \unvbox in the enclosing vertical mode, unboxes the \vbox there, and
    // then reports the document's own closing brace as extra (tex.web:21330).
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \setbox0=\vbox{\hrule width 3pt height 2pt}\setbox1=\hbox{A\unvbox0}",
    ) else {
        return;
    };
    assert_eq!(
        diagnostics(&it),
        ["Missing } inserted", "Too many }'s"]
    );
    assert_eq!(glyphs_of(&it, 1), [u32::from(b'A')]);
    assert!(it.expander().eqtb().box_register(0).is_none());
}

#[test]
fn rule_success_an_unvbox_leaves_the_prev_depth_alone() {
    // \box2 sets \prevdepth to A's depth (0), the unboxed rule does not change
    // it, so \box3's baseline glue is \baselineskip - 0 - height(B).  Had the
    // rule's 2pt depth become \prevdepth, the glue would be 2pt shorter.
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \baselineskip=12pt \setbox0=\vbox{\hrule width 3pt height 1pt depth 2pt}\setbox2=\hbox{A}\setbox3=\hbox{B}\setbox1=\vbox{\box2\unvbox0\box3}",
    ) else {
        return;
    };
    let glue: Vec<i32> = list_of(&it, 1)
        .iter()
        .filter_map(|node| match node {
            Node::Glue(g) => Some(g.width),
            _ => None,
        })
        .collect();
    assert_eq!(glue.len(), 1, "only the box after the rule takes glue");
    assert_eq!(glue[0], 12 * 65_536 - metrics(b'B').height);
    assert_eq!(it.list().len(), 0, "nothing escaped the vbox");
}

// ----------------------------------------------------------------
// The box number
// ----------------------------------------------------------------

#[test]
fn rule_success_an_unbox_scans_an_eight_bit_number() {
    // The number is an integer expression, so \count0 names the register.
    let Some(it) = run_with_cmr10(
        r"\font\a=cmr10 \a \count0=1 \setbox1=\hbox{A}\setbox2=\hbox{\unhbox\count0}",
    ) else {
        return;
    };
    assert!(it.expander().eqtb().box_register(1).is_none());
    assert_eq!(glyphs_of(&it, 2), [u32::from(b'A')]);
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_success_an_out_of_range_box_number_becomes_zero() {
    // scan_register_num rejects 40000 -- past e-TeX's 32767
    // (pdftex.web:39416) -- and carries on with box 0.
    let Some(it) =
        run_with_cmr10(r"\font\a=cmr10 \a \setbox0=\hbox{A}\setbox1=\hbox{\unhbox40000}")
    else {
        return;
    };
    assert_eq!(diagnostics(&it), ["Bad register code (40000)"]);
    assert!(it.expander().eqtb().box_register(0).is_none());
    assert_eq!(glyphs_of(&it, 1), [u32::from(b'A')]);
}

#[test]
fn box_256_is_a_box() {
    // The e-TeX range: 256 is a real box, so `\unhbox256` empties it.
    let Some(it) =
        run_with_cmr10(r"\font\a=cmr10 \a \setbox256=\hbox{A}\setbox0=\hbox{\unhbox256}")
    else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.expander().eqtb().box_register(256).is_none());
    assert_eq!(glyphs_of(&it, 0), [u32::from(b'A')]);
}

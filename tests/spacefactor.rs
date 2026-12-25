//! The space factor: `\sfcode`, `\spacefactor` and the space's glue.
//!
//! Test names follow the obligations in spec/spacefactor.allium.

use prelum_box::Node;
use prelum_expand::{FontSource, Interpreter};
use prelum_font_tfm::Tfm;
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

fn fontdimen(i: usize) -> i32 {
    let bytes = std::fs::read(tfm_path()).expect("cmr10.tfm");
    let tfm = Tfm::parse(&bytes).expect("a valid TFM");
    tfm.param(i - 1).expect("the parameter exists")
}

fn run(src: &str) -> Option<Interpreter> {
    if !tfm_path().exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    let text =
        format!(r"\hsize=100pt \parindent=0pt \parfillskip=0pt plus 1fil \font\a=cmr10 \a {src}");
    it.push_source(Box::new(BytesSource::new("test", text.into_bytes())));
    it.run();
    Some(it)
}

/// The paragraph line inside `\vbox` register 0.
fn line(it: &Interpreter) -> &[Node] {
    let list = match it.expander().eqtb().box_register(0).expect("a box") {
        Node::VList(b) => &b.list,
        other => panic!("register 0 does not hold a vbox: {other:?}"),
    };
    list.iter()
        .find_map(|n| match n {
            Node::HList(b) => Some(&b.list[..]),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no paragraph line: {list:?}"))
}

fn diags(it: &Interpreter) -> Vec<String> {
    it.diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect()
}

// ACharacterTakesItsSfcodeAsSpaceFactor
// ----------------------------------------------------------------

#[test]
fn rule_success_a_character_takes_its_sfcode_as_space_factor() {
    let Some(it) = run(r"a\showthe\spacefactor") else {
        return;
    };
    assert_eq!(it.transcript(), "> 1000.\n", "a lowercase letter");

    let Some(it) = run(r"A\showthe\spacefactor") else {
        return;
    };
    assert_eq!(it.transcript(), "> 999.\n", "a capital is 999");

    // Plain TeX leaves `.` at 1000; LaTeX's \nonfrenchspacing is what
    // raises it to 3000.
    let Some(it) = run(r"\sfcode`\.=3000 a.\showthe\spacefactor") else {
        return;
    };
    assert_eq!(it.transcript(), "> 3000.\n", "sentence punctuation");
}

#[test]
fn a_control_space_uses_normal_glue_whatever_the_space_factor() {
    // A capital sets the space factor to 999, but `\ ` is `ex_space` and
    // goes straight to append_normal_space (tex.web:20054).
    let Some(it) = run(r"\setbox0=\hbox{A\ B}") else {
        return;
    };
    let list = match it.expander().eqtb().box_register(0).expect("a box") {
        Node::HList(b) => &b.list,
        other => panic!("register 0 does not hold an hbox: {other:?}"),
    };
    let glue = list
        .iter()
        .find_map(|n| match n {
            Node::Glue(g) => Some(g),
            _ => None,
        })
        .expect("a space glue");
    assert_eq!(glue.width, fontdimen(2));
    assert_eq!(glue.stretch, fontdimen(3));
    assert_eq!(glue.shrink, fontdimen(4));
}

#[test]
fn a_box_resets_the_space_factor_for_the_space_after_it() {
    // box_end in horizontal mode sets space_factor:=1000 (tex.web:20897).
    let Some(it) = run(r"\setbox0=\hbox{A\hbox{B} C}") else {
        return;
    };
    let list = match it.expander().eqtb().box_register(0).expect("a box") {
        Node::HList(b) => &b.list,
        other => panic!("register 0 does not hold an hbox: {other:?}"),
    };
    let glue = list
        .iter()
        .find_map(|n| match n {
            Node::Glue(g) => Some(g),
            _ => None,
        })
        .expect("a space glue");
    assert_eq!(glue.stretch, fontdimen(3));
    assert_eq!(glue.shrink, fontdimen(4));
}

// TheSpaceFactorWidensTheSpace
// ----------------------------------------------------------------

#[test]
fn rule_success_the_space_factor_widens_the_space() {
    // At 2000 \xspaceskip takes over (tex.web:20359).
    let Some(it) =
        run(r"\xspaceskip=7pt plus 2pt minus 1pt \setbox0=\vbox{a\spacefactor=2000{} b}")
    else {
        return;
    };
    let nodes = line(&it);
    assert!(
        nodes
            .iter()
            .any(|n| matches!(n, Node::Glue(g) if g.width == 7 * 65_536)),
        "no \\xspaceskip glue: {nodes:?}"
    );

    // Without it the space keeps its width but its stretch is scaled by the
    // factor over 1000; cmr10's extra space is zero.
    let Some(it) = run(r"\setbox0=\vbox{a\spacefactor=2000{} b}") else {
        return;
    };
    let nodes = line(&it);
    let space = nodes
        .iter()
        .find_map(|n| match n {
            Node::Glue(g) if g.width == fontdimen(2) + fontdimen(7) => Some(g),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no space glue: {nodes:?}"));
    assert_eq!(space.stretch, fontdimen(3) * 2, "{nodes:?}");
    assert_eq!(space.shrink, fontdimen(4) / 2, "{nodes:?}");

    // A factor that does not divide evenly truncates: `xn_over_d(109226,
    // 1250, 1000)` is 136532, not 136533 (tex.web:2299).  Rounding it up
    // makes every comma-space a scaled point too wide, which moves the whole
    // justified line after the second space.
    let Some(it) = run(r"\setbox0=\vbox{a\spacefactor=1250{} b}") else {
        return;
    };
    let nodes = line(&it);
    let space = nodes
        .iter()
        .find_map(|n| match n {
            Node::Glue(g) if g.width == fontdimen(2) => Some(g),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no space glue: {nodes:?}"));
    assert_eq!(space.stretch, fontdimen(3) * 1250 / 1000, "{nodes:?}");
    assert_eq!(space.shrink, fontdimen(4) * 1000 / 1250, "{nodes:?}");
}

#[test]
fn rule_failure_the_space_factor_widens_the_space_1() {
    // A factor of 1000 leaves the font's own space alone.
    let Some(it) = run(r"\setbox0=\vbox{a b}") else {
        return;
    };
    let nodes = line(&it);
    let space = nodes
        .iter()
        .find_map(|n| match n {
            Node::Glue(g) if g.width == fontdimen(2) => Some(g),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no space glue: {nodes:?}"));
    assert_eq!(space.stretch, fontdimen(3), "{nodes:?}");
    assert_eq!(space.shrink, fontdimen(4), "{nodes:?}");
}

// ABadSpaceFactorIsReported
// ----------------------------------------------------------------

#[test]
fn rule_success_a_bad_space_factor_is_reported() {
    let Some(it) = run(r"a\spacefactor=0 \showthe\spacefactor") else {
        return;
    };
    assert!(
        diags(&it).iter().any(|d| d == "Bad space factor (0)"),
        "{:?}",
        diags(&it)
    );
    // The value did not change.
    assert_eq!(it.transcript(), "> 1000.\n");
}

#[test]
fn rule_failure_a_bad_space_factor_is_reported_1() {
    let Some(it) = run(r"a\spacefactor=1500 \showthe\spacefactor") else {
        return;
    };
    assert!(diags(&it).is_empty(), "{:?}", diags(&it));
    assert_eq!(it.transcript(), "> 1500.\n");
}

// TheSpaceFactorIsReadOnlyInHorizontalMode
// ----------------------------------------------------------------

#[test]
fn rule_success_the_space_factor_is_read_only_in_horizontal_mode() {
    // Vertical mode has no space factor to read.
    let Some(it) = run(r"\showthe\spacefactor") else {
        return;
    };
    assert!(
        diags(&it).iter().any(|d| d == "Improper \\spacefactor"),
        "{:?}",
        diags(&it)
    );
    assert_eq!(it.transcript(), "> 0.\n");
}

#[test]
fn rule_failure_the_space_factor_is_read_only_in_horizontal_mode_1() {
    let Some(it) = run(r"a\showthe\spacefactor") else {
        return;
    };
    assert!(diags(&it).is_empty(), "{:?}", diags(&it));
}

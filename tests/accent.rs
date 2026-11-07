//! Text accents: `\accent<8-bit number>`.
//!
//! Test names follow the obligations in spec/accent.allium.

use prelum_box::{Dimensions, Node};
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

fn metrics(ch: u8) -> Dimensions {
    let bytes = std::fs::read(tfm_path()).expect("cmr10.tfm");
    let tfm = Tfm::parse(&bytes).expect("a valid TFM");
    let info = tfm.char_info(u16::from(ch)).expect("the character exists");
    Dimensions::new(info.width, info.height, info.depth)
}

/// The x-height, `\fontdimen 5`.
fn x_height() -> i32 {
    let bytes = std::fs::read(tfm_path()).expect("cmr10.tfm");
    let tfm = Tfm::parse(&bytes).expect("a valid TFM");
    tfm.param(4).expect("the parameter exists")
}

/// Run `body` in a `\vbox`, with cmr10 current and the math fonts set.
fn run(body: &str) -> Option<Interpreter> {
    if !tfm_path().exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    let text = format!(
        concat!(
            r"\hsize=100pt \parindent=0pt \parfillskip=0pt plus 1fil ",
            r"\font\a=cmr10 \a \textfont0=\a \scriptfont0=\a ",
            r"\textfont1=\a \scriptfont1=\a ",
            r"\setbox0=\vbox{{{body}}}"
        ),
        body = body
    );
    it.push_source(Box::new(BytesSource::new("test", text.into_bytes())));
    it.run();
    Some(it)
}

/// The paragraph line inside the `\vbox`.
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

fn kerns(nodes: &[Node]) -> Vec<i32> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Kern(w) => Some(*w),
            _ => None,
        })
        .collect()
}

fn is_hlist_with(nodes: &[Node], ch: u8) -> Option<&prelum_box::HList> {
    nodes.iter().find_map(|n| match n {
        Node::HList(b)
            if b.list
                .iter()
                .any(|m| matches!(m, Node::Glyph(g) if g.ch == u32::from(ch))) =>
        {
            Some(b)
        }
        _ => None,
    })
}

// AnAccentCentresOverItsCharacter
// ----------------------------------------------------------------

#[test]
fn rule_success_an_accent_centres_over_its_character() {
    // \accent19 is the acute accent; e is the body.
    let Some(it) = run(r"\accent19 e") else {
        return;
    };
    let nodes = line(&it);
    let k = kerns(nodes);
    assert_eq!(k.len(), 2, "{nodes:?}");
    assert_eq!(
        k[0] + k[1],
        -metrics(19).width,
        "the kerns do not sum to minus the accent width: {nodes:?}"
    );
    // The accent is set before the body.
    let accent = nodes
        .iter()
        .position(|n| {
            matches!(n, Node::Glyph(g) if g.ch == 19)
                || matches!(n, Node::HList(b) if b.list.iter().any(|m| matches!(m, Node::Glyph(g) if g.ch == 19)))
        })
        .unwrap_or_else(|| panic!("no accent: {nodes:?}"));
    let body = nodes
        .iter()
        .position(|n| matches!(n, Node::Glyph(g) if g.ch == u32::from(b'e')))
        .unwrap_or_else(|| panic!("no body: {nodes:?}"));
    assert!(accent < body, "the accent comes after the body: {nodes:?}");
}

// AnAccentLiftsToTheXHeight
// ----------------------------------------------------------------

#[test]
fn rule_success_an_accent_lifts_to_the_x_height() {
    // A is taller than the x-height, so the accent box is shifted up.
    let Some(it) = run(r"\accent19 A") else {
        return;
    };
    let nodes = line(&it);
    let boxed = is_hlist_with(nodes, 19).unwrap_or_else(|| panic!("no accent box: {nodes:?}"));
    let expected = x_height() - metrics(b'A').height;
    assert_eq!(boxed.shift, expected, "{nodes:?}");
}

#[test]
fn rule_failure_an_accent_lifts_to_the_x_height_1() {
    // e is exactly x-high, so the accent stays a bare glyph.
    let Some(it) = run(r"\accent19 e") else {
        return;
    };
    let nodes = line(&it);
    assert!(
        is_hlist_with(nodes, 19).is_none(),
        "an x-high body should not lift the accent: {nodes:?}"
    );
}

// AnAccentInAFormulaIsAMathaccent
// ----------------------------------------------------------------

#[test]
fn rule_success_an_accent_in_a_formula_is_a_mathaccent() {
    let Some(it) = run(r#"$\accent"041{A}$"#) else {
        return;
    };
    let shown: Vec<String> = it
        .diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect();
    assert!(
        shown
            .iter()
            .any(|d| d == "Please use \\mathaccent for accents in math mode"),
        "{shown:?}"
    );
}

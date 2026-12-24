//! The discretionary break, and the tail kern.
//!
//! Test names follow the obligations in spec/discretionary.allium.

use prelum_box::Node;
use prelum_expand::{FontSource, Interpreter};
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

/// Run with no font source: every font is the null font.
fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The list without the reserved `Tag` nodes that carry the kern subtype
/// between the printer and the box crate.  They are metadata, not material:
/// the tests below assert the nodes TeX would have.
fn strip_tags(list: &[Node]) -> Vec<Node> {
    list.iter()
        .filter(|node| !matches!(node, Node::Tag(_)))
        .cloned()
        .collect()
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
// rule-success.ADiscretionaryTakesThreeLists
// ----------------------------------------------------------------

#[test]
fn rule_success_a_discretionary_takes_three_lists() {
    // The three groups become one node: the first list is what precedes a
    // break, the second what follows it, the third what stands in its place
    // (tex.web:21412).
    let it = run(r"\setbox0=\hbox{\kern1pt\discretionary{\kern2pt}{\kern3pt}{\kern4pt}}");
    let list = list_of(&it, 0);
    let disc = list
        .iter()
        .find_map(|n| match n {
            Node::Discretionary(d) => Some(d),
            _ => None,
        })
        .expect("a discretionary node");
    // The widths are in scaled points: 2pt, 3pt and 4pt.
    let pre = strip_tags(&disc.pre);
    let post = strip_tags(&disc.post);
    let replace = strip_tags(&disc.replace);
    assert!(matches!(pre[..], [Node::Kern(131_072)]), "{disc:?}");
    assert!(matches!(post[..], [Node::Kern(196_608)]), "{disc:?}");
    assert!(
        matches!(replace[..], [Node::Kern(262_144)]),
        "{disc:?}"
    );
    // The third list stands where the node does, so it is part of the width.
    assert_eq!(strip_tags(list_of(&it, 0)).len(), 2);
    assert_eq!(
        it.expander().eqtb().box_register(0).unwrap().dims().width,
        5 * 65_536
    );
    assert!(diagnostics(&it).is_empty(), "{:?}", diagnostics(&it));
}

// ----------------------------------------------------------------
// rule-success.ADiscretionaryStartsAParagraph
// ----------------------------------------------------------------

#[test]
fn rule_success_a_discretionary_starts_a_paragraph() {
    // In vertical mode a discretionary is horizontal material, so it starts a
    // paragraph; the line holds the indent box and the discretionary.
    let Some(it) = run_with_cmr10(
        r"\hsize=100pt \parindent=20pt \setbox0=\vbox{\discretionary{}{}{\kern5pt}}",
    ) else {
        return;
    };
    let list = list_of(&it, 0);
    let line = list
        .iter()
        .find_map(|n| match n {
            Node::HList(b) => Some(&b.list[..]),
            _ => None,
        })
        .expect("a line");
    // The paragraph is indented, so the first node is the indent box, and the
    // third list of the discretionary stands where the node did.
    assert!(matches!(line[0], Node::HList(_)), "{line:?}");
    assert!(
        line.iter().any(|n| matches!(n, Node::Kern(327_680))),
        "{line:?}"
    );
}

// ----------------------------------------------------------------
// rule-success.AnImproperDiscretionaryListIsDeleted
// rule-failure.AnImproperDiscretionaryListIsDeleted.1
// ----------------------------------------------------------------

#[test]
fn rule_success_an_improper_discretionary_list_is_deleted() {
    // A skip is not allowed in a discretionary list, so the list is deleted
    // from the skip on and the diagnostic is reported (tex.web:21465).
    let it = run(r"\setbox0=\hbox{a\discretionary{\kern1pt\hskip2pt\kern3pt}{}{}b}");
    assert_eq!(diagnostics(&it), ["Improper discretionary list"]);
    let list = list_of(&it, 0);
    let disc = list
        .iter()
        .find_map(|n| match n {
            Node::Discretionary(d) => Some(d),
            _ => None,
        })
        .expect("a discretionary node");
    assert_eq!(
        strip_tags(&disc.pre).len(),
        1,
        "the kern before the skip survives"
    );
}

#[test]
fn rule_failure_an_improper_discretionary_list_is_deleted_1() {
    // Boxes, rules, kerns, characters and ligatures are all allowed.
    let it = run(r"\setbox0=\hbox{a\discretionary{\kern1pt\hbox{x}\vrule width1pt}{}{}b}");
    assert!(diagnostics(&it).is_empty(), "{:?}", diagnostics(&it));
    let list = list_of(&it, 0);
    let disc = list
        .iter()
        .find_map(|n| match n {
            Node::Discretionary(d) => Some(d),
            _ => None,
        })
        .expect("a discretionary node");
    assert_eq!(strip_tags(&disc.pre).len(), 3);
}

// ----------------------------------------------------------------
// rule-success.AUnkernRemovesTheTailKern
// rule-failure.AUnkernRemovesTheTailKern.1
// ----------------------------------------------------------------

#[test]
fn rule_success_an_explicit_hyphen_is_a_discretionary() {
    // `\-` is one discretionary node; its pre-break list is the current
    // font's hyphen, and the other two lists are empty (tex.web:21399).
    let Some(it) = run_with_cmr10(r"\font\testfont=cmr10 \testfont \setbox0=\hbox{a\-b}") else {
        return;
    };
    let list = list_of(&it, 0);
    let [Node::Glyph(_), Node::Discretionary(disc), Node::Glyph(_)] = list else {
        panic!("a, the break and b: {list:?}");
    };
    assert!(
        matches!(disc.pre.as_slice(), [Node::Glyph(_)]),
        "the pre-break list is the hyphen: {disc:?}"
    );
    assert!(disc.post.is_empty() && disc.replace.is_empty());
}

#[test]
fn rule_success_a_unkern_removes_the_tail_kern() {
    // \unkern removes the kern at the tail and nothing else
    // (tex.web:21256).
    let it = run(r"\setbox0=\hbox{\kern1pt\kern2pt\unkern}");
    let stripped = strip_tags(list_of(&it, 0));
    assert!(matches!(stripped[..], [Node::Kern(65_536)]), "{stripped:?}");
    // The width \lastkern reports follows the new tail.
    let it = run(r"\setbox0=\hbox{a\kern1pt\kern2pt\unkern\showthe\lastkern}");
    let shown = it
        .transcript()
        .lines()
        .find(|l| l.starts_with("> "))
        .expect("a showthe line");
    assert_eq!(shown, "> 1.0pt.");
}

#[test]
fn rule_failure_a_unkern_removes_the_tail_kern_1() {
    // With a box at the tail there is no kern to remove.
    let it = run(r"\setbox0=\hbox{\kern1pt\hbox{}\unkern}");
    let list = strip_tags(list_of(&it, 0));
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(matches!(list[0], Node::Kern(65_536)), "{list:?}");
}

// ----------------------------------------------------------------
// rule-success.TheLastKernIsTheTailKern
// rule-failure.TheLastKernIsTheTailKern.1
// ----------------------------------------------------------------

#[test]
fn rule_success_the_last_kern_is_the_tail_kern() {
    // \lastkern is the width of the tail kern (tex.web:8543).  A
    // discretionary splices its third list after itself, so that list's last
    // node is the tail: the \kern2pt inside is what \lastkern reports, and
    // \unkern will not take it.
    let it = run(r"\setbox0=\hbox{\discretionary{}{}{\kern2pt}\unkern\showthe\lastkern}");
    let shown = it
        .transcript()
        .lines()
        .find(|l| l.starts_with("> "))
        .expect("a showthe line");
    assert_eq!(shown, "> 2.0pt.");
}

#[test]
fn rule_failure_the_last_kern_is_the_tail_kern_1() {
    // A tail that is not a kern reads as zero.
    let it = run(r"\setbox0=\hbox{\kern2pt\hbox{}\showthe\lastkern}");
    let shown = it
        .transcript()
        .lines()
        .find(|l| l.starts_with("> "))
        .expect("a showthe line");
    assert_eq!(shown, "> 0.0pt.");
}

#[test]
fn the_last_kern_belongs_to_the_current_list() {
    // A box is a list of its own; once it closes, `\lastkern` reads the
    // enclosing list, which an assignment to a box register left empty
    // (tex.web:8543).
    let it = run(r"\setbox0=\hbox{\kern2pt}\showthe\lastkern");
    let shown = it
        .transcript()
        .lines()
        .find(|l| l.starts_with("> "))
        .expect("a showthe line");
    assert_eq!(shown, "> 0.0pt.");
}

#[test]
fn rule_success_an_unpenalty_removes_the_tail_penalty() {
    // `\unpenalty` takes the tail if it is a penalty; `\lastpenalty` then
    // reads the new tail (tex.web:21256).
    let it = run(r"\setbox0=\hbox{\penalty5\unpenalty\showthe\lastpenalty}");
    assert_eq!(it.transcript(), "> 0.\n");
}

#[test]
fn rule_failure_an_unpenalty_removes_the_tail_penalty_1() {
    // A tail that is not a penalty stays.
    let it = run(r"\setbox0=\hbox{\kern1pt\unpenalty}");
    let stripped = strip_tags(list_of(&it, 0));
    assert!(matches!(stripped[..], [Node::Kern(65_536)]), "{stripped:?}");
}

// ----------------------------------------------------------------
// rule-success.TheLastSkipIsTheTailGlue
// rule-failure.TheLastSkipIsTheTailGlue.1
// rule-success.TheLastSkipOfANonGlueTailIsZero
// rule-failure.TheLastSkipOfANonGlueTailIsZero.1
// ----------------------------------------------------------------

fn shown(it: &Interpreter) -> String {
    it.transcript()
        .lines()
        .find(|l| l.starts_with("> "))
        .unwrap_or_else(|| panic!("a showthe line in {:?}", it.transcript()))
        .to_string()
}

#[test]
fn rule_success_the_last_skip_is_the_tail_glue() {
    // \lastskip is the whole glue specification of the tail node, not just its
    // width (tex.web:8535).  latex.ltx stores it in \@tempskipa and puts it
    // back unchanged, so the stretch and shrink have to survive the round
    // trip.  Checked against pdfTeX.
    let it = run(r"\setbox0=\hbox{\hskip3pt plus2pt minus1pt\showthe\lastskip}");
    assert_eq!(shown(&it), "> 3.0pt plus 2.0pt minus 1.0pt.");
}

#[test]
fn rule_success_the_last_skip_is_the_tail_glue_1() {
    // A nested box pushes and pops a level; the enclosing top-level list's
    // tail is still the page contribution waiting in the pending list, so
    // \lastskip must describe it when the level returns.
    let it = run(r"\vskip 9pt plus 2pt \setbox0=\hbox{x}\showthe\lastskip");
    assert_eq!(shown(&it), "> 9.0pt plus 2.0pt.");
}

#[test]
fn rule_failure_the_last_skip_is_the_tail_glue_1() {
    // A tail that is not glue leaves the value at zero glue (tex.web:8529).
    let it = run(r"\setbox0=\hbox{\kern2pt\showthe\lastskip}");
    assert_eq!(shown(&it), "> 0.0pt.");
}

#[test]
fn rule_success_the_last_skip_of_a_non_glue_tail_is_zero() {
    // The zero is `zero_glue`, so it carries no stretch and no shrink.
    let it = run(r"\setbox0=\hbox{\kern2pt\showthe\lastskip}");
    assert_eq!(shown(&it), "> 0.0pt.");
}

#[test]
fn rule_failure_the_last_skip_of_a_non_glue_tail_is_zero_1() {
    // Glue at the tail is what makes the value non-zero.
    let it = run(r"\setbox0=\hbox{\hskip1pt\showthe\lastskip}");
    assert_eq!(shown(&it), "> 1.0pt.");
}

#[test]
fn rule_success_the_last_node_type_names_the_tail() {
    // \lastnodetype is `type(tail)+1`, with -1 for an empty list
    // (pdftex.web:10057).  The numbers are pdfTeX's, checked against
    // `pdftex -output-format=dvi`.
    let it = run(r"\showthe\lastnodetype");
    assert_eq!(shown(&it), "> -1.");
    for (src, want) in [
        (r"\hbox{}", "1"),
        (r"\hrule width1pt", "3"),
        (r"\mark{abc}", "5"),
        (r"\write16{}", "9"),
        (r"\vskip2pt", "11"),
        (r"\kern2pt", "12"),
        (r"\penalty5", "13"),
    ] {
        let it = run(&format!("{src}\\showthe\\lastnodetype"));
        assert_eq!(shown(&it), format!("> {want}."), "{src}");
    }
}

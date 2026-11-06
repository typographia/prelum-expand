//! Math mode: `$...$` and `$$...$$` through `prelum-math`.

use prelum_box::Node;
use prelum_expand::{DiagnosticKind, FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

/// cmr10 and cmex10, read from the reference tree.  cmex10 is the extension
/// font: its fontdimen 8 is the rule thickness a fraction line uses.
struct Reference;

impl FontSource for Reference {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let path = match name {
            b"cmr10" => "refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm",
            b"cmex10" => "refs/engines/texlive-source/texk/dvipsk/testdata/cmex10.tfm",
            _ => return None,
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        std::fs::read(root.join(path)).ok()
    }
}

fn refs_are_checked_out() -> bool {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm")
        .exists()
}

/// Set the formula in an hbox, with cmr10 in all four families and `\A`
/// defined as the character `A` of family one.
fn set(src: &str) -> Option<Vec<Node>> {
    let it = run(src)?;
    match it.expander().eqtb().box_register(0).expect("a box") {
        Node::HList(outer) => Some(outer.list.clone()),
        other => panic!("register 0 does not hold a box: {other:?}"),
    }
}

/// The same run, for the tests that read the diagnostics or the eqtb rather
/// than the box.
fn run(src: &str) -> Option<Interpreter> {
    if !refs_are_checked_out() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Reference));
    let full = format!(
        concat!(
            r"\font\tenrm=cmr10 \font\tenex=cmex10 \textfont0=\tenrm ",
            r"\textfont1=\tenrm \textfont2=\tenrm \textfont3=\tenex ",
            r#"\mathchardef\A="0141 \mathchardef\sum="1350 \delcode`(="028300 \delcode`)="029301 "#,
            // A display formula is set on a line of `\hsize`, and `$$` takes
            // its width from there.
            r"\hsize=100pt ",
            // A superscript is set at script size, so those tables need the
            // family too or the script box comes out empty.
            r"\scriptfont0=\tenrm \scriptfont1=\tenrm \scriptfont2=\tenrm ",
            r"\scriptfont3=\tenex \scriptscriptfont0=\tenrm ",
            r"\scriptscriptfont1=\tenrm \scriptscriptfont2=\tenrm ",
            r"\scriptscriptfont3=\tenex ",
            r"\setbox0=\hbox{{{src}}}"
        ),
        src = src
    );
    it.push_source(Box::new(BytesSource::new(
        "test",
        full.clone().into_bytes(),
    )));
    it.run();
    Some(it)
}

/// The formula box inside the hbox.
fn formula(nodes: &[Node]) -> &prelum_box::HList {
    let Some(Node::HList(boxed)) = nodes.first() else {
        panic!("the formula is a box, not {:?}", nodes.first());
    };
    boxed
}

/// Every glyph in a box tree, with its font and code.
fn glyphs(nodes: &[Node], out: &mut Vec<(u16, u32)>) {
    for node in nodes {
        match node {
            Node::Glyph(glyph) => out.push((glyph.font, glyph.ch)),
            Node::HList(boxed) => glyphs(&boxed.list, out),
            Node::VList(boxed) => glyphs(&boxed.list, out),
            _ => {}
        }
    }
}

#[test]
fn rule_success_an_inline_formula_becomes_one_box() {
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    assert_eq!(nodes.len(), 1, "the formula is one box");
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, u32::from(b'A'));
}

#[test]
fn rule_success_a_mathchar_is_read_from_the_eqtb() {
    // `\A` is a `\mathchardef` control sequence: the adapter turns it into
    // an atom through `Meaning::MathChar`.
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found[0].1, u32::from(b'A'));
    // Family one, which the test loaded with cmr10 as well.
    assert!(found[0].0 > 0);
}

#[test]
fn rule_success_a_superscript_is_attached_to_the_atom() {
    let Some(nodes) = set(r"$\A^\A$") else {
        return;
    };
    // The formula holds the glyph and the script box.
    assert_eq!(formula(&nodes).list.len(), 2);
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found.len(), 2, "the base and the superscript");
}

#[test]
fn rule_success_a_subscript_is_attached_to_the_atom() {
    let Some(nodes) = set(r"$\A_\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).list.len(), 2);
}

#[test]
fn rule_success_a_group_is_one_atom() {
    let Some(nodes) = set(r"${\A}$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found.len(), 1);
}

#[test]
fn rule_success_a_display_formula_is_set_too() {
    let Some(nodes) = set(r"$$\A$$") else {
        return;
    };
    assert_eq!(nodes.len(), 1);
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found.len(), 1);
}

#[test]
fn rule_success_an_empty_formula_is_an_empty_box() {
    let Some(nodes) = set(r"$$$$") else {
        return;
    };
    assert!(formula(&nodes).list.is_empty());
}

#[test]
fn rule_failure_an_inline_formula_becomes_one_box_1() {
    // `$$...$$` is not inline: the display branch sets it instead.
    let Some(nodes) = set(r"$$\A$$") else {
        return;
    };
    assert_eq!(nodes.len(), 1);
}

#[test]
fn rule_failure_a_display_formula_is_set_too_1() {
    // `$...$` is inline: the text branch sets it instead.
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    assert_eq!(nodes.len(), 1);
}

#[test]
fn rule_failure_a_superscript_is_attached_to_the_atom_1() {
    // `_` is not a superscript; it goes to the subscript slot.
    let Some(nodes) = set(r"$\A_\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).list.len(), 2);
}

#[test]
fn rule_failure_a_subscript_is_attached_to_the_atom_1() {
    // `^` is not a subscript; it goes to the superscript slot.
    let Some(nodes) = set(r"$\A^\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).list.len(), 2);
}

#[test]
fn rule_failure_an_empty_formula_is_an_empty_box_1() {
    // A formula with an atom does not make an empty box.
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    assert!(!formula(&nodes).list.is_empty());
}

/// Whether a rule appears anywhere in the box tree.
fn contains_rule(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Rule(_) => true,
        Node::HList(boxed) => contains_rule(&boxed.list),
        Node::VList(boxed) => contains_rule(&boxed.list),
        _ => false,
    })
}

#[test]
fn rule_success_a_bar_takes_the_list_so_far() {
    let Some(nodes) = set(r"$\A\over\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).list.len(), 1, "the fraction is one atom");
    assert!(contains_rule(&formula(&nodes).list), "\\over draws a line");
}

#[test]
fn rule_success_an_atop_has_no_line() {
    let Some(nodes) = set(r"$\A\atop\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).list.len(), 1);
    assert!(!contains_rule(&formula(&nodes).list));
}

#[test]
fn rule_success_an_above_reads_its_thickness() {
    let Some(nodes) = set(r"$\A\above 1pt\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).list.len(), 1);
    assert!(contains_rule(&formula(&nodes).list));
}

#[test]
fn rule_success_a_style_command_changes_the_style() {
    // `\displaystyle` is accepted inside a formula; the atom still sets.
    let Some(nodes) = set(r"$\displaystyle\A$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found.len(), 1);
}

#[test]
fn rule_success_a_group_keeps_its_own_bar() {
    // `{\A\over\A}` is one fraction atom inside the group, not the outer
    // list.
    let Some(nodes) = set(r"$x{\A\over\A}$") else {
        return;
    };
    let outer = &formula(&nodes).list;
    assert_eq!(outer.len(), 2, "the x and the group");
    assert!(!contains_rule(&outer[..1]), "the x is not part of it");
}

/// The first rule's thickness in a box tree.
fn rule_thickness(nodes: &[Node]) -> Option<prelum_box::Scaled> {
    for node in nodes {
        match node {
            Node::Rule(rule) => return Some(rule.dims.height),
            Node::HList(boxed) => {
                if let Some(t) = rule_thickness(&boxed.list) {
                    return Some(t);
                }
            }
            Node::VList(boxed) => {
                if let Some(t) = rule_thickness(&boxed.list) {
                    return Some(t);
                }
            }
            _ => {}
        }
    }
    None
}

#[test]
fn rule_failure_an_above_reads_its_thickness_1() {
    // Without `\above` the line is the extension font's default, not 1pt.
    let Some(nodes) = set(r"$\A\over\A$") else {
        return;
    };
    let thickness = rule_thickness(&formula(&nodes).list).expect("a rule");
    assert_ne!(thickness, 65_536);
}

#[test]
fn rule_failure_an_atop_has_no_line_1() {
    // `\over` is not `\atop`: it does draw a line.
    let Some(nodes) = set(r"$\A\over\A$") else {
        return;
    };
    assert!(rule_thickness(&formula(&nodes).list).is_some());
}

#[test]
fn rule_success_a_left_right_pair_is_one_atom() {
    let Some(nodes) = set(r"$\left(\A\right)$") else {
        return;
    };
    let outer = &formula(&nodes).list;
    assert_eq!(outer.len(), 1, "the pair is one atom");
    let Node::HList(pair) = &outer[0] else {
        panic!("the pair is a box");
    };
    assert_eq!(
        pair.list.len(),
        3,
        "the left delimiter, the body, the right"
    );
}

#[test]
fn rule_success_a_null_delimiter_is_read_as_null() {
    let Some(nodes) = set(r"$\left.\A\right.$") else {
        return;
    };
    let outer = &formula(&nodes).list;
    let Node::HList(pair) = &outer[0] else {
        panic!("the pair is a box");
    };
    let Some(Node::HList(left)) = pair.list.first() else {
        panic!("a left delimiter");
    };
    assert!(left.list.is_empty(), "the null delimiter draws nothing");
}

#[test]
fn rule_failure_a_null_delimiter_is_read_as_null_1() {
    // `(` names a character, so its box is not empty.
    let Some(nodes) = set(r"$\left(\A\right)$") else {
        return;
    };
    let Node::HList(pair) = &formula(&nodes).list[0] else {
        panic!("the pair is a box");
    };
    let Some(Node::HList(left)) = pair.list.first() else {
        panic!("a left delimiter");
    };
    assert!(!left.list.is_empty());
}

#[test]
fn rule_success_a_radical_reads_its_nucleus() {
    // `\sqrt` is `\radical"270370`: the sign's code is scanned and the
    // nucleus that follows goes under it.
    let Some(nodes) = set(r#"$\radical"270370\A$"#) else {
        return;
    };
    let outer = &formula(&nodes).list;
    assert_eq!(outer.len(), 1, "the radical is one atom");
    assert!(matches!(outer[0], Node::HList(_)));
}

#[test]
fn rule_success_a_limits_control_places_the_scripts() {
    // `\sum\limits_\A` keeps the subscript below the operator even in text
    // style, which is a vlist.
    let Some(nodes) = set(r"$\sum\limits_\A$") else {
        return;
    };
    let outer = &formula(&nodes).list;
    assert_eq!(outer.len(), 1);
    assert!(matches!(outer[0], Node::VList(_)));
}

#[test]
fn rule_success_a_mathaccent_covers_its_nucleus() {
    // `\hat` is `\mathaccent"705E`: the accent character and one nucleus
    // become one atom.
    let Some(nodes) = set(r#"$\mathaccent"705E\A$"#) else {
        return;
    };
    let outer = &formula(&nodes).list;
    assert_eq!(outer.len(), 1, "the accent is one atom");
}

#[test]
fn rule_success_a_mathchoice_takes_the_branch_of_the_style() {
    // In an inline formula the second list is the one that sets.
    let Some(nodes) = set(r"$\mathchoice{\A}{\A}{\A}{\A}$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes).list, &mut found);
    assert_eq!(found.len(), 1);
}

/// The glue nodes at the top of a formula: the spacing between its atoms.
fn spaces(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .filter(|node| matches!(node, Node::Glue(_)))
        .count()
}

#[test]
fn rule_success_a_math_comp_sets_the_class_of_one_field() {
    // A relation takes a space on each side and an ordinary atom takes none,
    // so the class the command names is the class the spacing table sees.
    let Some(rel) = set(r"$a\mathrel\A b$") else {
        return;
    };
    let Some(ord) = set(r"$a\mathord\A b$") else {
        return;
    };
    assert_eq!(spaces(&formula(&rel).list), 2);
    assert_eq!(spaces(&formula(&ord).list), 0);
}

#[test]
fn rule_success_an_overline_marks_one_field() {
    // `\overline` and `\underline` put a rule above or below the field, which
    // is a vertical list of the rule and the body.
    let Some(over) = set(r"$\overline\A$") else {
        return;
    };
    let Some(under) = set(r"$\underline\A$") else {
        return;
    };
    assert_eq!(formula(&over).list.len(), 1, "the line is one atom");
    assert!(matches!(formula(&over).list[0], Node::VList(_)));
    assert_eq!(formula(&under).list.len(), 1);
    assert!(matches!(formula(&under).list[0], Node::VList(_)));
}

#[test]
fn rule_success_a_display_limits_is_the_operators_own_placement() {
    // In text style `\sum` sets its subscript beside it; `\limits` moves it
    // below, and `\displaylimits` puts it back.
    let Some(limited) = set(r"$\sum\limits_\A$") else {
        return;
    };
    let Some(normal) = set(r"$\sum\limits\displaylimits_\A$") else {
        return;
    };
    assert!(matches!(formula(&limited).list[0], Node::VList(_)));
    assert!(matches!(formula(&normal).list[0], Node::HList(_)));
}

/// The character code of the one glyph in a box node.
fn glyph_of(node: &Node) -> u32 {
    let Node::HList(boxed) = node else {
        panic!("not a box: {node:?}");
    };
    let mut found = Vec::new();
    glyphs(&boxed.list, &mut found);
    assert_eq!(found.len(), 1, "one glyph");
    found[0].1
}

#[test]
fn rule_success_an_eq_no_numbers_the_display() {
    // The display is one box as wide as `\displaywidth` — the `\hsize` the
    // preamble set — with the formula centered and the number at the right.
    let Some(nodes) = set(r"$$\A\eqno C$$") else {
        return;
    };
    let line = formula(&nodes);
    assert_eq!(line.dims.width, 100 * 65_536, "the display line is \\hsize");
    let [Node::Kern(_), body, Node::Kern(_), number] = line.list.as_slice() else {
        panic!(
            "a kern, the formula, a kern and the number: {:?}",
            line.list
        );
    };
    assert_eq!(glyph_of(body), u32::from(b'A'), "the formula comes first");
    assert_eq!(glyph_of(number), u32::from(b'C'), "the number follows it");

    // `\leqno` puts the same box at the left edge instead.
    let Some(nodes) = set(r"$$\A\leqno C$$") else {
        return;
    };
    let line = formula(&nodes);
    let [Node::Kern(_), number, Node::Kern(_), body] = line.list.as_slice() else {
        panic!("a kern, the number, a kern and the formula");
    };
    assert_eq!(glyph_of(number), u32::from(b'C'));
    assert_eq!(glyph_of(body), u32::from(b'A'));
}

#[test]
fn rule_failure_an_eq_no_numbers_the_display_1() {
    // Inline, the command is refused and the characters that follow are part
    // of the formula; nothing is laid out as a numbered line.
    let Some(it) = run(r"$\A\eqno C$") else {
        return;
    };
    let Some(Node::HList(outer)) = it.expander().eqtb().box_register(0) else {
        panic!("a box");
    };
    let mut found = Vec::new();
    glyphs(&outer.list, &mut found);
    assert_eq!(found.len(), 2, "both characters are in the formula");
    assert!(!outer.list.iter().any(|node| matches!(node, Node::Kern(_))));
}

#[test]
fn rule_success_an_eq_no_outside_a_display_is_an_error() {
    // `\eqno` numbers a display line; an inline formula has none.
    let Some(it) = run(r"$\A\eqno C$") else {
        return;
    };
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::MisplacedEqNo));
}

#[test]
fn rule_failure_an_eq_no_outside_a_display_is_an_error_1() {
    // Inside a display the same command is the number, not an error.
    let Some(it) = run(r"$$\A\eqno C$$") else {
        return;
    };
    assert!(!it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::MisplacedEqNo));
}

#[test]
fn a_display_that_ends_with_one_dollar_is_an_error() {
    // trip.tex line 206: `$$\eqno^{}$` closes the number with a single `$`.
    let Some(it) = run(r"$$\eqno^{}$") else {
        return;
    };
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::DisplayMathNotClosed));
}

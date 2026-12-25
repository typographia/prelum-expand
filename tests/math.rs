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
            b"cmsy10" => "refs/engines/texlive-source/texk/dvipsk/testdata/cmsy10.tfm",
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

/// A display formula needs a paragraph, so those tests set the source in a
/// `\vbox` and read its vertical list.
fn vbox(src: &str) -> Option<Vec<Node>> {
    let it = run_in(src, "vbox")?;
    match it.expander().eqtb().box_register(0).expect("a box") {
        Node::VList(outer) => Some(outer.list.clone()),
        other => panic!("register 0 does not hold a vbox: {other:?}"),
    }
}

/// The same run, for the tests that read the diagnostics or the eqtb rather
/// than the box.
fn run(src: &str) -> Option<Interpreter> {
    run_in(src, "hbox")
}

fn run_in(src: &str, wrapper: &str) -> Option<Interpreter> {
    if !refs_are_checked_out() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Reference));
    let full = format!(
        concat!(
            r"\font\tenrm=cmr10 \font\tensy=cmsy10 \font\tenex=cmex10 ",
            // Family 2 must have the 22 \fontdimen values a symbol font
            // has, or TeX deletes the formula (tex.web:22435); cmsy10 is
            // that font here.
            r"\textfont0=\tenrm \textfont1=\tenrm \textfont2=\tensy ",
            r"\textfont3=\tenex ",
            r#"\mathchardef\A="0141 \mathchardef\sum="1350 \delcode`(="028300 \delcode`)="029301 "#,
            // A display formula is set on a line of `\hsize`, and `$$` takes
            // its width from there.
            r"\hsize=100pt ",
            // A superscript is set at script size, so those tables need the
            // family too or the script box comes out empty.
            r"\scriptfont0=\tenrm \scriptfont1=\tenrm \scriptfont2=\tensy ",
            r"\scriptfont3=\tenex \scriptscriptfont0=\tenrm ",
            r"\scriptscriptfont1=\tenrm \scriptscriptfont2=\tensy ",
            r"\scriptscriptfont3=\tenex ",
            // Text outside a formula needs a font too: `ab` sets nothing if
            // no font is current.
            r"\tenrm ",
            r"\setbox0=\{wrapper}{{{src}}}"
        ),
        wrapper = wrapper,
        src = src
    );
    it.push_source(Box::new(BytesSource::new(
        "test",
        full.clone().into_bytes(),
    )));
    it.run();
    Some(it)
}

/// The formula's atoms, without the `\mathon`/`\mathoff` boundaries.
///
/// An inline formula is spliced into the list it is set in, as
/// `mlist_to_hlist` output is in TeX (tex.web:22461), between two math nodes;
/// the tests here are about the atoms between them.
fn formula(nodes: &[Node]) -> Vec<Node> {
    nodes
        .iter()
        .filter(|node| !matches!(node, Node::Math(_)))
        .cloned()
        .collect()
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
fn rule_success_an_inline_formula_is_spliced_into_the_list() {
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    assert_eq!(
        formula(&nodes).len(),
        1,
        "the atom is spliced into the list"
    );
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, u32::from(b'A'));
}

#[test]
fn rule_failure_an_inline_formula_is_spliced_into_the_list_1() {
    // A formula in vertical mode starts a paragraph first, and its atoms are
    // spliced into that paragraph's line, not into a box of their own.
    let Some(nodes) = vbox(r"$x$") else {
        return;
    };
    let Some(Node::HList(line)) = nodes.first() else {
        panic!("a line");
    };
    assert!(
        line.list.iter().any(|node| matches!(node, Node::Glyph(_))),
        "the glyph is directly in the line: {:?}",
        line.list
    );
}

#[test]
fn rule_success_a_mathchar_is_read_from_the_eqtb() {
    // `\A` is a `\mathchardef` control sequence: the adapter turns it into
    // an atom through `Meaning::MathChar`.
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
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
    assert_eq!(formula(&nodes).len(), 2);
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 2, "the base and the superscript");
}

#[test]
fn rule_success_a_subscript_is_attached_to_the_atom() {
    let Some(nodes) = set(r"$\A_\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 2);
}

#[test]
fn rule_success_a_group_is_one_atom() {
    let Some(nodes) = set(r"${\A}$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 1);
}

/// The display box in a `\vbox`: the pre-display penalty, the above skip and
/// the interline glue `append_to_vlist` puts in front of the box
/// (tex.web:20889), then the box itself.
fn display_items(display: &prelum_box::HList) -> &[Node] {
    if matches!(display.list.first(), Some(Node::Tag(_))) {
        &display.list[1..]
    } else {
        &display.list
    }
}

fn display_box(nodes: &[Node]) -> &prelum_box::HList {
    for window in nodes.windows(4) {
        let [Node::Penalty(_), Node::Glue(above), Node::Glue(interline), Node::HList(boxed)] =
            window
        else {
            continue;
        };
        if above
            .name
            .is_some_and(|name| name.starts_with(b"abovedisplay"))
            && interline
                .name
                .is_some_and(|name| name == b"baselineskip" || name == b"lineskip")
        {
            return boxed;
        }
    }
    panic!("the display box is not among {nodes:?}");
}

#[test]
fn rule_success_a_display_formula_is_set_too() {
    let Some(nodes) = vbox(r"$$\A$$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&display_box(&nodes).list, &mut found);
    assert_eq!(found.len(), 1);
}

#[test]
fn rule_success_an_empty_formula_is_an_empty_box() {
    let Some(nodes) = vbox(r"$$$$") else {
        return;
    };
    assert!(display_items(display_box(&nodes)).is_empty());
}

#[test]
fn rule_failure_an_inline_formula_becomes_one_box_1() {
    // `$$...$$` is not inline: the display branch sets it instead, which in a
    // `\vbox` is the box between the two skips.
    let Some(nodes) = vbox(r"$$\A$$") else {
        return;
    };
    assert!(matches!(nodes.get(4), Some(Node::HList(_))));
    assert!(matches!(nodes.get(1), Some(Node::Penalty(_))));
}

#[test]
fn rule_failure_a_display_formula_is_set_too_1() {
    // `$...$` is inline: the text branch sets it instead.
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 1);
}

#[test]
fn rule_failure_a_superscript_is_attached_to_the_atom_1() {
    // `_` is not a superscript; it goes to the subscript slot.
    let Some(nodes) = set(r"$\A_\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 2);
}

#[test]
fn rule_failure_a_subscript_is_attached_to_the_atom_1() {
    // `^` is not a subscript; it goes to the superscript slot.
    let Some(nodes) = set(r"$\A^\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 2);
}

#[test]
fn rule_failure_an_empty_formula_is_an_empty_box_1() {
    // A formula with an atom does not make an empty box.
    let Some(nodes) = set(r"$\A$") else {
        return;
    };
    assert!(!formula(&nodes).is_empty());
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
fn rule_success_a_rule_in_a_formula_joins_the_mlist() {
    // mmode+vrule appends the rule to the mlist, not to a node list that is
    // thrown away when the formula is finished (tex.web:20519).  Its depth
    // has to show up in the formula's hlist, which is what a strut in an
    // array row relies on (tex.web:14360).
    let Some(nodes) = set(r"$\A\vrule depth 6pt width 1pt$") else {
        return;
    };
    let rule = nodes
        .iter()
        .find_map(|node| match node {
            Node::Rule(r) => Some(r),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no rule in the formula: {nodes:?}"));
    assert_eq!(rule.dims.depth, 6 * 65_536);
    assert_eq!(rule.dims.width, 65_536);
}

#[test]
fn rule_success_a_bar_takes_the_list_so_far() {
    let Some(nodes) = set(r"$\A\over\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 1, "the fraction is one atom");
    assert!(contains_rule(&formula(&nodes)), "\\over draws a line");
}

#[test]
fn rule_success_an_atop_has_no_line() {
    let Some(nodes) = set(r"$\A\atop\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 1);
    assert!(!contains_rule(&formula(&nodes)));
}

#[test]
fn rule_success_an_above_reads_its_thickness() {
    let Some(nodes) = set(r"$\A\above 1pt\A$") else {
        return;
    };
    assert_eq!(formula(&nodes).len(), 1);
    assert!(contains_rule(&formula(&nodes)));
}

#[test]
fn rule_success_a_style_command_changes_the_style() {
    // `\displaystyle` is accepted inside a formula; the atom still sets.
    let Some(nodes) = set(r"$\displaystyle\A$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 1);
}

#[test]
fn rule_success_a_group_keeps_its_own_bar() {
    // `{\A\over\A}` is one fraction atom inside the group, not the outer
    // list.
    let Some(nodes) = set(r"$x{\A\over\A}$") else {
        return;
    };
    let outer = formula(&nodes);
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
    let thickness = rule_thickness(&formula(&nodes)).expect("a rule");
    assert_ne!(thickness, 65_536);
}

#[test]
fn rule_failure_an_atop_has_no_line_1() {
    // `\over` is not `\atop`: it does draw a line.
    let Some(nodes) = set(r"$\A\over\A$") else {
        return;
    };
    assert!(rule_thickness(&formula(&nodes)).is_some());
}

#[test]
fn rule_success_a_left_right_pair_is_one_atom() {
    let Some(nodes) = set(r"$\left(\A\right)$") else {
        return;
    };
    let outer = formula(&nodes);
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
    let outer = formula(&nodes);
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
    let Node::HList(pair) = &formula(&nodes)[0] else {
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
    let outer = formula(&nodes);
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
    let outer = formula(&nodes);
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
    let outer = formula(&nodes);
    assert_eq!(outer.len(), 1, "the accent is one atom");
}

#[test]
fn rule_success_a_mathchoice_takes_the_branch_of_the_style() {
    // In an inline formula the second list is the one that sets.
    let Some(nodes) = set(r"$\mathchoice{\A}{\A}{\A}{\A}$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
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
    assert_eq!(spaces(&formula(&rel)), 2);
    assert_eq!(spaces(&formula(&ord)), 0);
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
    assert_eq!(formula(&over).len(), 1, "the line is one atom");
    assert!(matches!(formula(&over)[0], Node::VList(_)));
    assert_eq!(formula(&under).len(), 1);
    assert!(matches!(formula(&under)[0], Node::VList(_)));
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
    assert!(matches!(formula(&limited)[0], Node::VList(_)));
    assert!(matches!(formula(&normal)[0], Node::HList(_)));
}

/// The character code of the one glyph in a box.
fn glyph_of(boxed: &prelum_box::HList) -> u32 {
    let mut found = Vec::new();
    glyphs(&boxed.list, &mut found);
    assert_eq!(found.len(), 1, "one glyph");
    found[0].1
}

#[test]
fn rule_success_an_eq_no_numbers_the_display() {
    // Two characters make a line.  The display follows it, between the
    // pre-display penalty and the above skip, and the below skip and the
    // post-display penalty close it.
    let Some(nodes) = vbox(r"ab$$\A\eqno C$$") else {
        return;
    };
    let [Node::HList(line), Node::Penalty(pre), Node::Glue(above), Node::Glue(interline), Node::HList(display), Node::Penalty(post), Node::Glue(below)] =
        nodes.as_slice()
    else {
        panic!("a line, the skips and the display: {nodes:?}");
    };
    assert_eq!(
        interline.name,
        Some(b"baselineskip".as_slice()),
        "the display takes the interline glue of a box (tex.web:22592)"
    );
    assert!(
        !line.list.is_empty(),
        "the paragraph was broken, not dropped"
    );
    assert_eq!(*pre, 10_000, "\\predisplaypenalty");
    assert!(above.width > 0, "\\abovedisplayskip");
    assert!(below.width > 0, "\\belowdisplayskip");
    assert_eq!(*post, 0, "\\postdisplaypenalty");

    // `\eqno`: the formula, a kern, the number, and the line shifted right
    // by `d` so that the number ends at the margin.
    assert_eq!(
        display.shift + display.dims.width,
        100 * 65_536,
        "the right edge is the margin"
    );
    let [Node::HList(body), Node::Kern(_), Node::HList(number)] = display_items(display) else {
        panic!("the formula, a kern and the number: {:?}", display.list);
    };
    assert_eq!(glyph_of(body), u32::from(b'A'), "the formula comes first");
    assert_eq!(glyph_of(number), u32::from(b'C'), "the number follows it");
    assert!(
        !matches!(display.list.first(), Some(Node::Tag(_))),
        "the combined line is not itself a dlist"
    );
    assert!(
        matches!(body.list.first(), Some(Node::Tag(0x4b45_0003))),
        "the formula box is marked display: {:?}",
        body.list
    );
    assert!(
        matches!(number.list.first(), Some(Node::Tag(0x4b45_0003))),
        "the number box is marked display: {:?}",
        number.list
    );

    // `\leqno` puts the same line at the left edge instead.
    let Some(nodes) = vbox(r"ab$$\A\leqno C$$") else {
        return;
    };
    let display = display_box(&nodes);
    assert_eq!(display.shift, 0, "no displacement");
    assert_eq!(display.dims.width, 100 * 65_536, "the whole line");
    let [Node::HList(number), Node::Kern(_), Node::HList(body)] = display_items(display) else {
        panic!("the number, a kern and the formula: {:?}", display.list);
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
    assert!(
        !outer
            .list
            .iter()
            .any(|node| matches!(node, Node::Penalty(_))),
        "nothing was laid out as a numbered line"
    );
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
    let Some(it) = run_in(r"ab$$\A\eqno C$$", "vbox") else {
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
    let Some(it) = run_in(r"$$\eqno^{}$", "vbox") else {
        return;
    };
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::DisplayMathNotClosed));
}

#[test]
fn rule_success_the_closing_dollar_is_read_after_expansion() {
    // trip.tex line 285 ends a display with `$\expandafter$\csname!\endcsname`:
    // the check for the pair reads with `get_x_token` (tex.web:22477), so
    // `\expandafter` resolves `\csname` and the `$` it was holding becomes
    // the second `$`.  Reading the token unexpanded sees `\expandafter`
    // itself and complains instead.
    let Some(it) = run_in(r"ab$$x$\expandafter$\csname qq\endcsname", "vbox") else {
        return;
    };
    assert!(!it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::DisplayMathNotClosed));
}

#[test]
fn rule_success_the_equation_number_is_set_before_the_formula() {
    // `after_math` converts the list read after `\eqno`, packs it and
    // unsaves that group before it returns to the formula (tex.web:22418),
    // so the number's complaints come before the body's.  Families 13 and 14
    // have no font, and each list names a character of its own.
    let Some(it) = run_in(r"ab$${\fam14 B}\eqno {\fam13 C}$$", "vbox") else {
        return;
    };
    let lost: Vec<(u8, u8)> = it
        .diagnostics()
        .iter()
        .filter_map(|d| match d.kind {
            DiagnosticKind::UndefinedFamily { family, ch, .. } => Some((family, ch)),
            _ => None,
        })
        .collect();
    assert_eq!(lost, vec![(13, b'C'), (14, b'B')]);
}

#[test]
fn rule_success_a_display_counts_as_three_lines_of_its_paragraph() {
    // `resume_after_display` does `prev_graf:=prev_graf+3` (tex.web:22529),
    // so text after a display reads the raised count; one line of text
    // before the display makes that line 4.
    let Some(it) = run_in(r"ab$$x$$c\message{P=[\the\prevgraf]}d", "vbox") else {
        return;
    };
    assert!(
        it.transcript().contains("P=[4]"),
        "transcript: {}",
        it.transcript()
    );
}

#[test]
fn rule_success_a_formula_keeps_the_paragraphs_line_count() {
    // The reference reports the enclosing line count inside `$$...$$` and
    // inside `$...$` alike (a `\vcenter` is the one level that resets it),
    // although `push_nest` starts a level at zero (tex.web:4379).
    let Some(it) = run_in(r"ab$$c\message{Q=[\the\prevgraf]}d$$", "vbox") else {
        return;
    };
    assert!(
        it.transcript().contains("Q=[1]"),
        "transcript: {}",
        it.transcript()
    );
}

#[test]
fn rule_success_a_display_breaks_the_paragraph() {
    // Text, then the display on its own line, then the text again: the first
    // paragraph is cut before `$$` and a fresh one holds what follows.
    let Some(nodes) = vbox(r"ab$$\A$$cd") else {
        return;
    };
    let Some(Node::HList(first)) = nodes.first() else {
        panic!("the line above the display: {nodes:?}");
    };
    let Some(Node::HList(last)) = nodes.last() else {
        panic!("the line below the display: {nodes:?}");
    };
    let mut found = Vec::new();
    glyphs(&first.list, &mut found);
    assert_eq!(found.len(), 2, "`ab` is the line above the display");
    found.clear();
    glyphs(&last.list, &mut found);
    assert_eq!(found.len(), 2, "`cd` is the line below it");
    // The display sits between the penalties and the display skips.
    assert!(nodes.windows(4).any(|w| matches!(
        w,
        [
            Node::Penalty(_),
            Node::Glue(_),
            Node::Glue(_),
            Node::HList(_)
        ]
    )));
}

#[test]
fn rule_failure_a_display_breaks_the_paragraph_1() {
    // An inline formula joins the line; the paragraph is not cut.
    let Some(nodes) = vbox(r"ab$\A$cd") else {
        return;
    };
    assert_eq!(nodes.len(), 1, "one line: {nodes:?}");
    assert!(matches!(nodes[0], Node::HList(_)));
}

/// The display skips around the display box in a `\vbox`.
fn display_skips(nodes: &[Node]) -> (i32, i32) {
    let Some(Node::Glue(above)) = nodes.get(2) else {
        panic!("the above skip: {nodes:?}");
    };
    let Some(Node::Glue(below)) = nodes.last() else {
        panic!("the below skip: {nodes:?}");
    };
    (above.width, below.width)
}

#[test]
fn the_short_display_skips_follow_the_line_above() {
    // `ab` ends 10.5pt into the line, so the display starts past it and the
    // short skips are used.  `\parindent` is zeroed because plain's 20pt
    // would put the line past `\displaywidth` and this is about the skips.
    let Some(nodes) = vbox(r"\parindent=0pt ab$$\A$$") else {
        return;
    };
    assert_eq!(display_skips(&nodes), (7 * 65_536, 7 * 65_536));
}

#[test]
fn a_wide_display_takes_the_full_skips() {
    // Ten `\A`s leave only 12.5pt on each side, less than the 30.5pt the line
    // above reaches, so the full skips are used.
    let Some(nodes) = vbox(r"ab$$\A\A\A\A\A\A\A\A\A\A$$") else {
        return;
    };
    assert_eq!(display_skips(&nodes), (10 * 65_536, 10 * 65_536));
}

#[test]
fn a_number_on_the_left_takes_the_full_skips() {
    // `\leqno` fills the left of the line, so there is no short form.
    let Some(nodes) = vbox(r"ab$$\A\leqno C$$") else {
        return;
    };
    assert_eq!(display_skips(&nodes), (10 * 65_536, 10 * 65_536));
}

#[test]
fn rule_success_a_math_char_number_is_read() {
    // `\mathchar"0141` is class 0, family 1, character 0x41 (tex.web:5702).
    let Some(nodes) = set(r#"$\mathchar"0141$"#) else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, u32::from(b'A'));
}

#[test]
fn rule_success_a_formula_is_surrounded_by_math_surround() {
    // `Finish math in text` brackets the formula with `\mathon` and
    // `\mathoff`, each carrying `\mathsurround`'s width, so `$a$b` is not
    // crowded (tex.web:22461).
    let Some(nodes) = set(r"\mathsurround=3pt $a$b") else {
        return;
    };
    let [
        Node::Math(on),
        Node::Glyph(_),
        Node::Math(off),
        Node::Glyph(_),
    ] = nodes.as_slice()
    else {
        panic!("the formula between its boundaries: {nodes:?}");
    };
    assert!(on.before && !off.before);
    assert_eq!(on.width, 3 * 65_536);
    assert_eq!(off.width, 3 * 65_536);
}

#[test]
fn rule_success_a_delimited_fraction_carries_its_pair() {
    // `\overwithdelims()a b` is `\over` with the two delimiters around the
    // fraction (tex.web:22272).
    let Some(plain) = set(r"$a\over b$") else {
        return;
    };
    let Some(delimited) = set(r"$a\overwithdelims()b$") else {
        return;
    };
    let Node::HList(plain) = &formula(&plain)[0] else {
        panic!("the fraction is a box");
    };
    let Node::HList(delimited) = &formula(&delimited)[0] else {
        panic!("the fraction is a box");
    };
    let Node::HList(plain_left) = &plain.list[0] else {
        panic!("the left delimiter is a box");
    };
    let Node::HList(delimited_left) = &delimited.list[0] else {
        panic!("the left delimiter is a box");
    };
    assert!(
        plain_left.list.is_empty(),
        "no delimiter without the command"
    );
    assert!(
        !delimited_left.list.is_empty(),
        "the pair wraps the fraction"
    );
}

#[test]
fn rule_failure_a_formula_is_surrounded_by_math_surround_1() {
    // A display line takes the display skips; `\mathsurround` is for a
    // formula set in text.
    let Some(nodes) = vbox(r"\mathsurround=3pt ab$$\A$$") else {
        return;
    };
    assert!(!nodes
        .iter()
        .any(|node| matches!(node, Node::Glue(glue) if glue.name == Some(&b"mathsurround"[..]))));
}

#[test]
fn rule_success_a_mkern_is_read_in_math_units() {
    // 18mu is one em, so `\mkern18mu` is a quad wide; `\mskip3mu` is three
    // eighteenths of it.
    let Some(nodes) = set(r"$a\mkern18mu b$") else {
        return;
    };
    let kerns: Vec<i32> = formula(&nodes)
        .iter()
        .filter_map(|node| match node {
            Node::Kern(width) => Some(*width),
            _ => None,
        })
        .collect();
    assert!(
        kerns.iter().any(|width| (*width - 655_360).abs() <= 20),
        "a quad: {kerns:?}"
    );

    let Some(nodes) = set(r"$a\mskip3mu plus1mu b$") else {
        return;
    };
    let widths: Vec<i32> = formula(&nodes)
        .iter()
        .filter_map(|node| match node {
            Node::Glue(glue) => Some(glue.width),
            _ => None,
        })
        .collect();
    assert!(
        widths.iter().any(|width| (*width - 109_224).abs() <= 20),
        "three mu: {widths:?}"
    );
}

#[test]
fn rule_success_a_nonscript_drops_the_next_glue() {
    // In script style an explicit muglue is still set, unless `\nonscript`
    // precedes it.
    let Some(normal) = set(r"$\scriptstyle a\mskip\thickmuskip b$") else {
        return;
    };
    let Some(suppressed) = set(r"$\scriptstyle a\nonscript\mskip\thickmuskip b$") else {
        return;
    };
    assert_eq!(spaces(&formula(&normal)), 1);
    assert_eq!(spaces(&formula(&suppressed)), 0);
}

#[test]
fn rule_success_a_display_takes_its_line_from_the_shape() {
    // The display counts as line `\prevgraf+2`, so `\hangindent=10pt` takes
    // 10pt off its width and indents it by 10pt: the formula moves right by
    // half of what it lost, 5pt (tex.web:21836).
    let Some(plain) = vbox(r"ab$$\A$$") else {
        return;
    };
    let Some(hanging) = vbox(r"\hangindent=10pt\hangafter=0 ab$$\A$$") else {
        return;
    };
    let plain = display_box(&plain);
    let hanging = display_box(&hanging);
    assert_eq!(hanging.shift - plain.shift, 5 * 65_536);
}

#[test]
fn rule_failure_a_display_takes_its_line_from_the_shape_1() {
    // With no shape the line is `\hsize` wide and starts at the margin, so
    // the formula is centered in the whole line.
    let Some(nodes) = vbox(r"ab$$\A$$") else {
        return;
    };
    let display = display_box(&nodes);
    let half = (100 * 65_536 - display.dims.width + 1) / 2;
    assert_eq!(display.shift, half);
}

#[test]
fn rule_success_a_box_in_a_formula_is_one_atom() {
    // `\hbox` sets its contents as text, so the space inside survives, and
    // the finished box is one ordinary atom of the formula (tex.web:21883).
    let Some(nodes) = set(r"$a\hbox{b c}d$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 3, "a, the box, d: {list:?}");
    let Node::HList(boxed) = &list[1] else {
        panic!("the box is in the middle: {list:?}");
    };
    assert!(
        boxed.list.iter().any(|node| matches!(node, Node::Glue(_))),
        "the space inside the box survived"
    );
}

#[test]
fn a_mbox_is_the_same_box_in_a_formula() {
    let Some(nodes) = set(r"$a\mbox{b c}d$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 3, "a, the box, d: {list:?}");
    let Node::HList(boxed) = &list[1] else {
        panic!("the box is in the middle: {list:?}");
    };
    assert!(boxed.list.iter().any(|node| matches!(node, Node::Glue(_))));
}

#[test]
fn rule_success_a_vcenter_centers_its_box() {
    // `\vcenter{\hbox{a}}` packs the body as a vertical list and puts it
    // back around the axis (tex.web:22112, 14455).  cmsy10 puts the axis
    // 0.25em up, so the box hangs below the baseline: pdftex prints
    // `\vbox(4.65277+-0.34723)x5.00002` for this formula.
    let Some(nodes) = set(r"$x\vcenter{\hbox{a}}$") else {
        return;
    };
    let list = formula(&nodes);
    let Some(Node::VList(boxed)) = list.last() else {
        panic!("the vcenter is a vertical list: {list:?}");
    };
    assert_eq!(boxed.dims.height, 304_924);
    assert_eq!(boxed.dims.depth, -22_756);
}

#[test]
fn rule_success_an_undefined_name_in_a_formula_is_reported() {
    // A name read inside a group cannot stop the scanner the way the main
    // loop does, so it is reported instead of vanishing.
    let Some(it) = run(r"${\frobnicate}$") else {
        return;
    };
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })));
}

#[test]
fn rule_failure_an_undefined_name_in_a_formula_is_reported_1() {
    // A name the eqtb knows is not reported.
    let Some(it) = run(r"${\relax}$") else {
        return;
    };
    assert!(!it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })));
}

#[test]
fn rule_success_a_halign_in_a_formula_is_one_atom() {
    // `$\halign{...}$` (`mmode+halign`, tex.web:21680): the rows are read as
    // text, and the packed alignment becomes one atom of the formula.
    let Some(nodes) = set(r"$\halign{a#\cr b\cr}$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 1, "one atom: {list:?}");
    assert!(
        matches!(list[0], Node::VList(_)),
        "a halign packs a vlist: {list:?}"
    );
    let mut found = Vec::new();
    glyphs(&list, &mut found);
    assert_eq!(found.len(), 2, "the template and the entry");
}

#[test]
fn rule_success_a_display_alignment_is_the_display() {
    // `$$\halign{...}$$`: the skips and penalties go around the alignment
    // itself, not around a formula that holds it (tex.web:22622).
    let Some(nodes) = vbox(r"$$\halign{a#\cr b\cr}$$") else {
        return;
    };
    let Some(pre) = nodes
        .iter()
        .position(|n| matches!(n, Node::Penalty(10_000)))
    else {
        panic!("a display around the alignment: {nodes:?}");
    };
    let Some(post) = nodes.iter().rposition(|n| matches!(n, Node::Penalty(0))) else {
        panic!("a display around the alignment: {nodes:?}");
    };
    assert!(matches!(nodes[pre + 1], Node::Glue(_)), "{nodes:?}");
    assert!(
        nodes[post..].iter().any(|n| matches!(n, Node::Glue(_))),
        "the below skip follows the post penalty: {nodes:?}"
    );
    let rows: Vec<_> = nodes[pre + 2..post]
        .iter()
        .filter_map(|node| match node {
            Node::HList(row) => Some(row),
            _ => None,
        })
        .collect();
    assert!(!rows.is_empty(), "the alignment has rows: {nodes:?}");
    for row in rows {
        assert!(
            matches!(row.list.first(), Some(Node::Tag(0x4b45_0003))),
            "a display alignment row is marked dlist: {row:?}"
        );
    }
    let mut found = Vec::new();
    glyphs(&nodes[pre + 2..post], &mut found);
    assert_eq!(found.len(), 2, "the template and the entry");
}

#[test]
fn rule_failure_a_display_alignment_is_the_display_1() {
    // Inline, the alignment is one atom of the formula instead.
    let Some(nodes) = set(r"$\halign{a#\cr b\cr}$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 1, "one atom: {list:?}");
    assert!(matches!(list[0], Node::VList(_)));
}

#[test]
fn an_improper_display_alignment_is_reported() {
    // Something else in the display is deleted: "Improper \halign inside
    // $$'s" (tex.web:15350).
    let Some(it) = run_in(r"$$x\halign{a#\cr b\cr}$$", "vbox") else {
        return;
    };
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::ImproperHalignInDisplay));
}

/// Whether a box tree holds a vertical list.
fn has_vlist(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::VList(_) => true,
        Node::HList(boxed) => has_vlist(&boxed.list),
        _ => false,
    })
}

#[test]
fn rule_success_a_matrix_is_an_alignment_in_a_vcenter() {
    // plain.tex's `\matrix` is `\null\,\vcenter{\halign{...}}\,`
    // (plain.tex:1093): the rows are an alignment whose cells are `$##$`.
    let Some(nodes) = set(r"$\matrix{a&b\cr c&d\cr}$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 4, "\\null, \\,, the box and \\,: {list:?}");
    assert!(matches!(list[2], Node::VList(_)), "a matrix is a vcenter");
    let mut found = Vec::new();
    glyphs(std::slice::from_ref(&list[2]), &mut found);
    // The four entries plus the two struts, which are a `(` of no width.
    let codes: Vec<u32> = found.iter().map(|(_, ch)| *ch).collect();
    for letter in *b"abcd" {
        assert!(
            codes.contains(&u32::from(letter)),
            "{letter} is set: {codes:?}"
        );
    }
}

#[test]
fn rule_success_a_cases_is_a_brace_around_its_alignment() {
    // `\cases` is `\left\{\,\vcenter{\ialign{$##\hfil$&\quad##\hfil...`
    // (plain.tex:1091).
    let Some(nodes) = set(r"$\cases{x&y\cr}$") else {
        return;
    };
    let list = formula(&nodes);
    assert!(has_vlist(&list), "the alignment is there: {list:?}");
    let mut found = Vec::new();
    glyphs(&list, &mut found);
    // `x` and `y`; the brace has no `\delcode` in this setup.
    assert_eq!(found.len(), 2);
}

#[test]
fn a_delimited_matrix_keeps_its_parentheses() {
    let Some(nodes) = set(r"$\pmatrix{x&y\cr}$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert!(found.len() > 2, "the pair and the entries: {found:?}");
}

/// Whether a box tree holds a glue node.
fn has_glue(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Glue(_) => true,
        Node::HList(boxed) => has_glue(&boxed.list),
        Node::VList(boxed) => has_glue(&boxed.list),
        _ => false,
    })
}

#[test]
fn rule_success_a_box_inside_a_left_right_pair_keeps_its_text() {
    // `\left...\right` drives the interpreter's loop for a box it meets, so
    // the box is set as text: the space inside it is a space (tex.web:22369).
    let Some(nodes) = set(r"$\left\{\hbox{a b}\right.$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 1, "the pair is one atom: {list:?}");
    assert!(has_glue(&list), "the space inside the box survived");
    let mut found = Vec::new();
    glyphs(&list, &mut found);
    for letter in *b"ab" {
        assert!(
            found.iter().any(|(_, ch)| *ch == u32::from(letter)),
            "{letter} is set: {found:?}"
        );
    }
}

#[test]
fn rule_success_a_box_inside_a_braced_group_is_one_atom() {
    // The same for a braced group: the box is read by the interpreter's loop
    // and joins the group as one atom.
    let Some(nodes) = set(r"$a{\hbox{b c}}d$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 3, "a, the group, d: {list:?}");
    assert!(has_glue(&list), "the space inside the box survived");
}

#[test]
fn rule_success_an_eqalign_is_a_vcenter_of_its_rows() {
    // plain.tex's `\eqalign` (plain.tex:1116): `\null\,\vcenter{\ialign{...}}`
    // with a strut on every row and display style in the cells.  Its template
    // is `$\displaystyle{##}$`, so the brace pair spans the `#`: the cell's
    // group is closed by the `v` template, which is why the math reader has
    // to let the alignment's markers through.
    let Some(nodes) = set(r"$\eqalign{a&=b\cr c&=d\cr}$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 4, "\\null, \\,, the box and \\,: {list:?}");
    assert!(matches!(list[2], Node::VList(_)), "an eqalign is a vcenter");
    let mut found = Vec::new();
    glyphs(std::slice::from_ref(&list[2]), &mut found);
    let codes: Vec<u32> = found.iter().map(|(_, ch)| *ch).collect();
    for letter in *b"abcd=" {
        assert!(
            codes.contains(&u32::from(letter)),
            "{letter} is set: {codes:?}"
        );
    }
}

#[test]
fn rule_success_a_new_skip_is_a_fresh_register() {
    // plain.tex's allocator (plain.tex:237): `\newskip` hands out the next
    // skip register, and `\allocationnumber` holds its number.
    let Some(it) = run(
        r"\newskip\afirst \newskip\asecond \afirst=3pt plus1pt \asecond=2pt \message{\the\afirst|\the\asecond}",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "3.0pt plus 1.0pt|2.0pt");
}

#[test]
fn a_new_count_and_a_new_dimen_are_allocated_too() {
    let Some(it) = run(
        r"\newcount\acount \acount=5 \newdimen\adimen \adimen=2pt \message{\the\acount|\the\adimen}",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "5|2.0pt");
}

#[test]
fn rule_success_a_displaylines_is_a_display_alignment() {
    // plain.tex's `\displaylines` (plain.tex:1126): each row is an `\hbox to
    // \displaywidth`, and the alignment is the display itself.
    let Some(nodes) = vbox(r"$$\displaylines{a\cr b\cr}$$") else {
        return;
    };
    assert_eq!(
        nodes
            .iter()
            .filter(|n| matches!(n, Node::Penalty(10_000)))
            .count(),
        1
    );
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    for letter in *b"ab" {
        assert!(found.iter().any(|(_, ch)| *ch == u32::from(letter)));
    }
}

#[test]
fn rule_success_an_eqalignno_numbers_each_row() {
    // `\eqalignno` (plain.tex:1129): two columns of formula and a third of
    // equation numbers, with `\tabskip\centering` between them.
    let Some(nodes) = vbox(r"$$\eqalignno{a&=b&(1)\cr}$$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    let codes: Vec<u32> = found.iter().map(|(_, ch)| *ch).collect();
    for letter in *b"ab=1" {
        assert!(codes.contains(&u32::from(letter)), "{letter}: {codes:?}");
    }
}

#[test]
fn rule_success_the_allocators_hand_out_plain_numbers() {
    // plain.tex's allocation counters (plain.tex:147): reads and writes from
    // 0, math families from 4, languages from 1, insertions down from 254,
    // boxes from 10 (\voidb@x holds 10 here).
    let cases = [
        (r"\newread\r \message{\the\r}", "0"),
        (r"\newwrite\w \message{\the\w}", "0"),
        (r"\newlanguage\l \message{\the\l}", "1"),
        (r"\newinsert\i \message{\the\i}", "254"),
        (r"\newtoks\t \t={abc}\message{\the\t}", "abc"),
        (r"\newmuskip\m \m=3mu \message{\the\m}", "3.0mu"),
    ];
    for (src, want) in cases {
        let Some(it) = run(src) else {
            return;
        };
        assert_eq!(it.transcript(), want, "{src}");
    }
}

#[test]
fn rule_success_newif_and_loop_are_plain_tex() {
    // plain.tex's `\newif` (plain.tex:264) through `\csname`/`\string`, and
    // `\loop`/`\repeat` (plain.tex:527) through a delimited parameter.
    let Some(it) = run(r"\newif\iffoo \foofalse \message{\iffoo true\else false\fi}") else {
        return;
    };
    assert_eq!(it.transcript(), "false");

    let Some(it) = run(r"\newif\iffoo \footrue \message{\iffoo true\else false\fi}") else {
        return;
    };
    assert_eq!(it.transcript(), "true");

    let Some(it) =
        run(r"\count@=0 \loop\ifnum\count@<3 \advance\count@ by1 \message{\the\count@}\repeat")
    else {
        return;
    };
    assert_eq!(it.transcript(), "1 2 3");
}

#[test]
fn rule_success_the_phantom_family_hides_its_body() {
    // plain.tex's `\phantom` (plain.tex:1026): the dimensions of the body are
    // copied onto an empty box, so nothing of it is drawn.
    let Some(nodes) = set(r"$\phantom{x}y$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 1, "only `y` is drawn: {found:?}");
}

#[test]
fn rule_success_a_smash_keeps_its_body() {
    // `\smash` (plain.tex:1035) keeps the glyphs and zeroes the height and
    // depth, so the row is not made taller by it.
    let Some(nodes) = set(r"$\smash{x}y$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    assert_eq!(found.len(), 2, "both are drawn: {found:?}");
}

#[test]
fn rule_success_a_sqrt_is_a_radical() {
    // plain.tex's `\sqrt` is `\radical"270370`, and `\root n \of` puts the
    // index beside the sign through `\mathpalette`.
    let Some(nodes) = set(r"$\sqrt{x}$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 1, "the radical is one atom: {list:?}");
    let mut found = Vec::new();
    glyphs(&list, &mut found);
    assert!(found.iter().any(|(_, ch)| *ch == u32::from(b'x')));
}

#[test]
fn rule_success_a_new_family_follows_the_family_counter() {
    // plain allocates four families at startup (`\itfam`, `\slfam`,
    // `\bffam`, `\ttfam`), so the next one is five.
    let Some(it) = run(r"\newfam\ffirst \newfam\fsecond \message{\the\ffirst,\the\fsecond}") else {
        return;
    };
    let text = it.transcript();
    let (first, second) = text.split_once(',').expect("two numbers");
    let first: i32 = first.trim().parse().expect("a number");
    let second: i32 = second.trim().parse().expect("a number");
    assert!(first >= 4, "families start at 4: {text}");
    assert_eq!(second, first + 1, "{text}");
}

#[test]
fn rule_success_a_new_box_follows_the_box_counter() {
    // `\voidb@x` and plain's `\rootbox` take 10 and 11, so the next box is
    // 12 and the one after it 13.
    let Some(it) = run(r"\newbox\bfirst \newbox\bsecond \message{\the\bfirst,\the\bsecond}") else {
        return;
    };
    let text = it.transcript();
    let (first, second) = text.split_once(',').expect("two numbers");
    let first: i32 = first.trim().parse().expect("a number");
    let second: i32 = second.trim().parse().expect("a number");
    assert!(first >= 10, "boxes start at 10: {text}");
    assert_eq!(second, first + 1, "{text}");
}

#[test]
fn rule_success_an_ooalign_stacks_its_rows() {
    // `\ooalign` (plain.tex:681) is `\vtop` with a zero baselineskip and an
    // `\ialign`, so every row starts at the same place.
    let Some(nodes) = set(r"\ooalign{a\cr b\cr}") else {
        return;
    };
    assert!(
        matches!(nodes.first(), Some(Node::VList(_))),
        "a vtop: {nodes:?}"
    );
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 2, "both rows are set: {found:?}");
}

#[test]
fn rule_success_a_bordermatrix_keeps_its_labels() {
    // `\bordermatrix` (plain.tex:1100): the first row and column are the
    // labels, and they are set outside the parentheses.
    let Some(nodes) = set(r"\bordermatrix{ & c1 & c2 \cr r1 & a & b \cr}") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    let codes: Vec<u32> = found.iter().map(|(_, ch)| *ch).collect();
    for letter in *b"abcr" {
        assert!(
            codes.contains(&u32::from(letter)),
            "{letter} is set: {codes:?}"
        );
    }
}

#[test]
fn rule_success_an_operator_name_is_set_in_roman() {
    // plain.tex's `\log` is `\mathop{\rm log}\nolimits` (plain.tex:1063),
    // and `\rm` is the family switch, so the letters are family zero.
    let Some(nodes) = set(r"$\log x$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 4, "`log` and `x`: {found:?}");
}

#[test]
fn rule_success_a_family_switch_changes_the_family() {
    // A letter's math code is class 7, the "variable" class: it takes the
    // family `\fam` names.  Family zero is cmr10 here and family six is not
    // loaded at all, so `\bf x` sets nothing.
    let Some(nodes) = set(r"$\bf x$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 0, "family six has no font: {found:?}");

    let Some(nodes) = set(r"$\rm x$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 1, "family zero is cmr10: {found:?}");
}

#[test]
fn rule_success_a_math_symbol_comes_from_plain() {
    // plain.tex's symbol table (plain.tex:929 and around) is a list of
    // `\mathchardef`s, so `\alpha` and `\beta` are ordinary math characters.
    let Some(nodes) = set(r"$\alpha+\beta$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 3, "alpha, plus and beta: {found:?}");
}

#[test]
fn rule_success_an_overbrace_is_one_atom() {
    // `\overbrace` (plain.tex:957) is a `\mathop` around a `\vbox` of a
    // brace fill, so the formula holds one atom.
    let Some(nodes) = set(r"$\overbrace{x}$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 1, "one atom: {list:?}");
    let mut found = Vec::new();
    glyphs(&list, &mut found);
    assert!(!found.is_empty(), "the brace and its body are set");
}

#[test]
fn a_not_keeps_the_symbol_it_precedes() {
    // `\not` is a symbol of its own (plain.tex:896), classed as a relation.
    let Some(nodes) = set(r"$\not=$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 2, "the slash and the equals: {found:?}");
}

#[test]
fn rule_success_a_text_symbol_is_a_math_char_in_a_box() {
    // plain.tex's `\mathhexbox` (plain.tex:671): `\dag` is `\mathchar"279`
    // set in a box, so it works in a formula too.
    let Some(nodes) = set(r"$\dag$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert_eq!(found.len(), 1, "one glyph: {found:?}");

    let Some(nodes) = set(r"\copyright") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&nodes, &mut found);
    assert!(!found.is_empty(), "the c and its ring: {found:?}");
}

#[test]
fn rule_success_a_math_code_gives_the_character_its_class() {
    // plain.tex's math-code table (plain.tex:30): `+` is class 2, so the
    // spacing table puts a medium space on each side of it.
    let Some(nodes) = set(r"$a+b$") else {
        return;
    };
    assert_eq!(spaces(&formula(&nodes)), 2, "{:?}", formula(&nodes));
}

#[test]
fn rule_success_a_bgroup_is_a_brace_in_a_formula() {
    // plain.tex's `\let\bgroup={` (plain.tex:517) is what lets a macro end a
    // group with `\egroup`, so a formula has to see both as braces.
    let Some(nodes) = set(r"$\bgroup a\egroup b$") else {
        return;
    };
    let list = formula(&nodes);
    assert_eq!(list.len(), 2, "the group and `b`: {list:?}");
    let mut found = Vec::new();
    glyphs(&list, &mut found);
    assert_eq!(found.len(), 2, "`a` and `b`: {found:?}");
}

#[test]
fn rule_success_a_prime_is_a_superscript() {
    // plain.tex's prime (plain.tex:735) is an active character whose meaning
    // opens a group with `\bgroup` and closes it with `\egroup`, so its
    // field is a level like any other.  The test's family 2 is cmr10, whose
    // character 0x30 is the prime slot.
    let Some(nodes) = set(r"$f'(x)$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    let chars: Vec<u32> = found.iter().map(|(_, ch)| *ch).collect();
    assert_eq!(
        chars,
        vec![
            u32::from(b'f'),
            0x30,
            u32::from(b'('),
            u32::from(b'x'),
            u32::from(b')')
        ]
    );
}

#[test]
fn rule_success_two_primes_are_two_fields() {
    let Some(nodes) = set(r"$f''$") else {
        return;
    };
    let mut found = Vec::new();
    glyphs(&formula(&nodes), &mut found);
    let primes = found.iter().filter(|(_, ch)| *ch == 0x30).count();
    assert_eq!(primes, 2, "both primes are set: {found:?}");
}

#[test]
fn rule_success_ifmmode_holds_in_a_formula() {
    // The mode tests read the expander's mode, which a math level sets
    // (tex.web:9885).
    let Some(it) = run(r"$\ifmmode\message{in}\else\message{out}\fi$") else {
        return;
    };
    assert_eq!(it.transcript(), "in");
}

#[test]
fn rule_success_everypar_runs_before_the_formula() {
    // `vmode+math_shift` backs the `$` up before `new_graf` (tex.web:21105),
    // so `\everypar` runs in the paragraph, not inside the formula.
    let Some(it) = run_in(
        r"\everypar{\ifmmode\message{math}\else\message{text}\fi}$x$",
        "vbox",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "text");
}

#[test]
fn rule_success_a_display_closes_with_two_dollars() {
    // The token that closes a display is one `$` already read plus one more,
    // so `$$x$$` is clean; reading two more would run past the closing pair.
    let Some(it) = run_in(r"$$x$$", "vbox") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// AVcenterGroupKeepsItsBox
// ----------------------------------------------------------------

#[test]
fn rule_success_a_vcenter_group_keeps_its_box() {
    // A \vcenter is a vcenter_noad, not an ord_noad, so braces around one
    // stay a sub_mlist and become an hbox (tex.web:22331).  Without the
    // braces the centered box is spliced straight into the formula.
    let Some(bare) = set(r"$\vcenter{\hbox{A}}$") else {
        return;
    };
    assert!(
        bare.iter().any(|n| matches!(n, Node::VList(_))),
        "the vcenter box is not directly in the formula: {bare:?}"
    );
    let Some(grouped) = set(r"${\vcenter{\hbox{A}}}$") else {
        return;
    };
    assert!(
        grouped.iter().any(|n| matches!(n, Node::HList(b)
            if b.list.iter().any(|m| matches!(m, Node::VList(_))))),
        "the group did not become an hbox around the vcenter: {grouped:?}"
    );
}

#[test]
fn rule_failure_a_vcenter_group_keeps_its_box_1() {
    // A single ordinary atom still loses its braces: no extra hbox appears.
    let Some(nodes) = set(r"${A}$") else {
        return;
    };
    assert!(
        !nodes.iter().any(
            |n| matches!(n, Node::HList(b) if b.list.iter().any(|m| matches!(m, Node::Glyph(_))))
        ),
        "an ordinary group was not flattened: {nodes:?}"
    );
}

#[test]
fn zz_debug_trailing_display_glue() {
    let src = r"\baselineskip=12pt \abovedisplayskip=10pt plus 2pt minus 5pt \belowdisplayskip=10pt plus 2pt minus 5pt \abovedisplayshortskip=0pt plus 3pt \belowdisplayshortskip=7pt plus 3pt minus 4pt ab$$y$$";
    if let Some(nodes) = vbox(src) {
        for (i, node) in nodes.iter().enumerate() {
            match node {
                Node::Glue(g) => println!(
                    "{i}: glue {} {:?}",
                    g.width,
                    g.name.map(|n| String::from_utf8_lossy(n).into_owned())
                ),
                other => println!("{i}: {:?}", std::mem::discriminant(other)),
            }
        }
    }
}

// AMiddleJoinsTheOpenPair / AMiddleWithoutAPairIsReported
// ----------------------------------------------------------------

#[test]
fn rule_success_a_middle_joins_the_open_pair() {
    // `\middle(` is a second delimiter inside the pair.  `(` already has a
    // \delcode in this harness, so the pair sizes it.
    let Some(nodes) = set(r"$\left( a \middle( b \right)$") else {
        return;
    };
    assert!(!nodes.is_empty(), "the pair set nothing: {nodes:?}");
    let Some(it) = run(r"$\left( a \middle( b \right)$") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_a_middle_joins_the_open_pair_1() {
    // No `\left` is open, so the delimiter does not join a pair.
    let Some(it) = run(r"$a \middle( b$") else {
        return;
    };
    let shown: Vec<String> = it
        .diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect();
    assert!(shown.iter().any(|d| d == "Extra \\middle"), "{shown:?}");
}

#[test]
fn rule_success_a_middle_without_a_pair_is_reported() {
    let Some(it) = run(r"$a \middle( b$") else {
        return;
    };
    let shown: Vec<String> = it
        .diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect();
    assert!(shown.iter().any(|d| d == "Extra \\middle"), "{shown:?}");
}

#[test]
fn rule_failure_a_middle_without_a_pair_is_reported_1() {
    let Some(it) = run(r"$\left( a \middle( b \right)$") else {
        return;
    };
    let shown: Vec<String> = it
        .diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect();
    assert!(!shown.iter().any(|d| d == "Extra \\middle"), "{shown:?}");
}

#[test]
fn rule_success_a_delimiter_is_a_character_of_its_small_family() {
    // `mmode+delim_num` (tex.web:21941) takes the small variant of the
    // 27-bit code: `\langle` is "426830A -- small family 2, small character
    // 0x68 -- so the math char is 0x268.  Dividing by 0x10000 instead of
    // 0x1000 read family 4, character 0x26, and nothing was drawn.
    let src = r#"$\delimiter"426830A$"#;
    let Some(nodes) = set(src) else {
        return;
    };
    let glyph = nodes
        .iter()
        .find_map(|node| match node {
            Node::Glyph(glyph) => Some(glyph),
            _ => None,
        })
        .expect("a glyph");
    assert_eq!(glyph.ch, 0x68);
}

// ----------------------------------------------------------------
// AFormulaNeedsItsMathFonts
// ----------------------------------------------------------------

#[test]
fn rule_success_a_formula_needs_its_math_fonts() {
    // `\\textfont2` must be a symbol font with 22 `\\fontdimen` values
    // (tex.web:22435); cmr10 has seven, so the formula is deleted with
    // TeX's message and an empty box is set in its place.
    let Some(it) = run(r"\textfont2=\tenrm $x$") else {
        return;
    };
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::MathFormulaDeleted { extension: false })),
        "{:?}",
        it.diagnostics()
    );
    let Some(nodes) = set(r"\textfont2=\tenrm $x$") else {
        return;
    };
    assert!(formula(&nodes).is_empty(), "the formula was dropped");
}

#[test]
fn rule_failure_a_formula_needs_its_math_fonts_1() {
    // Family 3 is the extension font, and it needs thirteen parameters
    // (tex.web:22445).  A short *symbol* font is reported before a short
    // extension font, so this one only says "extension".
    let Some(it) = run(r"\textfont3=\tenrm $x$") else {
        return;
    };
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::MathFormulaDeleted { extension: true })),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn rule_success_a_control_space_in_math_is_glue() {
    // `mmode+ex_space: goto append_normal_space` (tex.web:20054): the
    // control space is the font's inter-word space as a scaled-point glue
    // node, unlike a plain space token in math mode which is ignored.
    let Some(nodes) = set(r"$\ $") else {
        return;
    };
    let body = formula(&nodes);
    let glue = body
        .iter()
        .find_map(|node| match node {
            Node::Glue(glue) => Some(*glue),
            _ => None,
        })
        .expect("the control space appends a glue node");
    assert!(glue.width > 0, "the glue has the font's space width");
}

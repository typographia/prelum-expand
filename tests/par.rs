//! The paragraph builder: \par, the indent, the interline glue.
//!
//! Test names follow the obligations in spec/par.allium.

use prelum_box::{Dimensions, Node};
use prelum_expand::{DiagnosticKind, FontSource, Interpreter};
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

/// Run the body with cmr10 as \a and plain's paragraph parameters in force.
/// The eqtb starts as INITEX's does, so \hsize and \baselineskip are zero
/// until they are set.
fn par(body: &str) -> Option<Interpreter> {
    run_with_cmr10(&format!(
        r"\hsize=100pt \parindent=0pt \parfillskip=0pt plus 1fil \baselineskip=12pt \linepenalty=10 \clubpenalty=150 \widowpenalty=150 \font\a=cmr10 \a {body}"
    ))
}

#[test]
fn rule_success_the_last_paragraphs_line_count_is_prevgraf() {
    // Two lines on a 100pt measure, and \prevgraf reports them after \par.
    // Inside the paragraph it is still zero: TeX walks down to the nearest
    // vertical level, and the paragraph's own level has not finished
    // (tex.web:8505, 17283).
    let body = "A\\showthe\\prevgraf\\par\\showthe\\prevgraf";
    let src = format!(
        r"\hsize=100pt \parindent=0pt \parfillskip=0pt plus 1fil \baselineskip=12pt
          \tolerance=10000 \font\a=cmr10 \a {body}"
    );
    let Some(it) = run_with_cmr10(&src) else {
        return;
    };
    assert_eq!(it.transcript(), "> 0.\n> 1.\n");

    // And the listing prints it after \prevdepth.
    let Some(it) = par(r"A\par\showlists") else {
        return;
    };
    assert!(
        it.transcript().contains("prevdepth 0.0, prevgraf 1 line\n"),
        "{}",
        it.transcript()
    );
}

/// A character's metrics, straight from the metric file.
fn metrics(ch: u8) -> Dimensions {
    let bytes = std::fs::read(tfm_path()).expect("cmr10.tfm");
    let tfm = Tfm::parse(&bytes).expect("a valid TFM");
    let info = tfm.char_info(u16::from(ch)).expect("the character exists");
    Dimensions::new(info.width, info.height, info.depth)
}

fn list_of(it: &Interpreter, n: u16) -> &[Node] {
    match it.expander().eqtb().box_register(n).expect("a box") {
        Node::HList(b) => &b.list,
        Node::VList(b) => &b.list,
        other => panic!("register {n} does not hold a box: {other:?}"),
    }
}

/// The boxes on a vertical list, in order.
fn boxes_of(nodes: &[Node]) -> Vec<&[Node]> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::HList(b) => Some(&b.list[..]),
            Node::VList(b) => Some(&b.list[..]),
            _ => None,
        })
        .collect()
}

/// The first rule anywhere in a box tree.
fn find_rule(nodes: &[Node]) -> Option<&prelum_box::Rule> {
    nodes.iter().find_map(|n| match n {
        Node::Rule(r) => Some(r),
        Node::HList(b) => find_rule(&b.list),
        Node::VList(b) => find_rule(&b.list),
        _ => None,
    })
}

/// The number of empty (null) discretionaries anywhere in a box tree.
fn null_discretionaries(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            Node::Discretionary(d)
                if d.pre.is_empty() && d.post.is_empty() && d.replace.is_empty() =>
            {
                1
            }
            Node::HList(b) => null_discretionaries(&b.list),
            Node::VList(b) => null_discretionaries(&b.list),
            Node::Ins(ins) => null_discretionaries(&ins.list),
            _ => 0,
        })
        .sum()
}

#[test]
fn a_paragraph_ligature_ending_in_the_hyphen_char_gets_a_null_discretionary() {
    // TeX wrapup inserts an empty discretionary after a hyphen character or
    // a ligature whose last component is the hyphen char (tex.web:20182);
    // `--` and `---` ligate to glyphs whose last component is `-`.  Inside
    // an \hbox (restricted horizontal mode) no discretionary is inserted.
    let Some(it) = par(
        r"\hyphenchar\a=45 \setbox0=\vbox{\noindent ---\par} \setbox1=\vbox{\noindent --\par} \setbox2=\hbox{---} \setbox3=\hbox{--}",
    ) else {
        return;
    };
    assert_eq!(null_discretionaries(list_of(&it, 0)), 1);
    assert_eq!(null_discretionaries(list_of(&it, 1)), 1);
    assert_eq!(null_discretionaries(list_of(&it, 2)), 0);
    assert_eq!(null_discretionaries(list_of(&it, 3)), 0);
}

/// The glyphs on a horizontal list, in order.
fn glyphs(nodes: &[Node]) -> Vec<u8> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Glyph(g) => Some(g.ch as u8),
            _ => None,
        })
        .collect()
}

/// A compact \showbox, for failure messages.
fn dump(it: &Interpreter, n: u16) -> String {
    let mut out = String::new();
    show(list_of(it, n), 0, &mut out);
    out
}

fn show(nodes: &[Node], depth: usize, out: &mut String) {
    use std::fmt::Write;
    let pad = "  ".repeat(depth);
    for node in nodes {
        match node {
            Node::HList(b) => {
                let _ = writeln!(
                    out,
                    "{pad}hbox({}+{})x{}",
                    b.dims.height, b.dims.depth, b.dims.width
                );
                show(&b.list, depth + 1, out);
            }
            Node::VList(b) => {
                let _ = writeln!(
                    out,
                    "{pad}vbox({}+{})x{}",
                    b.dims.height, b.dims.depth, b.dims.width
                );
                show(&b.list, depth + 1, out);
            }
            Node::Glyph(g) => {
                let _ = writeln!(out, "{pad}{}", char::from(g.ch as u8));
            }
            Node::Ligature(l) => {
                let components: String = l.components.iter().map(|&c| char::from(c)).collect();
                let _ = writeln!(
                    out,
                    "{pad}{} (ligature {components})",
                    char::from(l.ch as u8)
                );
            }
            Node::Word(w) => {
                let text: String = w.chars.iter().filter_map(|&c| char::from_u32(c)).collect();
                let _ = writeln!(out, "{pad}{text}");
            }
            Node::Glue(g) => {
                let _ = writeln!(
                    out,
                    "{pad}glue {} plus {} minus {}",
                    g.width, g.stretch, g.shrink
                );
            }
            Node::Kern(w) => {
                let _ = writeln!(out, "{pad}kern {w}");
            }
            Node::Penalty(p) => {
                let _ = writeln!(out, "{pad}penalty {p}");
            }
            Node::Rule(r) => {
                let _ = writeln!(out, "{pad}rule {}", r.dims.width);
            }
            Node::Discretionary(d) => {
                let _ = writeln!(out, "{pad}discretionary");
                show(&d.pre, depth + 1, out);
            }
            Node::Ins(ins) => {
                let _ = writeln!(out, "{pad}insert {}", ins.class);
                show(&ins.list, depth + 1, out);
            }
            Node::Leaders(l) => {
                let _ = writeln!(out, "{pad}leaders");
                show(std::slice::from_ref(&l.leader), depth + 1, out);
            }
            Node::Mark(_) => {
                let _ = writeln!(out, "{pad}mark");
            }
            Node::Special(_) => {
                let _ = writeln!(out, "{pad}special");
            }
            Node::SavePos => {
                let _ = writeln!(out, "{pad}savepos");
            }
            Node::Math(m) => {
                let _ = writeln!(out, "{pad}{}", if m.before { "mathon" } else { "mathoff" });
            }
            Node::Dir(kind) => {
                let _ = writeln!(out, "{pad}{}", kind.name());
            }
            Node::Adjust(_) => {
                let _ = writeln!(out, "{pad}vadjust");
            }
            Node::Write(_) => {
                let _ = writeln!(out, "{pad}write");
            }
            Node::Tag(id) => {
                let _ = writeln!(out, "{pad}tag{id}");
            }
        }
    }
}

// ----------------------------------------------------------------
// AVerticalCharacterStartsAParagraph
// ----------------------------------------------------------------

#[test]
fn rule_success_a_vertical_character_starts_a_paragraph() {
    let Some(it) = par(r"\setbox0=\vbox{a}") else {
        return;
    };
    let list = list_of(&it, 0);
    assert_eq!(list.len(), 1, "{}", dump(&it, 0));
    match &list[0] {
        Node::HList(b) => assert_eq!(glyphs(&b.list), vec![b'a'], "{}", dump(&it, 0)),
        other => panic!("the paragraph is not an hbox: {other:?}"),
    }
}

#[test]
fn rule_failure_a_vertical_character_starts_a_paragraph_1() {
    // The rule needs vertical mode.  A character in horizontal mode joins the
    // paragraph that is already open instead of starting another.
    let Some(it) = par(r"\setbox0=\vbox{a a}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'a', b'a'], "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// AParagraphStartsWithItsEverypar
// ----------------------------------------------------------------

#[test]
fn rule_success_a_paragraph_starts_with_its_everypar() {
    // \everypar is expanded before the character that opened the paragraph,
    // so the line reads AB and not BA.
    let Some(it) = par(r"\everypar{A}\setbox0=\vbox{B}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'A', b'B'], "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_paragraph_starts_with_its_everypar_1() {
    // The rule needs a non-empty \everypar: with none the paragraph is what
    // was written and nothing else.
    let Some(it) = par(r"\everypar{}\setbox0=\vbox{B}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'B'], "{}", dump(&it, 0));
}

#[test]
fn an_unhcopy_in_vertical_mode_reads_everypar_before_the_box() {
    // `vmode+un_hbox` backs the token up and starts the paragraph
    // (tex.web:21105), so \everypar runs before the box is unboxed.  The
    // LaTeX paragraph hooks rely on that order: they take the indent box out
    // of the empty list before the unboxed material lands in it.
    let Some(it) = par(r"\everypar{A}\setbox0=\hbox{B}\setbox2=\vbox{\unhcopy0}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 2));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 2));
    assert_eq!(glyphs(boxes[0]), vec![b'A', b'B'], "{}", dump(&it, 2));
}

#[test]
fn a_char_in_vertical_mode_reads_everypar_before_the_character() {
    // `vmode+char_num` back_inputs the command and starts the paragraph
    // (tex.web:21104); the number is scanned after \everypar has run.
    let Some(it) = par(r"\everypar{A}\setbox0=\vbox{\char`B}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'A', b'B'], "{}", dump(&it, 0));
}

#[test]
fn an_everypar_that_ends_the_paragraph_drops_its_character() {
    // The starting character follows the \everypar, so an \everypar that
    // ends the paragraph drops it: "BC" makes two paragraphs, and neither
    // holds a B or a C (pdftex's transcript).
    let Some(it) = par(r"\def\gobble#1{}\everypar{A\par\gobble}\setbox0=\vbox{BC}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 2, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'A'], "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[1]), vec![b'A'], "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// AParagraphEndsAtPar
// ----------------------------------------------------------------

#[test]
fn rule_success_a_paragraph_ends_at_par() {
    let Some(it) = par(r"\setbox0=\vbox{a\par b}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 2, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'a'], "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[1]), vec![b'b'], "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_paragraph_ends_at_par_1() {
    // The rule needs horizontal mode.  In vertical mode \par has nothing to
    // end, so the second one adds no box.
    let Some(it) = par(r"\setbox0=\vbox{a\par\par}") else {
        return;
    };
    assert_eq!(boxes_of(list_of(&it, 0)).len(), 1, "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// InterlineGlueKeepsTheBaselinesApart
// ----------------------------------------------------------------

#[test]
fn rule_success_interline_glue_keeps_the_baselines_apart() {
    let Some(it) = par(r"\hsize=20pt \rightskip=0pt plus 1fil \setbox0=\vbox{aa aa aa}") else {
        return;
    };
    let list = list_of(&it, 0);
    let glue = list
        .iter()
        .find_map(|n| match n {
            Node::Glue(g) => Some(g),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no interline glue: {}", dump(&it, 0)));
    // append_to_vlist: \baselineskip - prevdepth - height (tex.web:13318).
    let a = metrics(b'a');
    assert_eq!(
        glue.width,
        12 * 65_536 - a.depth - a.height,
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn rule_failure_interline_glue_keeps_the_baselines_apart_1() {
    // The rule needs a previous depth.  A rule on a vertical list sets
    // \prevdepth to ignore_depth (tex.web:20519), so the box after it takes
    // only the \parskip, never the baseline glue.
    let Some(it) = par(r"\setbox0=\vbox{a\hrule b}") else {
        return;
    };
    let list = list_of(&it, 0);
    let at = list
        .iter()
        .position(|n| matches!(n, Node::Rule(_)))
        .unwrap_or_else(|| panic!("no rule: {}", dump(&it, 0)));
    let glues = list[at + 1..]
        .iter()
        .filter(|n| matches!(n, Node::Glue(_)))
        .count();
    assert_eq!(glues, 1, "the \\parskip and no more: {}", dump(&it, 0));
}

// ----------------------------------------------------------------
// Behaviour
// ----------------------------------------------------------------

#[test]
fn the_breaks_match_pdftex() {
    let Some(it) = par(r"\setbox0=\vbox{a b c d e f g h i j k l m n o p q r s t u}") else {
        return;
    };
    let list = list_of(&it, 0);
    let boxes = boxes_of(list);
    assert_eq!(boxes.len(), 2, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]).len(), 13, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[1]).len(), 8, "{}", dump(&it, 0));
    // \clubpenalty + \widowpenalty between the two lines (tex.web:17449).
    assert!(
        list.iter().any(|n| matches!(n, Node::Penalty(300))),
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn an_empty_paragraph_is_dropped() {
    let Some(it) = par(r"\setbox0=\vbox{\noindent\par}") else {
        return;
    };
    assert!(list_of(&it, 0).is_empty(), "{}", dump(&it, 0));
}

#[test]
fn a_noindent_paragraph_has_no_indent_box() {
    let Some(it) = par(r"\parindent=20pt \setbox0=\vbox{\noindent a}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes[0]), vec![b'a'], "{}", dump(&it, 0));
}

#[test]
fn an_indented_paragraph_starts_with_the_indent() {
    let Some(it) = par(r"\parindent=20pt \setbox0=\vbox{a}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    match &boxes[0][0] {
        Node::HList(b) => assert_eq!(b.dims.width, 20 * 65_536, "{}", dump(&it, 0)),
        other => panic!("the indent is not an hbox: {other:?}"),
    }
}

#[test]
fn an_hrule_ends_the_paragraph_first() {
    let Some(it) = par(r"\setbox0=\vbox{a\hrule b}") else {
        return;
    };
    let list = list_of(&it, 0);
    let at = list
        .iter()
        .position(|n| matches!(n, Node::Rule(_)))
        .unwrap_or_else(|| panic!("no rule: {}", dump(&it, 0)));
    assert_eq!(boxes_of(&list[..at]).len(), 1, "{}", dump(&it, 0));
    assert_eq!(boxes_of(&list[at..]).len(), 1, "{}", dump(&it, 0));
}

#[test]
fn a_vrule_in_vertical_mode_starts_a_paragraph() {
    let Some(it) = par(r"\setbox0=\vbox{\vrule width 5pt height 5pt}") else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 1, "{}", dump(&it, 0));
    assert!(
        boxes[0].iter().any(|n| matches!(n, Node::Rule(_))),
        "the rule is not in a paragraph: {}",
        dump(&it, 0)
    );
}

// AVruleIsReadAgainAfterEverypar
// ----------------------------------------------------------------

#[test]
fn rule_success_a_vrule_is_read_again_after_everypar() {
    // vmode+vrule backs the token up and starts a paragraph, so the rule is
    // read after \everypar's tokens: scan_rule_spec sees its dimensions, not
    // the \relax that \everypar inserted (tex.web:21104).
    let Some(it) = par(r"\everypar{\relax}\setbox0=\vbox{\vrule width 5pt height 5pt}") else {
        return;
    };
    let rule = find_rule(list_of(&it, 0)).unwrap_or_else(|| panic!("no rule: {}", dump(&it, 0)));
    assert_eq!(rule.dims.width, 5 * 65_536, "{}", dump(&it, 0));
    assert_eq!(rule.dims.height, 5 * 65_536, "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_vrule_is_read_again_after_everypar_1() {
    // With an empty \everypar there is nothing to get ahead of the rule, and
    // it still takes its dimensions where it stands.
    let Some(it) = par(r"\everypar{}\setbox0=\vbox{\vrule width 5pt height 5pt}") else {
        return;
    };
    let rule = find_rule(list_of(&it, 0)).unwrap_or_else(|| panic!("no rule: {}", dump(&it, 0)));
    assert_eq!(rule.dims.width, 5 * 65_536, "{}", dump(&it, 0));
    assert_eq!(rule.dims.height, 5 * 65_536, "{}", dump(&it, 0));
}

#[test]
fn a_hyphenated_line_ends_with_the_hyphen() {
    let Some(it) = run_with_cmr10(
        r"\defaulthyphenchar=45 \patterns{aa1aa} \hsize=60pt \parindent=0pt \parfillskip=0pt plus 1fil \font\a=cmr10 \a \setbox0=\vbox{aaaa aaaa aaaa}",
    ) else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert!(
        boxes.len() >= 2,
        "the paragraph did not break: {}",
        dump(&it, 0)
    );
    assert_eq!(
        glyphs(boxes[0]).last().copied(),
        Some(b'-'),
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn an_explicit_hyphen_is_a_breakpoint() {
    // `wrapup`'s `ins_disc` (tex.web:20182): a typed hyphen is a break
    // opportunity, and the hyphen stays at the end of the line.  Nothing
    // here is hyphenated by pattern, so this break is the only one there is.
    let Some(it) = run_with_cmr10(
        // plain's \tolerance of 200 rejects a line with no stretch, so ask
        // for the loose pass explicitly: this test is about the typed hyphen
        // being a breakpoint, not about the default tolerance.
        r"\defaulthyphenchar=45 \hsize=20pt \tolerance=10000 \parindent=0pt \parfillskip=0pt plus 1fil \font\a=cmr10 \a \setbox0=\vbox{xx-yy}",
    ) else {
        return;
    };
    let boxes = boxes_of(list_of(&it, 0));
    assert_eq!(boxes.len(), 2, "the hyphen was not a breakpoint: {}", dump(&it, 0));
    assert_eq!(
        glyphs(boxes[0]).last().copied(),
        Some(b'-'),
        "{}",
        dump(&it, 0)
    );
    assert_eq!(glyphs(boxes[1]).first().copied(), Some(b'y'), "{}", dump(&it, 0));
}

#[test]
fn a_hyphen_in_an_hbox_is_not_a_breakpoint() {
    // The same rule is off in restricted horizontal mode (tex.web:20164),
    // so an `\hbox` keeps its hyphen as a plain character.
    let Some(it) = par(r"\setbox0=\hbox{xx-yy}") else {
        return;
    };
    let has_disc = list_of(&it, 0)
        .iter()
        .any(|n| matches!(n, Node::Discretionary(_)));
    assert!(!has_disc, "a discretionary in an \\hbox: {}", dump(&it, 0));
}

#[test]
fn a_paragraph_after_another_takes_the_parskip() {
    // \parskip separates the paragraphs, and it is followed by the baseline
    // glue, which still knows the depth of the last line (tex.web:21120).
    let Some(it) = par(r"\parskip=10pt \setbox0=\vbox{a\par b}") else {
        return;
    };
    let list = list_of(&it, 0);
    assert!(
        matches!(list.first(), Some(Node::HList(_))),
        "a \\parskip opened the box: {}",
        dump(&it, 0)
    );
    let glues: Vec<_> = list
        .iter()
        .filter_map(|n| match n {
            Node::Glue(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(
        glues.len(),
        2,
        "one \\parskip and one baseline: {}",
        dump(&it, 0)
    );
    assert_eq!(glues[0].width, 10 * 65_536, "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// AParagraphsGlueHasFiniteShrink
// ----------------------------------------------------------------

#[test]
fn rule_success_a_paragraphs_glue_has_finite_shrink() {
    // `check_shrinkage` (tex.web:16281) complains once per paragraph, not
    // once per glue, and makes the shrink finite so the lines can be chosen.
    let Some(it) = par(r"A\hskip 0pt minus 1fil B\hskip 0pt minus 2fil C\par") else {
        return;
    };
    let count = it
        .diagnostics()
        .iter()
        .filter(|d| matches!(d.kind, DiagnosticKind::InfiniteShrinkageInParagraph))
        .count();
    assert_eq!(count, 1, "{:?}", it.diagnostics());
}

#[test]
fn rule_success_looseness_reaches_the_paragraph_breaker() {
    let words = [
        "aaa", "bbb", "ccc", "ddd", "eee", "fff", "ggg", "hhh", "iii", "jjj", "kkk",
        "lll", "mmm", "nnn",
    ];
    let body: Vec<&str> = (0..140).map(|i| words[i % words.len()]).collect();
    let src = format!(
        "\\hsize=120pt \\parindent=0pt \\parfillskip=0pt plus 1fil \
         \\baselineskip=12pt \\tolerance=10000 \\pretolerance=100 \
         \\font\\a=cmr10 \\a \\looseness=2 {}\\par\\message{{PG=\\the\\prevgraf}}",
        body.join(" ")
    );
    let Some(it) = run_with_cmr10(&src) else {
        return;
    };
    assert!(
        it.transcript().contains("PG=22"),
        "looseness should add two lines: {}",
        it.transcript()
    );
}

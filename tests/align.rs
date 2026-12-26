//! Alignments: `\halign` and `\valign`.
//!
//! Test names follow the obligations in spec/align.allium.

use prelum_box::{Dimensions, Node};
use prelum_expand::{DiagnosticKind, FontSource, Interpreter, Meaning};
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

/// Run with cmr10 as `\a` and the parameters a plain alignment needs.
fn par(body: &str) -> Option<Interpreter> {
    run_with_cmr10(&format!(
        r"\hsize=100pt \parindent=0pt \parfillskip=0pt plus 1fil \baselineskip=12pt \tabskip=0pt \font\a=cmr10 \a {body}"
    ))
}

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

fn dims_of(it: &Interpreter, n: u16) -> Dimensions {
    match it.expander().eqtb().box_register(n).expect("a box") {
        Node::HList(b) => b.dims,
        Node::VList(b) => b.dims,
        other => panic!("register {n} does not hold a box: {other:?}"),
    }
}

/// The boxes on a list, in order.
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

fn glyphs(nodes: &[Node]) -> Vec<u8> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Glyph(g) => Some(g.ch as u8),
            _ => None,
        })
        .collect()
}

/// The alignment's list: its rows are spliced into the `\vbox`, not packed
/// into one box, so the list itself is the alignment.
fn alignment(it: &Interpreter) -> &[Node] {
    list_of(it, 0)
}

fn has_diag(it: &Interpreter, want: fn(&DiagnosticKind) -> bool) -> bool {
    it.diagnostics().iter().any(|d| want(&d.kind))
}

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
// AnAlignmentStartsAtHalignOrValign
// ----------------------------------------------------------------

#[test]
fn rule_success_a_valign_in_vertical_mode_starts_a_paragraph() {
    // `vmode+valign` is in the list that puts the token back and starts a
    // paragraph (tex.web:21104); the second reading sees `hmode+valign`.
    // Dropping the token instead leaves the preamble as text and every
    // `\cr` in it misplaced.
    let Some(it) = par(r"\valign{a#\cr\hbox{x}\cr}") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_success_an_alignment_starts_at_halign_or_valign() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr b\cr}}") else {
        return;
    };
    assert_eq!(boxes_of(alignment(&it)).len(), 2, "{}", dump(&it, 0));
    let Some(it) = par(r"\setbox0=\hbox{\valign{#\cr a\cr b\cr}}") else {
        return;
    };
    assert_eq!(boxes_of(alignment(&it)).len(), 2, "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// ThePreambleIsScannedIntoColumns
// ----------------------------------------------------------------

#[test]
fn rule_success_the_preamble_is_scanned_into_columns() {
    // The u template goes before the entry and the v template after it.
    let Some(it) = par(r"\setbox0=\vbox{\halign{a#b\cr c\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    assert_eq!(rows.len(), 1, "{}", dump(&it, 0));
    let entry = boxes_of(rows[0]);
    assert_eq!(glyphs(entry[0]), vec![b'a', b'c', b'b'], "{}", dump(&it, 0));
}

#[test]
fn rule_failure_the_preamble_is_scanned_into_columns_1() {
    // With no alignment open, a # is not a template marker.
    let Some(it) = par(r"\setbox0=\vbox{a#b}") else {
        return;
    };
    let rows = boxes_of(list_of(&it, 0));
    assert_eq!(rows.len(), 1, "{}", dump(&it, 0));
    assert_eq!(glyphs(rows[0]), vec![b'a', b'b'], "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// ATabMarkEndsAColumn
// ----------------------------------------------------------------

#[test]
fn rule_success_a_tab_mark_ends_a_column() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#& #\cr a&b\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    assert_eq!(boxes_of(rows[0]).len(), 2, "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_tab_mark_ends_a_column_1() {
    // Outside an alignment a tab mark is misplaced, and is not a column.
    let Some(it) = par(r"\setbox0=\vbox{a&b}") else {
        return;
    };
    assert!(
        has_diag(&it, |d| matches!(d, DiagnosticKind::MisplacedAlignmentTab)),
        "no diagnostic: {}",
        dump(&it, 0)
    );
    let rows = boxes_of(list_of(&it, 0));
    assert_eq!(glyphs(rows[0]), vec![b'a', b'b'], "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// ALeadingTabStartsThePeriodicPart
// ----------------------------------------------------------------

#[test]
fn rule_success_a_leading_tab_starts_the_periodic_part_1() {
    // Scanning a template records the tabskip in force after its \tabskip
    // assignments as the glue following that column (tex.web:15382, 15422).
    // Repeating the periodic preamble therefore repeats each column's own
    // after-skip, not one trailing skip shared by every extra column.
    let Some(it) = par(
        r"\setbox0=\vbox{\halign{&A#\tabskip=2pt&B#\tabskip=5pt\cr a&b&c&d&e\cr}}",
    ) else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    assert_eq!(rows.len(), 1, "{}", dump(&it, 0));
    let widths = glue_widths(rows[0]);
    assert_eq!(
        widths,
        vec![
            0,
            2 * 65_536,
            5 * 65_536,
            2 * 65_536,
            5 * 65_536,
            2 * 65_536,
        ],
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn rule_success_an_unused_column_zeroes_its_following_tabskip() {
    // A one-cell row in a periodic two-column preamble (amsmath's aligned)
    // leaves the second column empty; its trailing \tabskip must not widen
    // the alignment (tex.web:15804).
    let Some(it) = par(
        r"\setbox1=\hbox{\a a}%
          \setbox0=\vbox{\halign{&#\tabskip=0pt&#\tabskip=10pt\cr a\cr}}",
    ) else {
        return;
    };
    assert_eq!(
        dims_of_box(alignment(&it), 0),
        dims_of(&it, 1).width,
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn rule_success_an_overfull_alignment_prints_its_unset_preamble() {
    let Some(it) = par(
        r"\showboxdepth=3 \showboxbreadth=99\
          \setbox0=\vbox{\halign to 10pt{\kern20pt#\cr x\cr}}",
    ) else {
        return;
    };
    let text = it.transcript();
    assert!(
        text.contains("Overfull \\hbox (15.2778pt too wide) in alignment at lines"),
        "{text}"
    );
    assert!(text.contains("\\unsetbox(0.0+0.0)x25.2778"), "{text}");
}

#[test]
fn rule_success_the_periodic_part_repeats_column_by_column() {
    // The empty template in the middle marks where the loop starts.  The
    // columns after the last repeat the tail C, D in turn -- not C forever,
    // which would run the column counter past the row.
    let Some(it) = par(r"\setbox0=\vbox{\halign{A#&B#&&C#&D#\cr 1&2&3&4&5&6&7&8&9&10\cr}}")
    else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    let letters: Vec<u8> = boxes_of(rows[0])
        .iter()
        .filter_map(|entry| glyphs(entry).first().copied())
        .collect();
    assert_eq!(letters, b"ABCDCDCDCD", "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// AUtemplateEndsByRunningOut
// ----------------------------------------------------------------

#[test]
fn rule_success_a_utemplate_ends_by_running_out() {
    // A look-ahead inside the u template must see the entry's first token,
    // not a marker the engine inserted to find the template's end:
    // `\pgf@matrix@startcell` tests whether an entry is empty this way.
    let Some(it) = par(
        r"\def\look{\futurelet\next\report}%
          \def\report{\ifx\next x\message{[cell]}\else\message{[other]}\fi}%
          \setbox0=\vbox{\halign{\look#\cr x\cr}}",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "[cell]");
}

// ----------------------------------------------------------------
// ACarriageReturnEndsARow
// ----------------------------------------------------------------

#[test]
fn rule_success_a_carriage_return_ends_a_row() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr b\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    assert_eq!(rows.len(), 2, "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes_of(rows[0])[0]), vec![b'a'], "{}", dump(&it, 0));
    assert_eq!(glyphs(boxes_of(rows[1])[0]), vec![b'b'], "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_carriage_return_ends_a_row_1() {
    let Some(it) = par(r"\setbox0=\vbox{a\cr b}") else {
        return;
    };
    assert!(
        has_diag(&it, |d| {
            matches!(d, DiagnosticKind::MisplacedAlignCommand { .. })
        }),
        "no diagnostic: {}",
        dump(&it, 0)
    );
}

// ----------------------------------------------------------------
// AnOmittedEntryUsesNoTemplate
// ----------------------------------------------------------------

#[test]
fn rule_success_an_omitted_entry_uses_no_template() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{x#y& #\cr \omit a&b\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    let entry = boxes_of(rows[0]);
    // The `\omit` drops both `x` and `y`.
    assert_eq!(glyphs(entry[0]), vec![b'a'], "{}", dump(&it, 0));
    assert_eq!(glyphs(entry[1]), vec![b'b'], "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// ASpanMergesColumns
// ----------------------------------------------------------------

#[test]
fn rule_success_a_span_merges_columns() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#& #\cr a&b\cr \span a&b\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    // The spanned row has a blank box where the second column would be.
    let entry = boxes_of(rows[1]);
    assert_eq!(entry.len(), 2, "{}", dump(&it, 0));
    assert!(entry[1].is_empty(), "{}", dump(&it, 0));
    assert_eq!(
        dims_of_box(rows[1], 1),
        metrics(b'b').width,
        "{}",
        dump(&it, 0)
    );
}

/// The width of the `i`-th box on a list.
fn dims_of_box(nodes: &[Node], i: usize) -> i32 {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::HList(b) => Some(b.dims.width),
            Node::VList(b) => Some(b.dims.height),
            _ => None,
        })
        .nth(i)
        .expect("the box exists")
}

// ----------------------------------------------------------------
// ANoalignLeavesTheRow
// ----------------------------------------------------------------

#[test]
fn rule_success_a_noalign_leaves_the_row() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr \noalign{\hrule} b\cr}}") else {
        return;
    };
    let list = alignment(&it);
    assert!(
        list.iter().any(|n| matches!(n, Node::Rule(_))),
        "{}",
        dump(&it, 0)
    );
    // The rule comes between the two rows.
    let at = list
        .iter()
        .position(|n| matches!(n, Node::Rule(_)))
        .unwrap();
    assert_eq!(boxes_of(&list[..at]).len(), 1, "{}", dump(&it, 0));
    assert_eq!(boxes_of(&list[at..]).len(), 1, "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// TheColumnsAreAsWideAsTheirWidestEntry
// ----------------------------------------------------------------

#[test]
fn rule_success_the_columns_are_as_wide_as_their_widest_entry() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr cc\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    let wide = 2 * metrics(b'c').width;
    // Both entries are as wide as the wider of them.
    assert_eq!(dims_of_box(rows[0], 0), wide, "{}", dump(&it, 0));
    assert_eq!(dims_of_box(rows[1], 0), wide, "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// ASpannedEntrySetsItsColumns
// ----------------------------------------------------------------

#[test]
fn rule_success_a_spanned_entry_sets_its_columns() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#& #\cr a&b\cr \span a&b\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    // The spanned entry's box is as wide as the column it starts in; the
    // blank box after it accounts for the column it covers.
    assert_eq!(
        dims_of_box(rows[1], 0),
        dims_of_box(rows[0], 0),
        "{}",
        dump(&it, 0)
    );
    let total: i32 = alignment(&it)
        .iter()
        .filter_map(|n| match n {
            Node::HList(b) => Some(b.dims.width),
            _ => None,
        })
        .max()
        .expect("a row");
    // Both columns are as wide as the wider entry, `b`.
    assert_eq!(total, 2 * metrics(b'b').width, "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_spanned_entry_sets_its_columns_1() {
    // Without `\span`, an entry is only as wide as its own column.
    let Some(it) = par(r"\setbox0=\vbox{\halign{#&#\cr a&b\cr}}") else {
        return;
    };
    let rows = boxes_of(alignment(&it));
    assert_eq!(
        dims_of_box(rows[0], 0),
        metrics(b'a').width,
        "{}",
        dump(&it, 0)
    );
}

// ----------------------------------------------------------------
// ARunningRuleSpansTheAlignment
// ----------------------------------------------------------------

#[test]
fn rule_success_a_running_rule_spans_the_alignment() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr \noalign{\hrule} b\cr}}") else {
        return;
    };
    let list = alignment(&it);
    let rule = list
        .iter()
        .find_map(|n| match n {
            Node::Rule(r) => Some(r.dims.width),
            _ => None,
        })
        .expect("a rule");
    assert_eq!(rule, metrics(b'b').width, "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_running_rule_spans_the_alignment_1() {
    // A rule with an explicit width keeps it.
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr \noalign{\hrule width 5pt} b\cr}}")
    else {
        return;
    };
    let list = alignment(&it);
    let rule = list
        .iter()
        .find_map(|n| match n {
            Node::Rule(r) => Some(r.dims.width),
            _ => None,
        })
        .expect("a rule");
    assert_eq!(rule, 5 * 65_536, "{}", dump(&it, 0));
}

// ----------------------------------------------------------------
// TheAlignmentEndsAtTheClosingBrace
// ----------------------------------------------------------------

#[test]
fn rule_success_the_alignment_ends_at_the_closing_brace() {
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr}}") else {
        return;
    };
    let dims = dims_of(&it, 0);
    assert_eq!(dims.width, metrics(b'a').width, "{}", dump(&it, 0));
    assert_eq!(boxes_of(alignment(&it)).len(), 1, "{}", dump(&it, 0));
}

#[test]
fn rule_failure_the_alignment_ends_at_the_closing_brace_1() {
    // A closing brace with no alignment open is an extra brace, and the
    // material before it is untouched.
    let Some(it) = par(r"\setbox0=\vbox{a} }") else {
        return;
    };
    assert!(
        has_diag(&it, |d| matches!(d, DiagnosticKind::TooManyRightBraces)),
        "no diagnostic: {}",
        dump(&it, 0)
    );
}

#[test]
fn rule_success_a_preamble_character_comes_through_its_meaning() {
    // `\let\sharp=#` makes a control sequence whose meaning is the
    // character; the preamble has to see the character (get_token,
    // tex.web:15441).  LaTeX builds \@sharp this way for array's preamble.
    let Some(it) = par(r"\let\sharp=# \setbox0=\vbox{\halign{\sharp\cr a\cr}}") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let rows = boxes_of(alignment(&it));
    assert_eq!(rows.len(), 1, "{}", dump(&it, 0));
    assert!(dump(&it, 0).contains('a'), "{}", dump(&it, 0));
}

#[test]
fn rule_failure_a_preamble_character_comes_through_its_meaning_1() {
    // A control sequence that means something else is just a preamble token;
    // it supplies no `#`, so the template is missing one.
    let Some(it) = par(r"\def\z{x}\setbox0=\vbox{\halign{\z\cr a\cr}}") else {
        return;
    };
    assert!(
        has_diag(&it, |d| matches!(d, DiagnosticKind::MissingSharpInPreamble)),
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn rule_success_a_leading_tab_starts_the_periodic_part() {
    // The tab at the start of the first template starts the periodic part
    // and scanning continues after it; when the columns run out they repeat
    // from there, so three entries fit a two-column preamble
    // (tex.web:15466).  amsmath's `\span\preamble` begins with `&`.
    let Some(it) = par(r"\setbox0=\vbox{\halign{&x#&y#\cr a&b&c\cr}}") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let rows = boxes_of(alignment(&it));
    assert_eq!(rows.len(), 1, "{}", dump(&it, 0));
    assert_eq!(boxes_of(rows[0]).len(), 3, "{}", dump(&it, 0));
}

#[test]
fn rule_success_an_alignment_ends_with_its_group() {
    // `\halign\bgroup...\egroup` is the form LaTeX's environments use;
    // `\egroup` is a character meaning, and the alignment must see it as
    // its closing brace.
    let Some(it) = par(r"\setbox0=\vbox{\halign\bgroup#\cr x\cr\egroup}\showthe\wd0") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    // Without a `to`, the alignment is as wide as its one entry.
    assert!(
        it.transcript().contains("> 5.2778pt."),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_success_an_alignment_uses_its_spec_for_width_not_height() {
    // `\halign to 100pt` makes the rows 100pt wide; it does not make the
    // alignment 100pt tall.  Packing the row stack to the spec would read
    // that 100pt as a height.
    let Some(it) = par(r"\setbox0=\vbox{\halign to 100pt{#\cr x\cr}}\showthe\wd0\showthe\ht0")
    else {
        return;
    };
    let shown = it.transcript();
    assert!(shown.contains("> 100.0pt."), "{shown}");
    // The row is one x high (cmr10's 4.30554pt), not 100pt.
    assert!(shown.contains("> 4.30554pt."), "{shown}");
}

// ANestedAlignmentRestoresTheAlignState
// ----------------------------------------------------------------

#[test]
fn rule_success_a_nested_alignment_restores_the_align_state() {
    // A \halign inside a \vbox inside an outer alignment's cell: closing the
    // inner one must give the outer its align_state back, or the `&` after
    // the \vbox is reported as a misplaced tab and the second column is lost.
    let Some(it) = par(
        r"\setbox0=\vbox{\halign{\hfil#\hfil&\hfil#\hfil\cr \vbox{\halign{#\cr x\cr}} & y\cr}}",
    ) else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let shown = dump(&it, 0);
    assert!(shown.contains('x') && shown.contains('y'), "{shown}");
}

#[test]
fn rule_failure_a_nested_alignment_restores_the_align_state_1() {
    // With no enclosing alignment there is no outer state to restore, and a
    // \halign in a \vbox still sets its one row.
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr x\cr}}") else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(dump(&it, 0).contains('x'), "{}", dump(&it, 0));
}

// EachEntryTakesTheRowsHeightAndDepth
// ----------------------------------------------------------------

/// The hboxes directly on a horizontal list.
fn hboxes(nodes: &[Node]) -> Vec<&prelum_box::HList> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::HList(b) => Some(b),
            _ => None,
        })
        .collect()
}

// ----------------------------------------------------------------
// ARowTakesItsInterlineGlueWhenItEnds / ANoalignLeavesTheRow
// ----------------------------------------------------------------

/// The glue nodes of a box's own list, in order.
fn glue_widths(list: &[Node]) -> Vec<i32> {
    list.iter()
        .filter_map(|node| match node {
            Node::Glue(g) => Some(g.width),
            _ => None,
        })
        .collect()
}

#[test]
fn rule_success_a_row_takes_its_interline_glue_when_it_ends() {
    // `fin_row` appends the row through `append_to_vlist` (tex.web:15723),
    // so the second row's baselineskip is measured from the first row's
    // depth.  Measuring at `fin_align`, where `\prevdepth` already holds the
    // last row's depth, would leave the second row with no glue here.
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\cr a\cr b\cr}}") else {
        return;
    };
    let widths = glue_widths(list_of(&it, 0));
    assert_eq!(widths.len(), 1, "{}", dump(&it, 0));
    // 12pt baselineskip, less the first row's depth (0, which became
    // `\prevdepth`) and the second row's height.
    assert_eq!(
        widths[0],
        12 * 65_536 - metrics(b'b').height,
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn rule_success_a_noalign_leaves_the_row_1() {
    // plain.tex's `\overrightarrow` writes `\nointerlineskip` inside a
    // `\noalign`; TeX opens no nest for it (tex.web:15514), so the
    // assignment silences the next row's glue.
    let Some(it) =
        par(r"\setbox0=\vbox{\halign{#\cr a\cr\noalign{\nointerlineskip}b\cr}}")
    else {
        return;
    };
    assert!(
        glue_widths(list_of(&it, 0)).is_empty(),
        "{}",
        dump(&it, 0)
    );
}

#[test]
fn rule_success_each_entry_takes_the_rows_height_and_depth() {
    // A strut in the first column and a running rule in the second: every
    // cell takes the row's 8pt/4pt, so the rule in the second column spans
    // the strut's full height instead of its own cell's zero.
    let Some(it) = par(
        r"\setbox0=\vbox{\halign{#&#\cr \vrule height 8pt depth 4pt width 0pt & \vrule width 1pt\cr}}",
    ) else {
        return;
    };
    let cells = hboxes(boxes_of(alignment(&it))[0]);
    assert_eq!(cells.len(), 2, "{}", dump(&it, 0));
    for (i, cell) in cells.iter().enumerate() {
        assert_eq!(cell.dims.height, 8 * 65_536, "cell {i}: {}", dump(&it, 0));
        assert_eq!(cell.dims.depth, 4 * 65_536, "cell {i}: {}", dump(&it, 0));
    }
}

#[test]
fn rule_failure_each_entry_takes_the_rows_height_and_depth_1() {
    // Two entries of the same height: evening them out changes nothing.
    let Some(it) = par(r"\setbox0=\vbox{\halign{#&#\cr a&a\cr}}") else {
        return;
    };
    let cells = hboxes(boxes_of(alignment(&it))[0]);
    assert_eq!(cells.len(), 2, "{}", dump(&it, 0));
    assert_eq!(cells[0].dims, cells[1].dims, "{}", dump(&it, 0));
    assert_eq!(
        cells[0].dims.height,
        metrics(b'a').height,
        "{}",
        dump(&it, 0)
    );
}
// ----------------------------------------------------------------
// AnAlignmentCellIsAGroup
// ----------------------------------------------------------------

#[test]
fn rule_success_a_cell_assignment_ends_with_the_cell() {
    // `fin_col` ends the cell's group and opens the next one
    // (tex.web:15615: `unsave; new_save_level(align_group)`), so the first
    // cell's `\count0=7` is gone before the second cell reads it.  The
    // alignment keeps a group of its own below the cells', which is why
    // `\count0` is back to 1 -- its value before the alignment -- in the
    // second cell and after the alignment.  TeX prints exactly this.
    let Some(it) = run_with_cmr10(
        r"\count0=1 \halign{#&#\cr \count0=7\message{A=\the\count0} & \message{B=\the\count0}\cr}\message{C=\the\count0}",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "A=7 B=1 C=1");
}

#[test]
fn rule_success_a_cell_assignment_does_not_outlive_the_alignment() {
    // `fin_align` unsaves what is left of the alignment (tex.web:15750):
    // the last cell's group and the alignment's own.
    let Some(it) = run_with_cmr10(
        r"\count1=5 \halign{#\cr \count1=9\message{A=\the\count1}\cr}\message{D=\the\count1}",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "A=9 D=5");
}

#[test]
fn rule_success_a_span_keeps_the_cells_group() {
    // `\span` continues the entry in the group it already has: TeX's
    // `fin_col` only unsaves when the cell ends with a tab or a `\cr`
    // (tex.web:15612), so both columns of one entry share the group.
    let Some(it) = run_with_cmr10(
        r"\count1=5 \halign{#&#\cr \count1=9\span\message{S=\the\count1}\cr}\message{D=\the\count1}",
    ) else {
        return;
    };
    assert_eq!(it.transcript(), "S=9 D=5");
}

#[test]
fn rule_success_a_font_change_in_a_cell_ends_with_the_cell() {
    // A `\font` definition is a local assignment like any other; the cell's
    // group restores it when the column ends, so the font is gone when the
    // alignment is over although the glyph it set is still in the box.
    let Some(mut it) =
        par(r"\setbox0=\vbox{\halign{#\cr \font\cellfont=cmr10 \cellfont a\cr}}")
    else {
        return;
    };
    let cells = hboxes(boxes_of(alignment(&it))[0]);
    assert_eq!(glyphs(&cells[0].list), [b'a'], "{}", dump(&it, 0));
    let cs = it
        .expander_mut()
        .lexer_mut()
        .interner_mut()
        .intern_multi(b"cellfont");
    assert_eq!(
        it.expander().eqtb().get(cs),
        Meaning::Undefined,
        "the cell's \\font must not survive the column"
    );
}

#[test]
fn rule_success_prevdepth_is_the_last_rows_depth() {
    // `aux:=aux_save` after `fin_align` (tex.web:15992): the next box
    // measures its baseline glue from the depth of the last row.
    if !tfm_path().exists() {
        return;
    }
    let it = run_with_cmr10(
        "\\halign{&#\\hfil\\cr a&\\vrule height 2pt depth 3pt\\cr}\\showthe\\prevdepth",
    )
    .expect("cmr10");
    assert_eq!(it.transcript(), "> 3.0pt.\n");
}

#[test]
fn rule_success_a_let_tab_mark_starts_a_column_in_a_cell() {
    // `\let\amp=&` stores the character token as a control sequence.  TeX's
    // `get_next` reads its `eq_type` as `tab_mark` and fires the `v` template
    // at `align_state` zero (tex.web:7264); amscd's CD cells use exactly this
    // through `\ampersand@` inside a formula and must not report a misplaced
    // alignment tab.
    let Some(it) = par(
        r"\let\amp=& \setbox0=\vbox{\halign{&#\cr a\amp b\cr}}",
    ) else {
        return;
    };
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::MisplacedAlignmentTab)),
        "{}",
        dump(&it, 0)
    );
    let cells = hboxes(boxes_of(alignment(&it))[0]);
    assert_eq!(cells.len(), 2);
}

#[test]
fn a_tab_or_cr_inside_a_braced_preamble_group_does_not_end_the_template() {
    // A template keeps a `\crcr` that sits inside a group: only a tab or
    // `\cr` at the alignment's own brace level ends the template
    // (tex.web:15461, 15481).  The nested `\halign` here is ordinary
    // template text until the cell runs.
    let Some(it) = par(r"\setbox0=\vbox{\halign{#\vbox{\hbox{&}}\cr\cr}}")
    else {
        return;
    };
    // The `&` inside the group is template text; it is misplaced when the
    // cell runs, but the preamble must not have ended there.
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::MissingCrInserted | DiagnosticKind::TooManyRightBraces)),
        "{:?}",
        it.diagnostics()
    );
    assert!(it.expander().eqtb().box_register(0).is_some());
}

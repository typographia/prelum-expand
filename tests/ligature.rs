//! Ligatures and kerns: setting a word as a whole (main_lig_loop).
//!
//! Test names follow the obligations in spec/ligature.allium.
//!
//! The expected node lists are pdftex's: each input below was run through
//! pdftex and its \showbox output is quoted beside the assertion.

use prelum_box::Node;
use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

/// The reference metric files: cmr10 from the dvipdfm-x test tree and trip
/// from tectonic's, which is the only font here with a boundary program.
struct Reference;

impl FontSource for Reference {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let path = match name {
            b"cmr10" => cmr10_path(),
            b"trip" => trip_path(),
            _ => return None,
        };
        std::fs::read(path).ok()
    }
}

fn cmr10_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm")
}

fn trip_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/tectonic/tests/trip/trip.tfm")
}

fn references() -> bool {
    cmr10_path().exists() && trip_path().exists()
}

/// Set the body in an \hbox with the named font selected as \a.
fn set(font: &str, body: &str) -> Option<Vec<Node>> {
    if !references() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Reference));
    let src = format!(r"\font\a={font} \a \setbox0=\hbox{{{body}}}");
    it.push_source(Box::new(BytesSource::new("test", src.into_bytes())));
    it.run();
    match it.expander().eqtb().box_register(0).expect("a box") {
        Node::HList(b) => Some(b.list.clone()),
        other => panic!("register 0 does not hold a box: {other:?}"),
    }
}

/// The glyphs on a list, in order.
fn glyphs(nodes: &[Node]) -> Vec<u8> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Glyph(g) => Some(g.ch as u8),
            // A ligature stands for one glyph in the output.
            Node::Ligature(l) => Some(l.ch as u8),
            _ => None,
        })
        .collect()
}

/// A kern's width, or None for another node.
fn kern(node: &Node) -> Option<i32> {
    match node {
        Node::Kern(w) => Some(*w),
        _ => None,
    }
}

/// A scaled point count as TeX prints it (print_scaled, tex.web:10335):
/// the integer part, a period, and up to five decimals, rounded.
fn pt(sp: i32) -> String {
    const UNITY: i32 = 65_536;
    let mut s = sp;
    let mut out = String::new();
    if s < 0 {
        out.push('-');
        s = -s;
    }
    out.push_str(&(s / UNITY).to_string());
    out.push('.');
    s = 10 * (s % UNITY) + 5;
    let mut delta = 10;
    loop {
        if delta > UNITY {
            // Round the last digit: half a unit is 2^15, and the 5 added
            // before the loop has grown to 50 000 by now (tex.web:2220).
            s += 32_768 - 50_000;
        }
        out.push(char::from(b'0' + (s / UNITY) as u8));
        s = 10 * (s % UNITY);
        delta *= 10;
        if s <= delta {
            break;
        }
    }
    out
}

/// A compact \showbox, for failure messages.
fn dump(nodes: &[Node]) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Glyph(g) => {
                let _ = writeln!(out, "{:?}", char::from(g.ch as u8));
            }
            Node::Kern(w) => {
                let _ = writeln!(out, "kern {}", pt(*w));
            }
            Node::Glue(g) => {
                let _ = writeln!(
                    out,
                    "glue {} plus {} minus {}",
                    pt(g.width),
                    pt(g.stretch),
                    pt(g.shrink)
                );
            }
            other => {
                let _ = writeln!(out, "{other:?}");
            }
        }
    }
    out
}

// ----------------------------------------------------------------
// rule-success.ALigatureReplacesItsComponents
// ----------------------------------------------------------------

#[test]
fn rule_success_a_ligature_replaces_its_components() {
    let Some(list) = set("cmr10", "fi") else {
        return;
    };
    // pdftex: \hbox(6.94444+0.0)x5.55557, .\r ^^L (ligature fi)
    assert_eq!(glyphs(&list), vec![0x0C], "{}", dump(&list));
    assert_eq!(pt(list[0].dims().width), "5.55557", "{}", dump(&list));

    let Some(list) = set("cmr10", "ffi") else {
        return;
    };
    // pdftex: \hbox(6.94444+0.0)x8.33336, .\r ^^N (ligature ffi)
    assert_eq!(glyphs(&list), vec![0x0E], "{}", dump(&list));
    assert_eq!(pt(list[0].dims().width), "8.33336", "{}", dump(&list));

    let Some(list) = set("cmr10", "ff") else {
        return;
    };
    // pdftex: \hbox(6.94444+0.0)x5.83336, .\r ^^K (ligature ff)
    assert_eq!(glyphs(&list), vec![0x0B], "{}", dump(&list));
    assert_eq!(pt(list[0].dims().width), "5.83336", "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-success.AKernBecomesAKernNode
// ----------------------------------------------------------------

#[test]
fn rule_success_a_kern_becomes_a_kern_node() {
    let Some(list) = set("cmr10", "AV") else {
        return;
    };
    // pdftex: A, \kern-1.11113, V; the box is 13.8889pt wide.
    assert_eq!(glyphs(&list), vec![b'A', b'V'], "{}", dump(&list));
    assert_eq!(list.len(), 3, "{}", dump(&list));
    assert_eq!(kern(&list[1]).map(pt).as_deref(), Some("-1.11113"));

    let Some(list) = set("cmr10", "To") else {
        return;
    };
    // pdftex: T, \kern-0.83334, o.
    assert_eq!(glyphs(&list), vec![b'T', b'o'], "{}", dump(&list));
    assert_eq!(kern(&list[1]).map(pt).as_deref(), Some("-0.83334"));
}

// ----------------------------------------------------------------
// rule-success.AWordEndsAtANonCharacter
// ----------------------------------------------------------------

#[test]
fn rule_success_a_word_ends_at_a_non_character() {
    let Some(list) = set("cmr10", "f i") else {
        return;
    };
    // pdftex: f, \glue 3.33333 plus 1.66666 minus 1.11111, i.
    assert_eq!(glyphs(&list), vec![b'f', b'i'], "{}", dump(&list));
    assert_eq!(list.len(), 3, "{}", dump(&list));
    match &list[1] {
        Node::Glue(g) => {
            assert_eq!(pt(g.width), "3.33333");
            assert_eq!(pt(g.stretch), "1.66666");
            assert_eq!(pt(g.shrink), "1.11111");
        }
        other => panic!("the space is not glue: {other:?}"),
    }
}

// ----------------------------------------------------------------
// rule-success.AWordContinuesThroughAMacro
// ----------------------------------------------------------------

#[test]
fn rule_success_a_word_continues_through_a_macro() {
    // The lookahead expands a macro before deciding that the word has ended,
    // so f\x with \x = i is the ligature fi (tex.web:20207).
    let Some(list) = set("cmr10", r"\def\x{i}f\x") else {
        return;
    };
    // pdftex: \hbox(6.94444+0.0)x5.55557, .\r ^^L (ligature fi)
    assert_eq!(glyphs(&list), vec![0x0C], "{}", dump(&list));
    assert_eq!(pt(list[0].dims().width), "5.55557", "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-success.TheBoundaryProgramStartsAWord
// ----------------------------------------------------------------

#[test]
fn rule_success_the_boundary_program_starts_a_word() {
    // trip.tfm's left boundary program rewrites a leading 1 to 5.
    let Some(list) = set("trip", "1A") else {
        return;
    };
    // pdftex: \hbox(7.0+1.0)x2.0, .\t 5 (ligature |1), .\t A
    assert_eq!(glyphs(&list), vec![b'5', b'A'], "{}", dump(&list));

    // A boundary kern comes before the first character.
    let Some(list) = set("trip", "-") else {
        return;
    };
    // pdftex: \hbox(0.0+0.0)x-6.00002, .\kern-1.00002, .\t -
    assert_eq!(kern(&list[0]).map(pt).as_deref(), Some("-1.00002"));
    assert_eq!(glyphs(&list), vec![b'-'], "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-success.ANoboundaryCancelsTheLeftBoundary
// ----------------------------------------------------------------

#[test]
fn rule_success_a_noboundary_cancels_the_left_boundary() {
    // pdftex: \hbox{1A} sets 5 and A, \hbox{\noboundary 1A} sets 1 and A.
    let Some(list) = set("trip", r"\noboundary 1A") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![b'1', b'A'], "{}", dump(&list));

    let Some(list) = set("trip", r"\noboundary -") else {
        return;
    };
    // pdftex: \hbox(0.0+0.0)x-5.0, .\t - (no kern).
    assert!(kern(&list[0]).is_none(), "{}", dump(&list));
    assert_eq!(glyphs(&list), vec![b'-'], "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-success.ALigatureProgramIsBounded
// ----------------------------------------------------------------

/// A one-character font whose only instruction rewrites A to A, the smallest
/// ligature program that never terminates.
fn looping_font() -> Vec<u8> {
    let mut bytes = Vec::new();
    // The twelve header words: lf, lh, bc, ec, nw, nh, nd, ni, nl, nk, ne, np.
    for w in [12u16, 0, 65, 65, 1, 1, 1, 1, 1, 0, 0, 0] {
        bytes.extend_from_slice(&w.to_be_bytes());
    }
    // The char_info word: width index 0, tag 1 (ligature), remainder 0.
    bytes.extend_from_slice(&[0, 0, 1, 0]);
    // One zero word for each of width, height, depth and italic.
    bytes.extend_from_slice(&[0; 16]);
    // One instruction: if A follows A, A becomes A and A stays.
    bytes.extend_from_slice(&[0, 65, 1, 65]);
    bytes
}

struct Loop;

impl FontSource for Loop {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        (name == b"loop").then(looping_font)
    }
}

#[test]
fn rule_success_a_ligature_program_is_bounded() {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Loop));
    it.push_source(Box::new(BytesSource::new(
        "test",
        br"\font\a=loop \a \setbox0=\hbox{AA}".to_vec(),
    )));
    it.run();
    // The program never advances, so the step budget ends the word: the run
    // finishes and nothing is set.
    match it.expander().eqtb().box_register(0).expect("a box") {
        Node::HList(b) => assert!(b.list.is_empty(), "{:?}", b.list),
        other => panic!("register 0 does not hold a box: {other:?}"),
    }
}

// ----------------------------------------------------------------
// rule-failure.ALigatureReplacesItsComponents.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_ligature_replaces_its_components_1() {
    // AB has no ligature: two glyphs, not one.
    let Some(list) = set("cmr10", "AB") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![b'A', b'B'], "{}", dump(&list));
    assert_eq!(list.len(), 2, "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-failure.AKernBecomesAKernNode.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_kern_becomes_a_kern_node_1() {
    // AA has no kern between its two glyphs.
    let Some(list) = set("cmr10", "AA") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![b'A', b'A'], "{}", dump(&list));
    assert_eq!(list.len(), 2, "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-failure.AWordEndsAtANonCharacter.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_word_ends_at_a_non_character_1() {
    // A character after a character continues the word: fi is one glyph.
    let Some(list) = set("cmr10", "fi") else {
        return;
    };
    assert_eq!(list.len(), 1, "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-failure.AWordContinuesThroughAMacro.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_word_continues_through_a_macro_1() {
    // A macro that does not expand to a character ends the word: f\x{} i
    // with \x = \relax is f, the interword glue, i.
    let Some(list) = set("cmr10", r"\def\x{\relax}f\x{} i") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![b'f', b'i'], "{}", dump(&list));
    assert_eq!(list.len(), 3, "{}", dump(&list));
    assert!(matches!(list[1], Node::Glue(_)), "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-failure.TheBoundaryProgramStartsAWord.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_the_boundary_program_starts_a_word_1() {
    // cmr10 has no left boundary program: a leading 1 stays 1.
    let Some(list) = set("cmr10", "1A") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![b'1', b'A'], "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-failure.ANoboundaryCancelsTheLeftBoundary.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_noboundary_cancels_the_left_boundary_1() {
    // \noboundary only cancels the boundary when a character follows it;
    // with \relax in between the boundary program still runs.
    let Some(list) = set("trip", r"\noboundary \relax 1A") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![b'5', b'A'], "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-failure.ALigatureProgramIsBounded.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_ligature_program_is_bounded_1() {
    // A program that advances terminates: ffi is one glyph, not a hang.
    let Some(list) = set("cmr10", "ffi") else {
        return;
    };
    assert_eq!(glyphs(&list), vec![0x0E], "{}", dump(&list));
}

// ----------------------------------------------------------------
// rule-success.ALigatureKeepsItsComponents
// ----------------------------------------------------------------

#[test]
fn rule_success_a_ligature_keeps_its_components() {
    let Some(list) = set("cmr10", "ffi") else {
        return;
    };
    match &list[0] {
        Node::Ligature(l) => {
            assert_eq!(l.ch, 0x0E);
            assert_eq!(l.components, vec![b'f', b'f', b'i']);
            assert_eq!(l.boundaries, 0);
        }
        other => panic!("expected a ligature, got {other:?}"),
    }

    let Some(list) = set("cmr10", "fi") else {
        return;
    };
    match &list[0] {
        Node::Ligature(l) => assert_eq!(l.components, vec![b'f', b'i']),
        other => panic!("expected a ligature, got {other:?}"),
    }
}

// ----------------------------------------------------------------
// rule-failure.ALigatureKeepsItsComponents.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_ligature_keeps_its_components_1() {
    // A character that ligated with nothing stays a plain glyph: the list is
    // only built when a ligature instruction fires.
    let Some(list) = set("cmr10", "f") else {
        return;
    };
    assert!(matches!(list[0], Node::Glyph(_)), "{:?}", list[0]);

    // "f i" is two glyphs with glue between them, not a ligature.
    let Some(list) = set("cmr10", "f i") else {
        return;
    };
    assert!(list.iter().all(|n| !matches!(n, Node::Ligature(_))));
}

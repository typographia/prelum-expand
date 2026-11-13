//! Insertions: \insert<n>{...}, the room it takes from the page, and the
//! box it fills when the page fires.
//!
//! Test names follow the obligations in spec/insert.allium.  The numbers are
//! pdftex's, from the same input.

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The parameters every test sets: an empty interline glue keeps the totals
/// the page builder's own, and one box is on the page so that the page has
/// started before the insertion arrives.
const PARAMS: &str = r"\vsize=100pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt \lineskip=0pt \lineskiplimit=0pt
    \setbox0=\hbox{\vrule height 6pt width 1pt}\box0";

fn page(body: &str) -> String {
    format!("{PARAMS} {body}")
}

/// A \showbox with the nesting depth opened.
fn shown(src: &str) -> String {
    let it = run(&format!("\\showboxdepth=10 \\showboxbreadth=10 {src}"));
    it.transcript().to_string()
}

#[test]
fn rule_success_an_insertion_is_its_own_kind_of_node() {
    // In a vbox the node stays where it was written, and \showbox prints the
    // class, the natural height, the two split parameters and the float cost.
    let line = shown(
        r"\splittopskip=3pt \splitmaxdepth=2pt \floatingpenalty=100
          \setbox2=\vbox{\insert0{\vskip 3pt}}\showbox2",
    );
    assert!(
        line.contains("\\insert0, natural size 3.0; split(3.0,2.0); float cost 100"),
        "{line}"
    );
    // The node takes no room: the vbox is empty as far as vpack is concerned.
    assert!(line.contains("\\vbox(0.0+0.0)x0.0"), "{line}");
}

#[test]
fn rule_success_an_insertion_reads_its_parameters_at_the_closing_brace() {
    // \floatingpenalty, \splitmaxdepth and \splittopskip are read before
    // the group is unsaved, so an assignment inside the material applies:
    // pdftex prints split(4.0,7.0); float cost 3 for this input.
    let line = shown(
        r"\splittopskip=2pt \splitmaxdepth=5pt \floatingpenalty=100
          \setbox2=\vbox{\insert0{\vskip 3pt\floatingpenalty=3
            \splitmaxdepth=7pt\splittopskip=4pt}}\showbox2",
    );
    assert!(
        line.contains("\\insert0, natural size 3.0; split(4.0,7.0); float cost 3"),
        "{line}"
    );
}

#[test]
fn rule_success_an_insertion_shrinks_the_page_goal() {
    // \count0=500, so a 20pt insertion takes 10pt; \skip0 adds its 5pt.
    let it = run(&page(
        r"\dimen0=100pt \count0=500 \skip0=5pt
          \insert0{\vskip 20pt}\showthe\pagegoal
          \insert0{\vskip 10pt}\showthe\pagegoal\showthe\pagetotal",
    ));
    // 100 - 5 - 10 = 85, then 85 - 5 = 80.
    assert_eq!(it.transcript(), "> 85.0055pt.\n> 80.00824pt.\n> 10.0pt.\n");
}

#[test]
fn rule_success_the_insertion_skip_joins_the_page() {
    // The stretch of \skip0 is the page's stretch of that order.
    let it = run(&page(
        r"\dimen0=100pt \skip0=5pt plus 1fil
          \insert0{\vskip 20pt}\showthe\pagefilstretch",
    ));
    assert_eq!(it.transcript(), "> 1.0pt.\n");
}

#[test]
fn rule_success_infinite_glue_shrinkage_is_reported() {
    // \skip0 shrinks at the first order of infinity, so the page's shrink
    // would be unbounded; TeX complains (tex.web:19643).
    let it = run(&page(
        r"\dimen0=100pt \count0=1000 \skip0=0pt minus 1fil
          \insert0{\vskip 20pt}",
    ));
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::InfiniteGlueShrinkage { class: 0 }),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn rule_failure_infinite_glue_shrinkage_is_reported_1() {
    // A finite shrink order is ordinary page shrinkability, with no
    // complaint.
    let it = run(&page(
        r"\dimen0=100pt \count0=1000 \skip0=0pt minus 1pt
          \insert0{\vskip 20pt}",
    ));
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::InfiniteGlueShrinkage { .. })),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn rule_success_an_insertion_that_fits_fills_its_box() {
    // The page fires at the eject penalty, and the material becomes \box0.
    let it = run(&page(
        r"\dimen0=100pt \count0=1000
          \insert0{\vskip 20pt}\penalty-10000
          \showbox0\showthe\insertpenalties",
    ));
    let line = it.transcript();
    assert!(line.contains("\\vbox(20.0+0.0)x0.0"), "{line}");
    // Nothing was held over.
    assert!(line.ends_with("> 0.\n"), "{line}");
}

#[test]
fn rule_success_an_insertion_that_does_not_fit_is_split() {
    // \dimen0=10pt cannot hold 20pt, so the class overflows.  The material
    // is one glue, and a leading glue is not a legal breakpoint, so the best
    // break is the end of the list: the whole 20pt is the head.  pdftex
    // prints the same three answers.
    let it = run(&page(
        r"\dimen0=10pt \count0=1000
          \insert0{\vskip 20pt}\showthe\pagegoal
          \penalty-10000
          \showbox0\showthe\insertpenalties",
    ));
    assert_eq!(
        it.transcript(),
        "> 80.0pt.\n> \\box0=\n\\vbox(20.0+0.0)x0.0 []\n\n> 0.\n"
    );
}

#[test]
fn rule_success_the_remainder_is_pruned_for_the_next_page() {
    // 15pt of material under a 10pt cap: the glue after the first box is a
    // legal breakpoint, so the page takes 5pt and the rest is held over with
    // \splittopskip before its first box, shortened by that box's height.
    let it = run(&page(
        r"\dimen0=10pt \count0=1000 \splittopskip=10pt \showboxdepth=3
          \insert0{\hbox{\vrule height 5pt width 1pt}\vskip 5pt
                   \hbox{\vrule height 5pt width 1pt}}
          \showthe\pagegoal
          \penalty-10000
          \showbox0\showlists",
    ));
    let text = it.transcript();
    // 100 - 5: the head is the first box alone.
    assert!(text.starts_with("> 95.0pt.\n"), "{text}");
    assert!(text.contains("\\vbox(5.0+0.0)x1.0"), "{text}");
    // The remainder is an insertion of its own, 10pt tall: the 5pt of
    // \splittopskip that the box does not use, plus the box.
    assert!(text.contains("\\insert0, natural size 10.0"), "{text}");
    assert!(text.contains("\\glue(\\splittopskip) 5.0"), "{text}");
}

#[test]
fn rule_success_a_held_over_insertion_pays_its_floating_penalty() {
    // The first insertion overflows the class and is split at the end of its
    // list, which ejects and so takes 10000 off \insertpenalties; the
    // second pays \floatingpenalty and takes no room.  pdftex: -9900 and
    // 80pt.
    let it = run(&page(
        r"\dimen0=10pt \count0=1000 \floatingpenalty=100
          \insert0{\vskip 20pt}\insert0{\vskip 1pt}
          \showthe\insertpenalties\showthe\pagegoal",
    ));
    assert_eq!(it.transcript(), "> -9900.\n> 80.0pt.\n");
}

#[test]
fn rule_success_an_insertion_in_a_paragraph_belongs_to_the_page() {
    // The insertion is written in horizontal mode, so it waits for \par:
    // the line is the text alone, and the page has made room for 7pt.
    let it = run(&page(
        r"\dimen0=100pt \count0=1000
          A\insert0{\vskip 7pt}\par
          \showthe\pagegoal\showthe\pagetotal",
    ));
    // The page total is the \topskip of the line, not the line plus 7pt.
    assert_eq!(it.transcript(), "> 93.0pt.\n> 10.0pt.\n");
}

#[test]
fn rule_success_an_insertion_class_discards_an_hbox_in_its_box() {
    // Box 0 holds the page's 6pt hbox, and ensure_vbox throws it away before
    // the class's height is read, so the page reserves 20pt and not 26pt.
    let it = run(r"\vsize=100pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt
          \lineskip=0pt \lineskiplimit=0pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\copy0
          \dimen0=100pt \count0=1000 \insert0{\vskip 20pt}\showthe\pagegoal");
    assert_eq!(it.transcript(), "> 80.0pt.\n");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::InsertionNotVbox),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn rule_success_the_might_split_count_includes_the_split_insertion() {
    // The second insertion does not fit, so it is the one that is split and
    // it is counted: pdftex prints "#2 might split".
    let it = run(&page(
        r"\dimen0=30pt \count0=1000 \showboxdepth=0
          \insert0{\hbox{\vrule height 20pt width 1pt}}\penalty0
          \insert0{\hbox{\vrule height 20pt width 1pt}}\penalty0
          \showlists",
    ));
    let text = it.transcript();
    assert!(
        text.contains("\\insert0 adds 40.0, #2 might split"),
        "{text}"
    );
}

#[test]
fn rule_success_an_insertion_of_the_page_box_is_of_class_zero() {
    let it = run(r"\vsize=100pt \dimen0=100pt \count0=1000
          \insert255{\vskip 3pt}\showthe\pagegoal");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::Insert255),
        "{:?}",
        it.diagnostics()
    );
    // The material went to class 0: the page reserved its 3pt.
    assert_eq!(it.transcript(), "> 97.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.TheInsertionSplitTraceNamesTheRoom
// ----------------------------------------------------------------

#[test]
fn rule_success_the_insertion_split_trace_names_the_room() {
    // The class is cut at the 20pt \dimen100 allows, and the head is the
    // first 10pt box: "\split100 to 20.0,10.0 p=0" (tex.web:19679).
    let it = run(r"\vsize=200pt \topskip=10pt \maxdepth=5pt \dimen100=20pt
          \count100=1000 \skip100=0pt \tracingpages=1
          \insert100{\vbox to 10pt{}\vbox to 10pt{}\vbox to 10pt{}}");
    assert!(
        it.transcript().contains("% split100 to 20.0,10.0 p=0"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_failure_the_insertion_split_trace_names_the_room_1() {
    // With \tracingpages off the split says nothing.
    let it = run(r"\vsize=200pt \topskip=10pt \maxdepth=5pt \dimen100=20pt
          \count100=1000 \skip100=0pt \tracingpages=0
          \insert100{\vbox to 10pt{}\vbox to 10pt{}\vbox to 10pt{}}");
    assert!(!it.transcript().contains("% split"), "{}", it.transcript());
}

#[test]
fn rule_success_holding_inserts_leaves_them_in_box255() {
    // `\holdinginserts>0` leaves every insertion node where it is: the class
    // is never filled and nothing is held over, so `\insertpenalties` stays
    // zero (tex.web:19759).  pdftex prints "> 0." and a void \box0 here.
    let it = run(&page(
        r"\showboxdepth=5 \showboxbreadth=5 \holdinginserts=1
          \dimen0=100pt \count0=1000
          \output={\showthe\insertpenalties \showbox255 \shipout\box255}
          \insert0{\vskip 20pt}\penalty-10000
          \showthe\insertpenalties\showbox0",
    ));
    let text = it.transcript();
    // The routine sees a zero count and the node still in \box255; after it,
    // \box0 is still void, because the class was never filled.
    assert!(text.starts_with("> 0.\n"), "{text}");
    assert!(text.contains("\\insert0, natural size 20.0"), "{text}");
    assert!(text.ends_with("> 0.\n> \\box0=void\n"), "{text}");
}

#[test]
fn rule_failure_holding_inserts_leaves_them_in_box255_1() {
    // With \holdinginserts at zero the insertion is taken out of the page
    // and split into its own box before the routine runs, so \box255 holds
    // the text alone.
    let it = run(&page(
        r"\output={\showbox255\shipout\box255}
          \dimen0=100pt \count0=1000
          \insert0{\vskip 20pt}\penalty-10000
          \showthe\insertpenalties",
    ));
    let text = it.transcript();
    assert!(text.contains("\\vbox(80.0+0.0)x1.0"), "{text}");
    assert!(!text.contains("\\insert0"), "{text}");
}

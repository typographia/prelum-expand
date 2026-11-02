//! The page builder's measurements: contributions, \topskip, the waiting
//! glue and \maxdepth.
//!
//! Test names follow the obligations in spec/page.allium.  The expected
//! transcripts are pdftex's, from the same input.

use prelum_box::{Node, VList};
use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The parameters every test sets: an empty interline glue keeps the totals
/// the page builder's own.
const PARAMS: &str =
    r"\vsize=100pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt \lineskip=0pt \lineskiplimit=0pt";

fn page(body: &str) -> String {
    format!("{PARAMS} {body}")
}

// ----------------------------------------------------------------
// rule-success.APageStartsWithTopSkip
// ----------------------------------------------------------------

#[test]
fn rule_success_a_page_starts_with_top_skip() {
    // A 6pt box on a 10pt \topskip page: the glue fills the difference.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \showthe\pagetotal",
    ));
    assert_eq!(it.transcript(), "> 10.0pt.\n");

    // A 20pt box is taller than \topskip, so no glue is inserted.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 20pt width 1pt}\box0 \showthe\pagetotal",
    ));
    assert_eq!(it.transcript(), "> 20.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.GlueBeforeTheFirstBoxIsDiscarded
// ----------------------------------------------------------------

#[test]
fn rule_success_glue_before_the_first_box_is_discarded() {
    // The \vskip has nothing to separate, so the page is still 10pt.
    let it = run(&page(
        r"\vskip 5pt \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \showthe\pagetotal",
    ));
    assert_eq!(it.transcript(), "> 10.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.AGlueAfterABoxWaitsForTheNextBox
// ----------------------------------------------------------------

#[test]
fn rule_success_a_glue_after_a_box_waits_for_the_next_box() {
    // The 4pt is not measured until the next box arrives, and then it is
    // measured after the previous depth.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \vskip 4pt \showthe\pagetotal
          \setbox1=\hbox{\vrule height 8pt width 1pt}\box1 \showthe\pagetotal",
    ));
    assert_eq!(it.transcript(), "> 10.0pt.\n> 22.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.TheDepthIsClampedToMaxDepth
// ----------------------------------------------------------------

#[test]
fn rule_success_the_depth_is_clamped_to_max_depth() {
    // A 7pt depth against a 5pt \maxdepth: 2pt move into the total.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 20pt depth 7pt width 1pt}\box1
          \showthe\pagetotal \showthe\pagedepth",
    ));
    assert_eq!(it.transcript(), "> 32.0pt.\n> 5.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.AGluesStretchAndShrinkAreCounted
// ----------------------------------------------------------------

#[test]
fn rule_success_a_glues_stretch_and_shrink_are_counted() {
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \vskip 5pt plus 3pt minus 2pt
          \setbox1=\hbox{\vrule height 1pt width 1pt}\box1
          \showthe\pagestretch \showthe\pageshrink \showthe\pagetotal",
    ));
    assert_eq!(it.transcript(), "> 3.0pt.\n> 2.0pt.\n> 16.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.ThePageGoalIsVsizeWhenThePageStarts
// ----------------------------------------------------------------

#[test]
fn rule_success_the_page_goal_is_vsize_when_the_page_starts() {
    // Changing \vsize after the page has a box does not change its goal.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \vsize=50pt \showthe\pagegoal",
    ));
    assert_eq!(it.transcript(), "> 100.0pt.\n");
}

/// The node kinds of a page's list, for a readable assertion.
fn kinds(list: &[Node]) -> Vec<&'static str> {
    list.iter()
        .map(|n| match n {
            Node::Glue(_) => "glue",
            Node::Kern(_) => "kern",
            Node::Penalty(_) => "penalty",
            Node::HList(_) => "hbox",
            Node::VList(_) => "vbox",
            Node::Rule(_) => "rule",
            Node::Glyph(_) => "glyph",
            Node::Discretionary(_) => "disc",
        })
        .collect()
}

fn page_box(it: &Interpreter, n: usize) -> &VList {
    match &it.pages()[n] {
        Node::VList(v) => v,
        other => panic!("page {n} is not a box: {other:?}"),
    }
}

/// A page of 20pt with two 6pt boxes and no interline glue to speak of.
const TWO_BOXES: &str = r"\vsize=20pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt \lineskip=0pt \lineskiplimit=0pt
    \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
    \setbox1=\hbox{\vrule height 6pt width 1pt}\box1";

// ----------------------------------------------------------------
// rule-success.APageFiresAtAnEjectPenalty
// ----------------------------------------------------------------

#[test]
fn rule_success_a_page_fires_at_an_eject_penalty() {
    // pdftex: \vbox(20.0+0.0)x1.0, \glue(\topskip) 4.0, two boxes.
    let it = run(&page(&format!("{TWO_BOXES} \\penalty-10000")));
    assert_eq!(it.pages().len(), 1);
    let page = page_box(&it, 0);
    assert_eq!(page.dims.height, 20 * 65_536);
    assert_eq!(page.dims.width, 65_536);
    assert_eq!(kinds(&page.list), ["glue", "hbox", "glue", "hbox"]);
}

// ----------------------------------------------------------------
// rule-success.AnOverfullPageFiresUp
// ----------------------------------------------------------------

#[test]
fn rule_success_an_overfull_page_fires_up() {
    // The page is 10pt tall, so the second box overfills it.  The interline
    // glue before that box was the last cheap break, so it fires there.
    let it = run(&page(
        r"\vsize=10pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt \lineskip=0pt \lineskiplimit=0pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1
          \penalty 0",
    ));
    assert_eq!(it.pages().len(), 1);
    let page = page_box(&it, 0);
    assert_eq!(page.dims.height, 10 * 65_536);
    assert_eq!(kinds(&page.list), ["glue", "hbox"]);
}

// ----------------------------------------------------------------
// rule-success.TheBreakGoesWhereThePageFits
// ----------------------------------------------------------------

#[test]
fn rule_success_the_break_goes_where_the_page_fits() {
    // Three 6pt boxes on a 20pt page: the third overfills it, and the last
    // cheap break is the interline glue before it, so two boxes stay.
    let it = run(&page(
        r"\vsize=20pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1
          \setbox2=\hbox{\vrule height 6pt width 1pt}\box2
          \penalty 0",
    ));
    assert_eq!(it.pages().len(), 1);
    let page = page_box(&it, 0);
    assert_eq!(kinds(&page.list), ["glue", "hbox", "glue", "hbox"]);
}

// ----------------------------------------------------------------
// rule-success.AFiredPageIsPackedToTheGoal
// ----------------------------------------------------------------

#[test]
fn rule_success_a_fired_page_is_packed_to_the_goal() {
    // vpackage sets the height to \pagegoal, not to the natural height.
    let it = run(&page(
        r"\vsize=30pt \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000",
    ));
    assert_eq!(it.pages().len(), 1);
    assert_eq!(page_box(&it, 0).dims.height, 30 * 65_536);
}

// ----------------------------------------------------------------
// rule-success.TheRemainderStartsTheNextPage
// ----------------------------------------------------------------

#[test]
fn rule_success_the_remainder_starts_the_next_page() {
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1 \penalty-10000",
    ));
    assert_eq!(it.pages().len(), 2);
    assert_eq!(kinds(&page_box(&it, 0).list), ["glue", "hbox"]);
    assert_eq!(kinds(&page_box(&it, 1).list), ["glue", "hbox"]);
}

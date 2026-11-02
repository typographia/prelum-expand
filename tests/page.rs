//! The page builder's measurements: contributions, \topskip, the waiting
//! glue and \maxdepth.
//!
//! Test names follow the obligations in spec/page.allium.  The expected
//! transcripts are pdftex's, from the same input.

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

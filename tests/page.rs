//! The page builder: contributions, \topskip, the waiting glue,
//! \maxdepth, the break and the \output routine.
//!
//! Test names follow the obligations in spec/page.allium.  The expected
//! transcripts are pdftex's, from the same input.

use prelum_box::{Node, VList};
use prelum_expand::DiagnosticKind;
use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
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

    // The glue is measured like any other, so its stretch and shrink join
    // the totals even when its width is zero.
    let it = run(
        r"\vsize=100pt \topskip=10pt plus 5pt minus 3pt \maxdepth=5pt
          \setbox0=\hbox{\vrule height 20pt width 1pt}\box0 \showlists",
    );
    assert!(
        it.transcript()
            .contains("total height 20.0 plus 5.0 minus 3.0"),
        "{}",
        it.transcript()
    );
}

// ----------------------------------------------------------------
// rule-success.ALeadersNodeIsGlueOnThePage
// ----------------------------------------------------------------

#[test]
fn rule_success_a_leaders_node_is_glue_on_the_page() {
    // A leaders node is glue with a different subtype: the page measures its
    // glue, not the copies it will draw.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \cleaders\hbox{\vrule height 2pt width 1pt}\vskip 5pt plus 2pt minus 1pt
          \setbox1=\hbox{\vrule height 4pt width 1pt}\box1 \showthe\pagetotal
          \showlists",
    ));
    let text = it.transcript();
    assert!(text.starts_with("> 19.0pt.\n"), "{text}");
    assert!(
        text.contains("total height 19.0 plus 2.0 minus 1.0"),
        "{text}"
    );
}

// ----------------------------------------------------------------
// rule-success.AParagraphStartMeasuresThePendingGlue
// ----------------------------------------------------------------

#[test]
fn rule_success_a_paragraph_start_measures_the_pending_glue() {
    // The glue that was waiting for a box is measured before \everypar runs,
    // so \pagetotal already counts it.
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \vskip 5pt \everypar{\showthe\pagetotal}x\par",
    ));
    assert_eq!(it.transcript(), "> 15.0pt.\n");

    // The trace of the \parskip's break names totals that include the glue
    // in front of it: build_page walks the contributions in order, so only
    // the \parskip's own break waits for the paragraph (tex.web:19460,
    // 21128).  A \mark between them keeps the \parskip a breakpoint, which
    // is the case trip.tex reaches with its leaders and its \mark.
    let it = run(&page(
        r"\tracingpages=1 \parskip=0pt plus 1pt
          \setbox0=\hbox{\vrule height 10pt width 1pt}\box0
          \vskip 5pt \mark{} x\par",
    ));
    let traces: Vec<&str> = it
        .transcript()
        .lines()
        .filter(|line| line.starts_with("% t="))
        .collect();
    assert!(
        traces.iter().any(|line| line.starts_with("% t=15.0 ")),
        "{traces:?}"
    );
}

// ----------------------------------------------------------------
// rule-success.TopSkipIsABreakOnlyAfterSomethingThatCanPrecedeOne
// ----------------------------------------------------------------

#[test]
fn rule_success_top_skip_is_a_break_only_after_something_that_can_precede_one() {
    // An insertion has opened the page but no box has started it, so the
    // \topskip glue that arrives with the first box follows a node a break
    // may follow: it is costed before it is measured, and the page could
    // eject with nothing on it but the insertion (tex.web:19496).
    let it = run(&page(
        r"\tracingpages=1 \dimen100=200pt \count100=1000 \skip100=0pt
          \insert100{\vbox to 90pt{}}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \penalty-10000",
    ));
    let breaks: Vec<&str> = it
        .transcript()
        .lines()
        .filter(|line| line.starts_with("% t="))
        .collect();
    assert_eq!(breaks.len(), 2, "{}", it.transcript());
    // The insertion takes 90pt of the 100pt goal, and the glue is costed at
    // a total of zero: the deplorable break.
    assert_eq!(
        breaks[0],
        "% t=0.0 g=10.0 b=10000 p=0 c=100000#",
        "{}",
        it.transcript()
    );

    // With nothing above it the page is the glue head TeX keeps, and the
    // same glue is no breakpoint at all.
    let it = run(&page(
        r"\tracingpages=1
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \penalty-10000",
    ));
    let breaks: Vec<&str> = it
        .transcript()
        .lines()
        .filter(|line| line.starts_with("% t="))
        .collect();
    assert_eq!(breaks.len(), 1, "{}", it.transcript());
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
// rule-success.APenaltyMeasuresTheGlueBeforeIt
// ----------------------------------------------------------------

#[test]
fn rule_success_a_penalty_measures_the_glue_before_it() {
    // Ten points of box on a twelve-point page leaves room, but the 6pt
    // skip behind it makes the page overfull, so the -333 penalty fires the
    // routine.  Without the glue the break is cheap and nothing happens.
    let fired = |body: &str| {
        let it = run(&format!(
            r"\vsize=12pt \topskip=0pt \maxdepth=5pt
               \output={{\message{{FIRED}}\setbox255=\box255}} {body}"
        ));
        it.transcript().contains("FIRED")
    };
    assert!(
        fired(r"\setbox0=\hbox{\vrule height 10pt width 1pt}\box0 \vskip 6pt \penalty-333"),
        "the glue before the penalty joins the page"
    );
    assert!(
        !fired(r"\setbox0=\hbox{\vrule height 10pt width 1pt}\box0 \penalty-333"),
        "a 10pt page of 12pt is not overfull"
    );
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
            Node::Ligature(_) => "ligature",
            Node::Word(_) => "word",
            Node::Discretionary(_) => "disc",
            Node::Ins(_) => "insert",
            Node::Leaders(_) => "leaders",
            Node::Mark(_) => "mark",
            Node::Special(_) => "special",
            Node::SavePos => "savepos",
            Node::Math(_) => "math",
            Node::Dir(_) => "dir",
            Node::Adjust(_) => "vadjust",
            Node::Write(_) => "write",
            Node::Tag(_) => "tag",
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
// rule-success.APenaltyOfInfinityInhibitsTheBreak
// ----------------------------------------------------------------

#[test]
fn rule_success_a_penalty_of_infinity_inhibits_the_break() {
    // The same overfull page as the rule above.  A penalty of at least
    // inf_penalty is not a breakpoint at all, so the page does not fire and
    // \pagetotal keeps growing; pdftex prints 16.0pt here.
    let it = run(&page(
        r"\vsize=10pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1
          \penalty 99999999 \showthe\pagetotal",
    ));
    assert!(it.pages().is_empty());
    assert_eq!(it.transcript(), "> 16.0pt.\n");
}

#[test]
fn rule_failure_a_penalty_of_infinity_inhibits_the_break_1() {
    // One below the limit is an ordinary breakpoint, so the page fires and
    // \pagetotal starts again from the box the break left behind.
    let it = run(&page(
        r"\vsize=10pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1
          \penalty 9999 \showthe\pagetotal",
    ));
    assert_eq!(it.pages().len(), 1);
    assert_eq!(it.transcript(), "> 10.0pt.\n");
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

// ----------------------------------------------------------------
// rule-success.TheFiringNodeIsNotHeldOver
// ----------------------------------------------------------------

// ----------------------------------------------------------------
// rule-success.TheFiringNodeIsNotOnThePage
// ----------------------------------------------------------------

#[test]
fn rule_success_the_firing_node_is_not_on_the_page() {
    // The \penalty-10000 is the break the page fires at, and it was not
    // linked into the page yet: it heads the contribution list, where \end
    // drops it as a penalty above an empty page, so nothing is left to eject
    // and one page ships (tex.web:19738).
    let it = run(&page(
        r"\mark{alpha}\setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \mark{beta}\penalty-10000\end",
    ));
    assert_eq!(it.pages().len(), 1);
    assert_eq!(
        kinds(&page_box(&it, 0).list),
        ["mark", "glue", "hbox", "mark"]
    );
}

// ----------------------------------------------------------------
// rule-success.ABoxLinkedBeforeThePageIsBuiltIsNotOnIt
// ----------------------------------------------------------------

#[test]
fn rule_success_a_box_linked_before_the_page_is_built_is_not_on_it() {
    // The interline glue before the third \copy fires the page at an earlier
    // break, and the box behind the glue was linked into the list before the
    // page builder ran, so it waits on the contribution list with the rest of
    // the remainder.  The routine's own nest stays empty; pdftex's \showlists
    // shows the same four nodes under "recent contributions".
    let it = run(r"\vsize=20pt \topskip=10pt \maxdepth=5pt \baselineskip=0pt
          \lineskip=0pt \lineskiplimit=0pt
          \output={\showlists \shipout\box255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}
          \copy0 \copy0 \copy0 \copy0");
    assert_eq!(it.pages().len(), 1);
    let text = it.transcript();
    let routine = text
        .split("\n### vertical mode entered at line 0")
        .next()
        .expect("the routine's level");
    assert!(routine.contains("(\\output routine)"), "{text}");
    // Only the header and \prevdepth: nothing was built in the routine.
    assert!(routine.ends_with("\nprevdepth ignored"), "{text}");

    let lines: Vec<&str> = text.lines().collect();
    let at = lines
        .iter()
        .position(|line| *line == "### recent contributions:")
        .expect("the contribution header");
    let contributions: Vec<&str> = lines[at + 1..]
        .iter()
        .copied()
        .take_while(|line| !line.starts_with("prevdepth"))
        .collect();
    assert_eq!(contributions.len(), 4, "{text}");
    assert!(contributions[0].starts_with("\\glue(\\lineskip)"), "{text}");
    assert!(contributions[1].starts_with("\\hbox("), "{text}");
    assert!(contributions[2].starts_with("\\glue(\\lineskip)"), "{text}");
    assert!(contributions[3].starts_with("\\hbox("), "{text}");
}

// ----------------------------------------------------------------
// rule-success.AFiredPageGoesToBox255
// ----------------------------------------------------------------

#[test]
fn rule_success_a_fired_page_goes_to_box255() {
    // The routine sees the packed page in \box255; after \shipout the
    // register is void again and the page is on the shipped list.
    let it = run(&page(
        r"\vsize=30pt \output={\showbox255 \shipout\box255 \showbox255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000",
    ));
    assert_eq!(
        it.transcript(),
        "> \\box255=\n\\vbox(30.0+0.0)x1.0 []\n\n> \\box255=void\n"
    );
    assert_eq!(it.pages().len(), 1);
}

// ----------------------------------------------------------------
// rule-success.TheOutputRoutineSeesTheTotalsThatFiredIt
// ----------------------------------------------------------------

#[test]
fn rule_success_the_output_routine_sees_the_totals_that_fired_it() {
    // set_page_dimen (tex.web:8497): while an \output routine runs, the page
    // is empty (start_new_page) but its totals stay readable.  Once the routine
    // ends and no new box has frozen the page, the empty-page values return.
    let it = run(&page(
        r"\output={\showthe\pagetotal \showthe\pagegoal \showthe\pageshrink
                    \shipout\box255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000
          \showthe\pagetotal \showthe\pagegoal \showthe\pageshrink",
    ));
    assert_eq!(
        it.transcript(),
        "> 10.0pt.\n> 100.0pt.\n> 0.0pt.\n> 0.0pt.\n> 16383.99998pt.\n> 0.0pt.\n"
    );
}

// ----------------------------------------------------------------
// rule-success.TheOutputPenaltySaysWhyThePageFired
// ----------------------------------------------------------------

#[test]
fn rule_success_the_output_penalty_says_why_the_page_fired() {
    // An eject penalty is reported as itself.
    let it = run(&page(
        r"\output={\showthe\outputpenalty \shipout\box255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000",
    ));
    assert_eq!(it.transcript(), "> -10000.\n");

    // A break at a glue has no penalty of its own, and TeX reports 10000.
    // The routine raises \vsize so the second page does not fire as well.
    let it = run(&page(
        r"\vsize=10pt \output={\showthe\outputpenalty \shipout\box255
                                \global\vsize=100pt}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1 \penalty 0",
    ));
    assert_eq!(it.transcript(), "> 10000.\n");
}

// ----------------------------------------------------------------
// rule-success.TheOutputRoutineRunsInAGroup
// ----------------------------------------------------------------

#[test]
fn rule_success_the_output_routine_runs_in_a_group() {
    // The plain assignment dies with the routine; the \global one stays.
    let it = run(&page(
        r"\output={\count0=7 \global\count1=9 \shipout\box255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000
          \showthe\count0 \showthe\count1",
    ));
    // The routine ran in a group, so `\count0` is plain's `\pageno` (1)
    // again; the `\global` assignment survived.
    assert_eq!(it.transcript(), "> 1.\n> 9.\n");
}

// ----------------------------------------------------------------
// rule-success.ADeadCycleIsCounted
// ----------------------------------------------------------------

#[test]
fn rule_success_a_dead_cycle_is_counted() {
    // The count is raised before the routine runs, so it reads 1, then 2.
    let it = run(&page(
        r"\output={\showthe\deadcycles}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1 \penalty-10000",
    ));
    assert_eq!(it.transcript(), "> 1.\n> 2.\n");
    assert!(it.pages().is_empty());
}

// ----------------------------------------------------------------
// rule-success.AShippedPageClearsTheDeadCycles
// ----------------------------------------------------------------

#[test]
fn rule_success_a_shipped_page_clears_the_dead_cycles() {
    let it = run(&page(
        r"\output={\showthe\deadcycles \shipout\box255 \showthe\deadcycles}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000",
    ));
    assert_eq!(it.transcript(), "> 1.\n> 0.\n");
}

// ----------------------------------------------------------------
// rule-success.AShippedPageRecordsTheCounts
// ----------------------------------------------------------------

#[test]
fn rule_success_a_shipped_page_records_the_counts() {
    // \count0 is the page number: each page keeps the value it had when it
    // was shipped, and a later assignment does not reach back to it.
    let it = run(&page(
        r"\count0=1 \shipout\vbox{} \count0=2 \shipout\vbox{} \count0=3",
    ));
    let counts = it.page_counts();
    assert_eq!(counts.len(), 2, "{counts:?}");
    assert_eq!(counts[0][0], 1, "{counts:?}");
    assert_eq!(counts[1][0], 2, "{counts:?}");
}

// ----------------------------------------------------------------
// rule-success.TooManyDeadCyclesShipThePage
// ----------------------------------------------------------------

#[test]
fn rule_success_too_many_dead_cycles_ship_the_page() {
    // The second fire finds \deadcycles at \maxdeadcycles: TeX reports the
    // loop, does not run the routine, and ships the page itself.
    let it = run(&page(
        r"\maxdeadcycles=1 \output={\relax}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1 \penalty-10000
          \showthe\deadcycles",
    ));
    assert_eq!(it.pages().len(), 1);
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::OutputLoop { cycles: 1 })));
    assert_eq!(it.transcript(), "> 0.\n");
}

// ----------------------------------------------------------------
// rule-success.TheRemainderWaitsForTheRoutine
// ----------------------------------------------------------------

#[test]
fn rule_success_the_remainder_waits_for_the_routine() {
    // The page overflows at the second box, so the interline glue and that
    // box are the remainder.  The routine ships the page and contributes a
    // 2pt box; the remainder follows that box, not the other way round.
    // The \penalty 0 that fired the page was never linked into it, so it stays
    // on the contribution list and lands on the next page with the remainder
    // (tex.web:19738); pdftex's page 2 ends with it too.
    let it = run(&page(
        r"\vsize=10pt
          \output={\shipout\box255 \global\vsize=40pt
                   \setbox5=\hbox{\vrule height 2pt width 1pt}\box5}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \setbox1=\hbox{\vrule height 6pt width 1pt}\box1
          \penalty 0 \penalty-10000",
    ));
    assert_eq!(it.pages().len(), 2);
    let second = page_box(&it, 1);
    assert_eq!(
        kinds(&second.list),
        ["glue", "hbox", "glue", "hbox", "penalty"]
    );
    assert_eq!(second.list[1].dims().height, 2 * 65_536);
    assert_eq!(second.list[3].dims().height, 6 * 65_536);
}

// ----------------------------------------------------------------
// rule-success.TheLastPageIsShippedAtEnd
// ----------------------------------------------------------------

#[test]
fn rule_success_the_last_page_is_shipped_at_end() {
    // \end ejects what is left, so a document with no \eject still ships
    // its last page: \hbox to \hsize{}, \vfill and \penalty-10000 are
    // contributed and the page fires (tex.web:20486).
    let it = run(&page(
        r"\setbox0=\hbox{\vrule height 6pt width 1pt}\box0\end",
    ));
    assert_eq!(it.pages().len(), 1);
    // The break is at the \penalty, so the page holds the box, the empty
    // \hbox to \hsize{} and the \vfill, and the penalty is not on it.
    assert_eq!(
        kinds(&page_box(&it, 0).list),
        ["glue", "hbox", "hbox", "glue"]
    );

    // A page with nothing on it is not shipped at all.
    let it = run(&page(r"\end"));
    assert!(it.pages().is_empty());

    // A whatsit is page content even when no box is: it waits on the
    // contribution list, and \end still ships the page so the deferred
    // \write runs (tex.web:20486).  Missing this drops the last \write of a
    // document that ends without a box (the pdfTeX cnfline test).
    let it = run(&page(r"\write-1{whatsit}\end"));
    assert_eq!(it.pages().len(), 1);
    assert!(it.transcript().contains("whatsit"), "{}", it.transcript());
}

#[test]
fn rule_success_the_dead_cycles_are_not_restored_by_a_group() {
    // \deadcycles and \insertpenalties are program variables, so a group
    // cannot undo the assignment (tex.web:23259).  Checked against pdfTeX.
    let it = run(r"\deadcycles=5 {\deadcycles=0}\showthe\deadcycles");
    assert_eq!(it.transcript(), "> 0.\n");
    let it = run(r"\insertpenalties=4 {\insertpenalties=1}\showthe\insertpenalties");
    assert_eq!(it.transcript(), "> 1.\n");
}

#[test]
fn rule_failure_the_dead_cycles_are_not_restored_by_a_group_1() {
    // The value is the one that was set, not the one from before the group.
    let it = run(r"\deadcycles=5 {\deadcycles=0}\showthe\deadcycles");
    assert_ne!(it.transcript(), "> 5.\n");
}

// ----------------------------------------------------------------
// rule-success.GlueOnAPageWithOnlyInsertionsIsDiscarded
// ----------------------------------------------------------------

#[test]
fn rule_success_glue_on_a_page_with_only_insertions_is_discarded() {
    // An insertion has opened the page but no box has started it, and the
    // page builder recycles glue until a box arrives (tex.web:19495), so the
    // 20pt \vskip is not part of the page.
    let it = run(
        r"\vsize=100pt \topskip=10pt \maxdepth=5pt \dimen100=50pt \count100=1000
          \skip100=0pt \setbox0=\hbox{\vrule height 6pt width 1pt}
          \insert100{\vbox to 5pt{}} \vskip 20pt \box0 \showthe\pagetotal",
    );
    assert_eq!(it.transcript(), "> 10.0pt.\n");
}

// ----------------------------------------------------------------
// rule-success.AGlueAfterAGlueIsNotABreakpoint
// ----------------------------------------------------------------

#[test]
fn rule_success_a_glue_after_a_glue_is_not_a_breakpoint() {
    // The second \vskip only adds to the break the first one made, so the
    // page costs two breaks, not three (tex.web:19496).
    let it = run(r"\vsize=100pt \topskip=10pt \maxdepth=5pt \tracingpages=1
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0
          \vskip20pt \vskip30pt \penalty0");
    let breaks: Vec<&str> = it
        .transcript()
        .lines()
        .filter(|line| line.starts_with("% t="))
        .collect();
    assert_eq!(breaks.len(), 2, "{}", it.transcript());
}

// ----------------------------------------------------------------
// rule-success.ThePageTraceNamesItsGoal
// ----------------------------------------------------------------

#[test]
fn rule_success_the_page_trace_names_its_goal() {
    // \tracingpages prints what the page is measured against when it starts
    // (tex.web:19326).
    let it = run(r"\vsize=100pt \topskip=10pt \maxdepth=5pt \tracingpages=1
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0");
    assert!(
        it.transcript()
            .contains("%% goal height=100.0, max depth=5.0"),
        "{}",
        it.transcript()
    );
}

// ----------------------------------------------------------------
// rule-success.TheBreakTraceNamesItsCost
// ----------------------------------------------------------------

#[test]
fn rule_success_the_break_trace_names_its_cost() {
    // A break at an eject penalty costs the penalty itself, and the sharp
    // marks it as the best break so far (tex.web:19579).
    let it = run(r"\vsize=100pt \topskip=10pt \maxdepth=5pt \tracingpages=1
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000");
    assert!(
        it.transcript()
            .contains("% t=10.0 g=100.0 b=10000 p=-10000 c=-10000#"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_failure_the_page_trace_names_its_goal_1() {
    // With \tracingpages off the page says nothing.
    let it = run(r"\vsize=100pt \topskip=10pt \maxdepth=5pt \tracingpages=0
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0");
    assert!(
        !it.transcript().contains("%% goal height="),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_failure_the_break_trace_names_its_cost_1() {
    let it = run(r"\vsize=100pt \topskip=10pt \maxdepth=5pt \tracingpages=0
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000");
    assert!(!it.transcript().contains("% t="), "{}", it.transcript());
}

#[test]
fn the_end_penalty_is_far_below_any_eject() {
    // `its_all_over` appends `\penalty-1073741824` (`-@'10000000000`,
    // tex.web:20496), not `\penalty-10000`.  LaTeX's output routine holds
    // every page whose penalty is below `-\@MM` (20000), so the last page is
    // dropped instead of shipped when nothing is on it.  Checked against
    // pdfTeX.
    let it = run(&page(
        r"\output={\showthe\outputpenalty \deadcycles=0}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0\end",
    ));
    assert_eq!(it.transcript(), "> -1073741824.\n");
    assert!(it.pages().is_empty());
}

#[test]
fn rule_success_the_routine_runs_above_the_paragraph_it_fires_at() {
    // A page can fire at the \parskip that starts a paragraph.  TeX appends
    // that glue with `tail_append` and builds the page only after the
    // paragraph has a nest of its own (tex.web:21120, 21128), so the routine
    // runs in internal vertical mode.  Driving the page builder from the
    // append instead puts the routine's nest *below* the paragraph, and the
    // routine's own \par then ends the document's paragraph -- an empty
    // line at the top of the next page, which is what the article run did.
    let it = run(&page(
        r"\vsize=20pt \parskip=5pt \parindent=0pt
          \output={\global\count0=0 \ifvmode\global\count0=1 \fi \shipout\box255}
          \noindent\vrule height 6pt width 1pt\par
          \noindent\vrule height 6pt width 1pt\par
          \noindent\vrule height 6pt width 1pt\par
          \showthe\count0",
    ));
    assert!(!it.pages().is_empty(), "the page did not fire");
    assert_eq!(it.transcript(), "> 1.\n");
}

// ANonVoidBox255IsDiscardedBeforeOutput
// ----------------------------------------------------------------

#[test]
fn rule_success_a_non_void_box255_is_discarded_before_output() {
    // \setbox255\vbox{} before the page fires: the check at the start of
    // fire_up reports it and discards it, and the page still ships.
    let it = run(&page(
        r"\setbox255=\vbox{} \output={\shipout\box255}
          \setbox0=\hbox{\vrule height 20pt width 1pt}\box0 \penalty-10000",
    ));
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::Box255NotVoid)),
        "{:?}",
        it.diagnostics()
    );
    assert_eq!(it.pages().len(), 1);
}

#[test]
fn rule_failure_a_non_void_box255_is_discarded_before_output_1() {
    // A void \box255 has nothing to report.
    let it = run(&page(
        r"\output={\shipout\box255}
          \setbox0=\hbox{\vrule height 20pt width 1pt}\box0 \penalty-10000",
    ));
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::Box255NotVoid)),
        "{:?}",
        it.diagnostics()
    );
}

// AnOutputRoutineMustEmptyBox255
// ----------------------------------------------------------------

#[test]
fn rule_success_an_output_routine_must_empty_box255() {
    // The routine assigns \box255 locally; unsaving the output group puts
    // the page back, so the leftover is reported and discarded.
    let it = run(&page(
        r"\output={\setbox255=\vbox{}}
          \setbox0=\hbox{\vrule height 20pt width 1pt}\box0 \penalty-10000",
    ));
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::OutputRoutineDidNotUseAll)),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn rule_failure_an_output_routine_must_empty_box255_1() {
    // A routine that ships \box255 leaves it void.
    let it = run(&page(
        r"\output={\shipout\box255}
          \setbox0=\hbox{\vrule height 20pt width 1pt}\box0 \penalty-10000",
    ));
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::OutputRoutineDidNotUseAll)),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn rule_failure_unbalanced_output_routine_keeps_the_base_level() {
    let it = run(&page(
        r"\vsize=30pt \output={\begingroup\shipout\box255}
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000
          \hbox{after}\message{AFTER}",
    ));
    assert!(it.transcript().contains("AFTER"), "{}", it.transcript());
    assert_eq!(it.pages().len(), 1);
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::ExtraBrace { .. })),
        "unbalanced output routine must report an extra brace"
    );
}

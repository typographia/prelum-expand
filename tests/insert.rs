//! Insertions: \insert<n>{...}, the room it takes from the page, and the
//! box it fills when the page fires.
//!
//! Test names follow the obligations in spec/insert.allium.  The numbers are
//! pdftex's, from the same input.

use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::new(CatcodeTable::plain());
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
fn rule_success_an_insertion_that_does_not_fit_is_held_over() {
    // \dimen0=10pt cannot hold 20pt, so the class overflows: the goal is
    // untouched, the box stays void, and the node is held for the next page.
    let it = run(&page(
        r"\dimen0=10pt \count0=1000
          \insert0{\vskip 20pt}\showthe\pagegoal
          \penalty-10000
          \showbox0\showthe\insertpenalties",
    ));
    assert_eq!(it.transcript(), "> 100.0pt.\n> \\box0=void\n> 1.\n");
}

#[test]
fn rule_success_a_held_over_insertion_pays_its_floating_penalty() {
    // The first insertion overflows the class; the second pays
    // \floatingpenalty at once and takes no room.
    let it = run(&page(
        r"\dimen0=10pt \count0=1000 \floatingpenalty=100
          \insert0{\vskip 20pt}\insert0{\vskip 1pt}
          \showthe\insertpenalties\showthe\pagegoal",
    ));
    assert_eq!(it.transcript(), "> 100.\n> 100.0pt.\n");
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

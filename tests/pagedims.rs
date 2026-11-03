//! The page dimensions.
//!
//! Test names follow the obligations in spec/pagedims.allium.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn rule_success_an_empty_page_has_its_initial_dimensions() {
    assert_eq!(
        run("\\showthe\\pagegoal").transcript(),
        "> 16383.99998pt.\n"
    );
    assert_eq!(run("\\showthe\\pagetotal").transcript(), "> 0.0pt.\n");
    assert_eq!(run("\\showthe\\pageshrink").transcript(), "> 0.0pt.\n");
    assert_eq!(run("\\showthe\\pagedepth").transcript(), "> 0.0pt.\n");
    assert_eq!(run("\\showthe\\pagestretch").transcript(), "> 0.0pt.\n");
    assert_eq!(run("\\showthe\\pagefilstretch").transcript(), "> 0.0pt.\n");
    assert_eq!(run("\\showthe\\pagefillstretch").transcript(), "> 0.0pt.\n");
    assert_eq!(
        run("\\showthe\\pagefilllstretch").transcript(),
        "> 0.0pt.\n"
    );
}

#[test]
fn rule_failure_an_empty_page_has_its_initial_dimensions_1() {
    // The goal is a real dimension, not zero: as an integer it is max_dimen.
    assert_eq!(
        run("\\count0=\\pagegoal \\showthe\\count0").transcript(),
        "> 1073741823.\n"
    );
}

#[test]
fn rule_success_a_page_dimension_is_a_dimen() {
    // A dimen prints with its unit, which an integer would not have.
    assert_eq!(run("\\showthe\\pageshrink").transcript(), "> 0.0pt.\n");
}

#[test]
fn rule_failure_a_page_dimension_is_a_dimen_1() {
    // At the integer level the scaled points are the value, with no unit.
    assert_eq!(
        run("\\count1=\\pageshrink \\showthe\\count1").transcript(),
        "> 0.\n"
    );
}

#[test]
fn rule_success_a_page_quantity_can_be_assigned() {
    // The equals sign is optional, and the value is read back as a dimension.
    assert_eq!(
        run("\\hbox{\\vrule height 1pt width 1pt}\\pagefilstretch-1pt\\showthe\\pagefilstretch")
            .transcript(),
        "> -1.0pt.\n"
    );
    assert_eq!(
        run("\\hbox{\\vrule height 1pt width 1pt}\\pagegoal=5pt\\showthe\\pagegoal").transcript(),
        "> 5.0pt.\n"
    );
}

#[test]
fn rule_failure_a_page_quantity_can_be_assigned_1() {
    // Before the first contribution page_so_far is not read, so the stored
    // value is invisible.
    assert_eq!(
        run("\\pagefilstretch=5pt\\showthe\\pagefilstretch").transcript(),
        "> 0.0pt.\n"
    );
}

#[test]
fn rule_success_an_assigned_page_goal_is_not_read_while_the_page_is_empty() {
    // The assignment is stored, but an empty page does not consult it.
    assert_eq!(
        run("\\pagegoal=5pt\\showthe\\pagegoal").transcript(),
        "> 16383.99998pt.\n"
    );
}

#[test]
fn rule_failure_an_assigned_page_goal_is_not_read_while_the_page_is_empty_1() {
    // Once the page has begun the same assignment is read back.
    assert_eq!(
        run("\\hbox{\\vrule height 1pt width 1pt}\\pagegoal=5pt\\showthe\\pagegoal").transcript(),
        "> 5.0pt.\n"
    );
}

#[test]
fn rule_success_a_page_quantity_is_not_saved_by_a_group() {
    // page_so_far is not a parameter, so the group has nothing to restore.
    assert_eq!(
        run("\\hbox{\\vrule height 1pt width 1pt}{\\pagefilstretch=5pt}\\showthe\\pagefilstretch")
            .transcript(),
        "> 5.0pt.\n"
    );
}

#[test]
fn rule_failure_a_page_quantity_is_not_saved_by_a_group_1() {
    // \global is accepted and changes nothing either: there is no save stack
    // entry for it to override.
    assert_eq!(
        run("\\hbox{\\vrule height 1pt width 1pt}\\global\\pageshrink=3pt\\showthe\\pageshrink")
            .transcript(),
        "> 3.0pt.\n"
    );
}

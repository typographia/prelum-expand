//! The page dimensions.
//!
//! Test names follow the obligations in spec/pagedims.allium.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::new(CatcodeTable::plain());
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

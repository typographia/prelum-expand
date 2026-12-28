//! The interaction modes.
//!
//! Test names follow the obligations in spec/interaction.allium.

use prelum_expand::{DiagnosticKind, Interaction, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn mode(it: &Interpreter) -> Interaction {
    it.expander().eqtb().interaction()
}

#[test]
fn rule_success_every_run_starts_in_error_stop_mode() {
    assert_eq!(mode(&run("")), Interaction::ErrorStop);
}

#[test]
fn rule_failure_every_run_starts_in_error_stop_mode_1() {
    assert_ne!(mode(&run("\\batchmode")), Interaction::ErrorStop);
}

#[test]
fn rule_success_a_mode_primitive_sets_the_interaction() {
    assert_eq!(mode(&run("\\batchmode")), Interaction::Batch);
    assert_eq!(mode(&run("\\nonstopmode")), Interaction::Nonstop);
    assert_eq!(mode(&run("\\scrollmode")), Interaction::Scroll);
    assert_eq!(mode(&run("\\errorstopmode")), Interaction::ErrorStop);
}

#[test]
fn rule_failure_a_mode_primitive_sets_the_interaction_1() {
    // The last primitive read wins.
    assert_eq!(mode(&run("\\batchmode\\scrollmode")), Interaction::Scroll);
}

#[test]
fn rule_success_the_interaction_is_not_restored_by_a_group() {
    assert_eq!(mode(&run("\\scrollmode{\\batchmode}")), Interaction::Batch);
}

#[test]
fn rule_failure_the_interaction_is_not_restored_by_a_group_1() {
    // A group that sets no mode leaves the value alone.
    assert_eq!(mode(&run("\\scrollmode{x}")), Interaction::Scroll);
}

#[test]
fn rule_success_the_mode_number_is_the_mode() {
    // \interactionmode is the mode as a number: 0 batch, 1 nonstop,
    // 2 scroll, 3 errorstop (pdftex.web:37739).
    assert_eq!(run("\\showthe\\interactionmode").transcript(), "> 3.\n");
    // The mode primitives print a newline first (new_interaction).
    assert_eq!(
        run("\\batchmode\\showthe\\interactionmode\\end").transcript(),
        "\n> 0.\n"
    );
    assert_eq!(mode(&run("\\interactionmode=2")), Interaction::Scroll);
    // alter_integer calls new_interaction, which prints the line break.
    assert_eq!(run("\\interactionmode=2").transcript(), "\n");
}

#[test]
fn rule_failure_the_mode_number_is_the_mode_1() {
    // Reading the number does not set the mode.
    assert_eq!(
        mode(&run("\\scrollmode\\showthe\\interactionmode")),
        Interaction::Scroll
    );
}

#[test]
fn rule_success_a_bad_mode_number_is_reported() {
    // A number outside 0 to 3 is reported and the mode keeps its value
    // (pdftex.web:37753).
    let it = run("\\scrollmode\\interactionmode=9");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::BadInteractionMode(9)),
        "{:?}",
        it.diagnostics()
    );
    assert_eq!(mode(&it), Interaction::Scroll);
}

#[test]
fn rule_failure_a_bad_mode_number_is_reported_1() {
    // Three is inside the range, so it is not reported.
    let it = run("\\interactionmode=3");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// ----------------------------------------------------------------
// The two things the mode is observable through
// ----------------------------------------------------------------

#[test]
fn a_mode_primitive_starts_a_new_line() {
    // new_interaction calls print_ln before it stores the mode.
    assert_eq!(run("\\nonstopmode\\end").transcript(), "\n");
    assert_eq!(
        run("\\message{a}\\nonstopmode\\message{b}\\end").transcript(),
        "a\nb"
    );
}

#[test]
fn a_mode_primitive_is_an_assignment() {
    // set_interaction is in the Assignments section, so the hook fires.
    assert_eq!(
        run("\\def\\x{\\message{after}}\\afterassignment\\x\\nonstopmode\\end").transcript(),
        "\nafter"
    );
}

#[test]
fn show_prints_a_mode_primitive_by_name() {
    assert_eq!(
        run("\\show\\errorstopmode").transcript(),
        "> \\errorstopmode=\\errorstopmode.\n"
    );
}

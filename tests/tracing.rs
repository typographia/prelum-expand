//! `\tracingmacros` (tex.web:7970): what a macro call looks like in the
//! transcript.
//!
//! The format is TeX's, and it is what makes a trace comparable with the
//! log `pdflatex` writes for the same document -- the instrument for
//! finding where two engines' expansion differs.

use prelum_expand::{Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable};

fn run(source: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", source.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn rule_success_tracingmacros_names_the_macro_its_parameters_and_its_arguments() {
    let it = run("\\def\\a#1#2{[#2/#1]}\\tracingmacros=1 \\a xy z");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(
        it.transcript(),
        "\\a #1#2->[#2/#1]\n#1<-x\n#2<-y\n\n",
        "a macro call is its name, its parameter text, its body, then each argument"
    );
}

#[test]
fn rule_failure_tracingmacros_says_nothing_when_it_is_off() {
    let it = run("\\def\\a{body}\\a");
    assert_eq!(it.transcript(), "");
}

#[test]
fn rule_success_tracingmacros_traces_a_macro_with_no_arguments() {
    let it = run("\\def\\a{B}\\tracingmacros=1 \\a");
    assert_eq!(it.transcript(), "\\a ->B\n\n");
}

// ---------------------------------------------------------------
// `\tracingcommands` (tex.web:20074) and `\tracingrestores`
// (tex.web:6095).
// ---------------------------------------------------------------

#[test]
fn rule_success_tracingcommands_names_each_command_and_states_the_mode_once() {
    let it = run("\\tracingcommands=1 \\count0=1 \\count1=2");
    assert_eq!(
        it.transcript(),
        "{vertical mode: \\count}\n{\\count}\n",
        "the mode prefix is printed only when the mode changes (tex.web:6423)"
    );
}

#[test]
fn rule_success_tracingcommands_level_two_also_traces_expandable_tokens() {
    let it = run("\\tracingcommands=2 \\iftrue x\\fi");
    assert_eq!(
        it.transcript(),
        "{vertical mode: \\iftrue}\n{true}\n{the letter x}\n\
         {horizontal mode: the letter x}\n{\\fi}\n",
        "a conditional prints its name and then its value"
    );
}

#[test]
fn rule_success_tracingcommands_one_does_not_trace_expandable_tokens() {
    // A conditional is consumed by `expand`, which traces only when
    // `tracing_commands>1` (tex.web:7682).
    let it = run("\\tracingcommands=1 \\iftrue\\fi");
    assert_eq!(it.transcript(), "");
}

#[test]
fn rule_success_tracingcommands_names_displayed_math() {
    let it = run("\\tracingcommands=1 $$a$$");
    assert_eq!(
        it.transcript(),
        "{vertical mode: math shift character $}\n\
         {horizontal mode: math shift character $}\n\
         {display math mode: the letter a}\n{math shift character $}\n"
    );
}

#[test]
fn rule_success_a_prefix_is_traced_but_the_assignment_it_modifies_is_not() {
    // `prefixed_command` reads the assignment itself (tex.web:22725), so
    // only the prefix appears at level one.
    let it = run("\\tracingcommands=1 \\count0=1 \\global\\count1=2");
    assert_eq!(
        it.transcript(),
        "{vertical mode: \\count}\n{\\global}\n"
    );
}

#[test]
fn rule_success_tracingrestores_names_the_value_a_group_puts_back() {
    let it = run("\\tracingrestores=1 {\\count0=5}\\relax");
    // The value the group puts back is plain's `\pageno`, 1.
    assert_eq!(it.transcript(), "{restoring \\count0=1}\n");
}

#[test]
fn rule_success_tracingrestores_prints_one_line_per_slot_per_group() {
    // TeX saves a slot once per group (`eq_save`, tex.web:5995), so the
    // second assignment does not add a line.
    let it = run("\\tracingrestores=1 {\\count0=1\\count0=2}\\relax");
    assert_eq!(it.transcript(), "{restoring \\count0=1}\n");
}

#[test]
fn rule_success_tracingrestores_says_retaining_when_a_global_survives() {
    // The global assignment is at `level_one`, so the save gives way
    // (tex.web:6080).
    // `\count0` is plain's `\pageno` 1 already: assigning 1 would be e-TeX's
    // `reassigning` and save nothing, so the local assignment changes it.
    let it = run("\\tracingrestores=1 {\\count0=5\\global\\count0=2}\\relax");
    assert_eq!(it.transcript(), "{retaining \\count0=2}\n");
}

#[test]
fn rule_success_tracingrestores_prints_a_meaning_back_as_eqtb_shows_it() {
    let it = run("\\tracingrestores=1 {\\def\\a{x}}\\relax");
    assert_eq!(it.transcript(), "{restoring \\a=undefined}\n");
}

// ---------------------------------------------------------------
// `\tracingassigns` (etex.ch:6017, `assign_trace`): both sides of
// an assignment, with the `changing` / `reassigning` / `into` word and
// the globally prefix TeX uses.
// ---------------------------------------------------------------

#[test]
fn rule_success_tracingassigns_turns_itself_on_with_only_an_into_line() {
    // The changing line is suppressed while the parameter is still zero, and
    // the assignment turns it on before the into line is printed.  Turning it
    // off again prints the changing line but no into line, and the count4
    // assignment that follows is outside the trace.
    let it = run("\\tracingassigns=1\\count0=7\\tracingassigns=0\\count4=2");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n{changing \\count0=1}\n{into \\count0=7}\n\
         {changing \\tracingassigns=1}\n"
    );
}

#[test]
fn rule_success_tracingassigns_reassigns_a_word_when_the_value_is_unchanged() {
    // eq_word_define compares the integer, so a second equal assignment is
    // one reassigning line and no into line (etex.ch:6017).
    let it = run("\\tracingassigns=1\\count1=5\\count1=5\\dimen0=1pt\\dimen0=1pt");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\count1=0}\n{into \\count1=5}\n{reassigning \\count1=5}\n\
         {changing \\dimen0=0.0pt}\n{into \\dimen0=1.0pt}\n{reassigning \\dimen0=1.0pt}\n"
    );
}

#[test]
fn rule_success_tracingassigns_never_reassigns_a_glue_or_token_list() {
    // Glue specifications and token lists are compared by pointer in TeX, so
    // a fresh value with the same text is still changing.
    let it = run("\\tracingassigns=1\\skip0=1pt\\skip0=1pt\\toks0={a}\\toks0={a}");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\skip0=0.0pt}\n{into \\skip0=1.0pt}\n\
         {changing \\skip0=1.0pt}\n{into \\skip0=1.0pt}\n\
         {changing \\toks0=}\n{into \\toks0=a}\n\
         {changing \\toks0=a}\n{into \\toks0=a}\n"
    );
}

#[test]
fn rule_success_tracingassigns_prints_a_macro_definition_both_ways() {
    // Two \defs of the same body are different macro pointers, so the second
    // is changing; \let of the same meaning is reassigning (etex.ch:6017).
    let it = run("\\tracingassigns=1\\def\\x{a}\\def\\x{a}\\let\\y\\x\\let\\y\\x");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\x=undefined}\n{into \\x=macro:->a}\n\
         {changing \\x=macro:->a}\n{into \\x=macro:->a}\n\
         {changing \\y=undefined}\n{into \\y=macro:->a}\n\
         {reassigning \\y=macro:->a}\n"
    );
}

#[test]
fn rule_success_tracingassigns_says_globally_changing_and_always_prints_into() {
    // geq_word_define has no reassigning case: even an equal global
    // assignment prints globally changing and into (etex.ch:6017).
    let it = run("\\tracingassigns=1\\count3=4\\global\\count3=4\\tracingassigns=0");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\count3=0}\n{into \\count3=4}\n\
         {globally changing \\count3=4}\n{into \\count3=4}\n\
         {changing \\tracingassigns=1}\n"
    );
}

#[test]
fn rule_success_tracingassigns_precedes_the_restoring_line() {
    // The into line belongs to the assignment; the restoring line is printed
    // when the group closes, so it comes after (restore_trace, tex.web:6095).
    let it = run(
        "\\tracingassigns=1\\tracingrestores=1{\\count2=3}\
         \\tracingassigns=0\\tracingrestores=0",
    );
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\tracingrestores=0}\n{into \\tracingrestores=1}\n\
         {changing \\count2=0}\n{into \\count2=3}\n\
         {restoring \\count2=0}\n\
         {changing \\tracingassigns=1}\n"
    );
}

#[test]
fn rule_success_tracingassigns_traces_an_assignment_in_a_macro_argument() {
    let it = run("\\tracingassigns=1\\def\\a#1{#1}\\a{\\count5=9}\\tracingassigns=0");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\a=undefined}\n{into \\a=macro:#1->#1}\n\
         {changing \\count5=0}\n{into \\count5=9}\n\
         {changing \\tracingassigns=1}\n"
    );
}

#[test]
fn rule_success_tracingassigns_traces_a_code_table_as_an_integer() {
    let it = run("\\tracingassigns=1\\mathcode`A=\"1234\\tracingassigns=0");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\mathcode65=28993}\n{into \\mathcode65=4660}\n\
         {changing \\tracingassigns=1}\n"
    );
}

#[test]
fn rule_success_tracingassigns_reassigns_a_catcode() {
    // A catcode lives in the tokenizer, but TeX prints it from the eqtb slot
    // and compares the value, so setting it to what it already is reassigns.
    let it = run("\\tracingassigns=1\\catcode`\\+=12\\tracingassigns=0");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n{reassigning \\catcode43=12}\n{changing \\tracingassigns=1}\n"
    );
}

#[test]
fn rule_failure_tracingassigns_prints_nothing_when_it_is_zero() {
    let it = run("\\tracingassigns=0\\count0=1\\dimen0=2pt\\def\\x{a}\\relax");
    assert_eq!(it.transcript(), "");
}

#[test]
fn rule_success_tracingassigns_shows_the_relax_a_shorthand_def_sets_first() {
    // shorthand_def gives the name a \relax meaning before scanning the
    // operand, so \tracingassigns sees two definitions (tex.web:22908).
    let it = run("\\tracingassigns=1\\countdef\\ca=3\\tracingassigns=0");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n\
         {changing \\ca=undefined}\n{into \\ca=\\relax}\n\
         {changing \\ca=\\relax}\n{into \\ca=\\count3}\n\
         {changing \\tracingassigns=1}\n"
    );
}


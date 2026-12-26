//! LuaTeX's `\toksapp` combine-token primitives.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn toksapp_appends_and_tokspre_prepends() {
    let it = run(r"\toks0={a}\toksapp0{b}\tokspre0{c}\message{[\the\toks0]}");
    assert_eq!(it.transcript(), "[cab]");
}

#[test]
fn a_combine_target_may_be_a_token_register_primitive() {
    let it = run(r"\toksdef\t=3 \toksapp\t{x}\message{[\the\toks3]}");
    assert_eq!(it.transcript(), "[x]");
}

#[test]
fn a_void_register_takes_the_source_list() {
    let it = run(r"\toksapp4{x}\message{[\the\toks4]}");
    assert_eq!(it.transcript(), "[x]");
}

#[test]
fn the_e_form_expands_the_source_and_the_plain_form_does_not() {
    let plain = run(r"\def\z{Z}\toks1={x}\toksapp1{\z}\showthe\toks1");
    assert!(plain.transcript().contains(r"\z"), "{}", plain.transcript());
    let expanded = run(r"\def\z{Z}\toks1={x}\etoksapp1{\z}\showthe\toks1");
    assert!(expanded.transcript().contains("xZ"), "{}", expanded.transcript());
}

#[test]
fn the_g_and_x_forms_assign_globally() {
    let local = run(r"\toks2={a}{\toksapp2{b}}\message{[\the\toks2]}");
    assert_eq!(local.transcript(), "[a]");
    let global = run(r"\toks2={a}{\gtoksapp2{b}}\message{[\the\toks2]}");
    assert_eq!(global.transcript(), "[ab]");
    let expanded = run(r"\def\z{Z}\toks2={a}{\xtoksapp2{\z}}\message{[\the\toks2]}");
    assert_eq!(expanded.transcript(), "[aZ]");
}

#[test]
fn scantextokens_reads_a_balanced_text_back() {
    let it = run(r"\scantextokens{\relax}\message{[ok]}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("[ok]"), "{}", it.transcript());
}

#[test]
fn begincsname_leaves_an_undefined_name_undefined() {
    let defined = run(r"\def\a{x}\edef\b{\begincsname a\endcsname}\message{[\b]}");
    assert_eq!(defined.transcript(), "[x]");
    let undefined =
        run(r"\edef\b{\begincsname nosuch\endcsname}\ifdefined\nosuch\message{defined}\else\message{undefined}\fi");
    assert_eq!(undefined.transcript(), "undefined");
}

#[test]
fn csstring_prints_a_control_sequence_without_the_escape() {
    let it = run(r"\def\a{x}\edef\s{\csstring\a}\message{[\s]}");
    assert_eq!(it.transcript(), "[a]");
}

#[test]
fn letcharcode_gives_an_active_character_a_meaning() {
    let it = run(r"\def\a{x}\letcharcode65=\a\catcode`A=13 \message{A}");
    assert_eq!(it.transcript(), "x");
}

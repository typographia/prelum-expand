//! LuaTeX's parameter families: storage, assignment and group restore.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn lua_geometry_and_direction_parameters_assign() {
    let it = run(r"\pagewidth=100pt\pageheight=50pt\textdir=1\showthe\pagewidth\showthe\pageheight\showthe\textdir");
    assert!(it.transcript().contains("> 100.0pt."), "{}", it.transcript());
    assert!(it.transcript().contains("> 50.0pt."), "{}", it.transcript());
    assert!(it.transcript().contains("> 1."), "{}", it.transcript());
}

#[test]
fn lua_math_and_hyphenation_parameters_assign() {
    let it = run(r"\protrudechars=2\hyphenationbounds=1\pxdimen=1pt\showthe\protrudechars\showthe\hyphenationbounds\showthe\pxdimen");
    assert!(it.transcript().contains("> 2."), "{}", it.transcript());
    assert!(it.transcript().contains("> 1."), "{}", it.transcript());
    assert!(it.transcript().contains("> 1.0pt."), "{}", it.transcript());
}

#[test]
fn lua_glue_parameter_assigns_and_restores_in_a_group() {
    let it = run(r"\mathsurroundskip=3pt{\mathsurroundskip=7pt\showthe\mathsurroundskip}\showthe\mathsurroundskip");
    let text = it.transcript();
    assert!(text.contains("> 7.0pt."), "{text}");
    assert!(text.contains("> 3.0pt."), "{text}");
}

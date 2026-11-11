//! LuaTeX's category-code tables: `\catcodetable`, `\initcatcodetable` and
//! `\savecatcodetable`.
//!
//! The names exist only in the Lua personality, so the harness gives the
//! interpreter a source that runs nothing.  A `\message` is written after
//! the switch back: a table that is not the document's has no braces, so a
//! message inside it is not a message.

use prelum_expand::{Interpreter, LuaOutput, LuaSource};
use prelum_input::{BytesSource, CatcodeTable};

/// A source for the tests that only need `\directlua` to exist.
struct NoLua;

impl LuaSource for NoLua {
    fn run(&mut self, _code: &[u8]) -> Result<LuaOutput, String> {
        Ok(LuaOutput::default())
    }
}

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_lua_source(Box::new(NoLua));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn a_table_keeps_the_catcodes_it_had() {
    // The sequence `lualatex` answers 11, 12, 11 to: table 1 gets 63=11,
    // table 0 keeps 63=12, and switching back and forth sees each again.
    let it = run(concat!(
        "\\catcode63=12",
        "\\initcatcodetable1 \\catcodetable1 \\catcode63=11 \\count1=\\catcode63",
        "\\catcodetable0 \\count2=\\catcode63",
        "\\catcodetable1 \\count3=\\catcode63",
        "\\catcodetable0",
        "\\message{\\the\\count1,\\the\\count2,\\the\\count3}",
    ));
    assert_eq!(it.transcript(), "11,12,11");
}

#[test]
fn savecatcodetable_copies_the_table_in_force() {
    let it = run(concat!(
        "\\catcode63=11 \\savecatcodetable2 \\catcode63=12",
        "\\catcodetable2 \\count1=\\catcode63",
        "\\catcodetable0 \\count2=\\catcode63",
        "\\message{\\the\\count1,\\the\\count2}",
    ));
    assert_eq!(it.transcript(), "11,12");
}

#[test]
fn initcatcodetable_restores_the_initial_catcodes() {
    // `A` is a letter in the initial table, whatever the current one says.
    let it = run(concat!(
        "\\catcode65=12 \\count1=\\catcode65",
        "\\initcatcodetable1 \\catcodetable1 \\count2=\\catcode65",
        "\\catcodetable0",
        "\\message{\\the\\count1,\\the\\count2}",
    ));
    assert_eq!(it.transcript(), "12,11");
}

#[test]
fn switching_to_a_table_that_was_never_made_is_an_error() {
    let it = run("\\catcodetable7 \\message{after}");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, prelum_expand::DiagnosticKind::InvalidCatcodeTable)));
    // The table in force stays, so the run goes on where it was.
    assert_eq!(it.transcript(), "after");
}

#[test]
fn saving_onto_the_table_in_force_is_an_error() {
    let it = run("\\savecatcodetable0");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, prelum_expand::DiagnosticKind::InvalidCatcodeTable)));
}

//! `\directlua`: the chunk is a general text, and what it writes is read
//! back as input.  The interpreter itself is not here -- a `LuaSource` is a
//! host's, and the engine's job is only where the bytes go.

use std::cell::RefCell;
use std::rc::Rc;

use prelum_expand::{DiagnosticKind, Interpreter, LuaSource, Stop};
use prelum_input::{BytesSource, CatcodeTable};

/// What the engine handed to the source, for the test to read.
type Seen = Rc<RefCell<Vec<u8>>>;

/// A source that records the chunk and answers with a fixed text.
struct Stub {
    answer: Result<Vec<u8>, String>,
    seen: Seen,
}

impl LuaSource for Stub {
    fn run(&mut self, code: &[u8]) -> Result<Vec<u8>, String> {
        *self.seen.borrow_mut() = code.to_vec();
        self.answer.clone()
    }
}

fn run(src: &str, answer: Result<Vec<u8>, String>) -> (Interpreter, Seen) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_lua_source(Box::new(Stub {
        answer,
        seen: Rc::clone(&seen),
    }));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    (it, seen)
}

#[test]
fn the_chunk_is_the_general_text() {
    // A general text is expanded, which is what `\directlua` promises: the
    // chunk Lua sees is `tex.print(1+1)`, not `tex.print(\a)`.
    let (_it, seen) = run("\\def\\a{1+1}\\directlua{tex.print(\\a)}", Ok(Vec::new()));
    assert_eq!(*seen.borrow(), b"tex.print(1+1)");
}

#[test]
fn what_the_chunk_wrote_is_read_as_input() {
    // `\message` puts a space before its text unless the transcript is at
    // the start of a line (tex.web:23556), which is the one space here.
    let (it, _seen) = run(
        "\\directlua{x}\\message{after}",
        Ok(b"\\message{lua}".to_vec()),
    );
    assert_eq!(it.transcript(), "lua after");
}

#[test]
fn a_chunk_with_nothing_to_say_reads_nothing() {
    let (it, _seen) = run("\\directlua{x}\\message{after}", Ok(Vec::new()));
    assert_eq!(it.transcript(), "after");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn a_raised_chunk_is_a_diagnostic_and_the_run_goes_on() {
    let (it, _seen) = run(
        "\\directlua{x}\\message{after}",
        Err("attempt to call a nil value".to_string()),
    );
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::LuaError { .. })));
    assert_eq!(it.transcript(), "after");
}

#[test]
fn without_a_source_directlua_is_undefined() {
    // The name is LuaTeX's alone: a pdfTeX run must leave it undefined, and
    // `latex.ltx` decides which engine it is by exactly that test.
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\ifx\\directlua\\undefined\\message{undefined}\\fi".to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "undefined");
}

//! `\directlua`: the chunk is a general text, and what it writes is read
//! back as input.  The interpreter itself is not here -- a `LuaSource` is a
//! host's, and the engine's job is only where the bytes go.

use std::cell::RefCell;
use std::rc::Rc;

use prelum_expand::{
    ChunkDestination, DiagnosticKind, Interpreter, LuaChunk, LuaOutput, LuaSource, Stop,
};
use prelum_input::{BytesSource, CatcodeTable};

/// What the engine handed to the source, for the test to read.
type Seen = Rc<RefCell<Vec<u8>>>;

/// A source that records the chunk and answers with a fixed text.
struct Stub {
    answer: Result<LuaOutput, String>,
    seen: Seen,
}

impl LuaSource for Stub {
    fn run(&self, code: &[u8]) -> Result<LuaOutput, String> {
        *self.seen.borrow_mut() = code.to_vec();
        self.answer.clone()
    }
}

fn run(src: &str, answer: Result<LuaOutput, String>) -> (Interpreter, Seen) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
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
    let (_it, seen) = run(
        "\\def\\a{1+1}\\directlua{tex.print(\\a)}",
        Ok(LuaOutput::default()),
    );
    assert_eq!(*seen.borrow(), b"tex.print(1+1)");
}

#[test]
fn a_blank_line_in_the_chunk_becomes_a_newline() {
    // TeX reads the blank line as `\par`; LuaTeX writes that token into the
    // chunk as a newline, so Lua accepts it and the blank line acts as
    // script whitespace (babel's luababel.def relies on this).
    let (_it, seen) = run(
        "\\directlua{local x = 1\n\nlocal y = 2}",
        Ok(LuaOutput::default()),
    );
    assert_eq!(*seen.borrow(), b"local x = 1 \nlocal y = 2");
}

#[test]
fn what_the_chunk_wrote_is_read_as_input() {
    // `\message` puts a space before its text unless the transcript is at
    // the start of a line (tex.web:23556), which is the one space here.
    let (it, _seen) = run(
        "\\directlua{x}\\message{after}",
        Ok(LuaOutput {
            chunks: vec![LuaChunk {
                text: b"\\message{lua}".to_vec(),
                other: false,
                catcode: None, catcode_table: None,
                destination: ChunkDestination::Input,
            }],
            primitives: Vec::new(),
            boxes: Vec::new(),
            toks: Vec::new(),
            reads: Vec::new(),
        }),
    );
    assert_eq!(it.transcript(), "lua after");
}

#[test]
fn a_chunk_with_nothing_to_say_reads_nothing() {
    let (it, _seen) = run("\\directlua{x}\\message{after}", Ok(LuaOutput::default()));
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
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\ifx\\directlua\\undefined\\message{undefined}\\fi".to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "undefined");
}

#[test]
fn enableprimitives_defines_the_alias_the_chunk_asks_for() {
    // `tex.enableprimitives('pgfutil@', {'luaescapestring'})` is how pgf
    // reaches the primitive: the definition happens after the chunk, and
    // the document uses it later.
    let (it, _seen) = run(
        "\\directlua{x}\\message{\\pgfutil@luaescapestring{a\"b}}",
        Ok(LuaOutput {
            chunks: Vec::new(),
            primitives: vec![("pgfutil@".to_string(), "luaescapestring".to_string())],
            boxes: Vec::new(),
            toks: Vec::new(),
            reads: Vec::new(),
        }),
    );
    assert_eq!(it.transcript(), "a\\\"b");
}

#[test]
fn luaescapestring_escapes_what_lua_reads_specially() {
    let (it, _seen) = run(
        "\\message{\\luaescapestring{a\"b'c}}",
        Ok(LuaOutput::default()),
    );
    assert_eq!(it.transcript(), "a\\\"b\\'c");
}

#[test]
fn an_unknown_primitive_name_is_skipped() {
    // LuaTeX skips a name it has no primitive for (ltexlib.c:2770); a
    // package asks for a whole engine family's list and uses what exists.
    let (it, _seen) = run(
        "\\directlua{x}\\message{after}",
        Ok(LuaOutput {
            chunks: Vec::new(),
            primitives: vec![(String::new(), "nosuchprimitive".to_string())],
            boxes: Vec::new(),
            toks: Vec::new(),
            reads: Vec::new(),
        }),
    );
    assert!(it.diagnostics().is_empty());
    assert_eq!(it.transcript(), "after");
}

#[test]
fn directlua_expands_inside_an_edef() {
    // `\directlua` is a convert, not a command: pdftexcmds builds
    // `\edef\y{\pdftexcmds@directlua{...getversion()}}` and compares the
    // result, so a chunk that is merely queued as input would leave the
    // macro body holding the call instead of its answer.
    let (it, _seen) = run(
        "\\edef\\y{\\directlua{x}}\\message{\\y}",
        Ok(LuaOutput {
            chunks: vec![LuaChunk {
                text: b"v0.33".to_vec(),
                other: true, catcode: None, catcode_table: None,
                destination: ChunkDestination::Input,
            }],
            primitives: Vec::new(),
            boxes: Vec::new(),
            toks: Vec::new(),
            reads: Vec::new(),
        }),
    );
    assert_eq!(it.transcript().trim_end(), "v0.33");
}

#[test]
fn write_output_is_other_characters() {
    // `tex.write` hands TeX characters, not a line of TeX: LuaTeX turns
    // each into an other character (`str_toks`), so a backslash is a
    // backslash and not the start of a control sequence.  pdftexcmds
    // depends on that through `\ltx@onelevel@sanitize`.
    let (it, _seen) = run(
        "\\directlua{x}",
        Ok(LuaOutput {
            chunks: vec![LuaChunk {
                text: b"\\a".to_vec(),
                other: true, catcode: None, catcode_table: None,
                destination: ChunkDestination::Input,
            }],
            primitives: Vec::new(),
            boxes: Vec::new(),
            toks: Vec::new(),
            reads: Vec::new(),
        }),
    );
    assert!(it
        .tokens()
        .contains(&prelum_input::Token::Char('\\', prelum_input::Catcode::Other)));
}

#[test]
fn print_output_is_read_as_tex() {
    // `tex.print` writes a line of TeX, so a control sequence in it runs.
    let (it, _seen) = run(
        "\\directlua{x}",
        Ok(LuaOutput {
            chunks: vec![LuaChunk {
                text: b"\\message{printed}".to_vec(),
                other: false,
                catcode: None, catcode_table: None,
                destination: ChunkDestination::Input,
            }],
            primitives: Vec::new(),
            boxes: Vec::new(),
            toks: Vec::new(),
            reads: Vec::new(),
        }),
    );
    assert_eq!(it.transcript(), "printed");
}

#[test]
fn ustack_passes_its_field_through() {
    // `amsmath` picks its Lua form of `\frac` whenever `\directlua` exists
    // -- `{\Ustack{\begingroup#1\endgroup\over#2}}` -- so without the name
    // every block that uses `\frac` under `--lua` stops at "Undefined
    // control sequence".  LuaTeX's `\Ustack` stacks with the current math
    // style; this engine's math model is TeX's, where the field is already
    // a braced list, so the definition hands the argument on unchanged.
    let (it, _seen) = run("\\setbox0=\\hbox{\\Ustack{ok}}\\message{done}", Ok(LuaOutput::default()));
    assert!(
        !it
            .diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })),
        "{:?}",
        it.diagnostics()
    );
    assert_eq!(it.transcript(), "done");
}

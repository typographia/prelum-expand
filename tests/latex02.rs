//! P0 LATEX-02: `\showstream`, newer web2c/LaTeX3 primitives, and their
//! error-suppression switches.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use prelum_expand::{DiagnosticKind, FileSink, FileSource, Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

struct Sink(Rc<RefCell<HashMap<String, String>>>);

impl FileSink for Sink {
    fn write(&mut self, name: &str, text: &str) -> bool {
        self.0.borrow_mut().insert(name.to_string(), text.to_string());
        true
    }
}

fn run_to_files(src: &str) -> (Interpreter, HashMap<String, String>) {
    let files = Rc::new(RefCell::new(HashMap::new()));
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.set_file_sink(Box::new(Sink(files.clone())));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    let map = files.borrow().clone();
    (it, map)
}

struct Files(HashMap<String, Vec<u8>>);

impl FileSource for Files {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).cloned()
    }
}

fn run_with_file(src: &str, name: &str, body: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    let mut map = HashMap::new();
    map.insert(name.to_string(), body.as_bytes().to_vec());
    it.set_file_source(Box::new(Files(map)));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

// ----------------------------------------------------------------
// \showstream
// ----------------------------------------------------------------

#[test]
fn showstream_defaults_to_minus_one_and_is_an_integer_parameter() {
    let it = run("\\showthe\\showstream");
    assert_eq!(it.transcript(), "> -1.\n");
}

#[test]
fn showstream_redirects_show_showthe_and_showtokens_to_the_open_stream() {
    let (it, files) = run_to_files(
        r"\immediate\openout0=out \showstream=0
          \show\relax
          \showthe\count0
          \showtokens{abc}
          \immediate\closeout0",
    );
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(
        files.get("out.tex").map(String::as_str),
        Some("\n> \\relax=\\relax\n\n> 1\n\n> abc\n")
    );
    assert_eq!(it.transcript(), "\\openout0 = `out.tex'.\n\n");
}

#[test]
fn showstream_redirects_showbox_and_prints_ok_without_error_context() {
    let (it, files) = run_to_files(
        r"\immediate\openout0=out \showstream=0
          \setbox0=\hbox{A}\showbox0
          \showstream=-1 \immediate\closeout0",
    );
    let out = files.get("out.tex").expect("out stream");
    assert!(out.starts_with("\n> \\box0=\n"), "{out:?}");
    assert!(out.contains("\\hbox("), "{out:?}");
    assert!(out.ends_with("\n\n\n! OK\n"), "{out:?}");
    // The redirected `! OK` is not an error on the transcript.
    assert_eq!(it.transcript(), "\\openout0 = `out.tex'.\n\n");
}

#[test]
fn showstream_redirects_showlists_showgroups_and_showifs() {
    let (_, files) = run_to_files(
        r"\immediate\openout0=out \showstream=0
          \showlists
          \showgroups
          \showifs
          \immediate\closeout0",
    );
    let out = files.get("out.tex").expect("out stream");
    assert!(
        out.contains("\n\n\n### vertical mode entered at line 0\n\nprevdepth ignored\n\n\n! OK\n"),
        "{out:?}"
    );
    assert!(out.contains("\n\n\n### bottom level\n\n\n! OK\n"), "{out:?}");
    assert!(
        out.contains("\n\n\n### no active conditionals\n\n\n! OK\n"),
        "{out:?}"
    );
}

#[test]
fn showstream_falls_back_when_the_stream_is_closed_or_not_a_write_stream() {
    // A closed stream, 16 (the terminal pseudo-stream), and -1 all use the
    // normal transcript.
    let it = run(
        r"\showstream=5 \show\relax
          \showstream=16 \show\relax
          \showstream=-1 \show\relax",
    );
    assert_eq!(
        it.transcript(),
        "> \\relax=\\relax.\n> \\relax=\\relax.\n> \\relax=\\relax.\n"
    );
}

#[test]
fn showstream_does_not_change_the_iow_stream_for_write() {
    // `\iow_show:n` writes to the number in showstream with `\write`, so
    // setting showstream to an open stream routes both writes and shows.
    let (it, files) = run_to_files(
        r"\immediate\openout0=out \showstream=0
          \immediate\write\showstream{line}
          \show\relax
          \immediate\closeout0",
    );
    assert_eq!(it.transcript(), "\\openout0 = `out.tex'.\n\n");
    assert_eq!(
        files.get("out.tex").map(String::as_str),
        Some("line\n\n> \\relax=\\relax\n")
    );
}

// ----------------------------------------------------------------
// \partokenname / \partokencontext
// ----------------------------------------------------------------

#[test]
fn partokenname_changes_the_token_a_blank_line_emits() {
    let it = run(concat!(
        "\\catcode`\\_=11 ",
        "\\partokenname\\_par ",
        "\\let\\origpar=\\par ",
        "\\let\\_par=\\origpar ",
        "\\def\\par{\\message{WRONG}} ",
        "\\def\\_par{\\message{PAR}\\origpar} ",
        "a\n\nb"
    ));
    assert_eq!(it.transcript(), "PAR");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn partokenname_does_not_rename_an_explicit_par() {
    let it = run(concat!(
        "\\catcode`\\_=11 ",
        "\\partokenname\\_par ",
        "\\let\\origpar=\\par ",
        "\\let\\_par=\\origpar ",
        "\\def\\par{\\message{EXPLICIT}\\origpar} ",
        "\\def\\_par{\\message{AUTO}\\origpar} ",
        "a\\par b"
    ));
    assert_eq!(it.transcript(), "EXPLICIT");
}

#[test]
fn partokencontext_zero_ends_a_vbox_paragraph_without_the_par_token() {
    let it = run(concat!(
        "\\let\\origpar=\\par ",
        "\\def\\par{\\message{PAR}\\origpar} ",
        "\\setbox0=\\vbox{a}"
    ));
    assert_eq!(it.transcript(), "");
}

#[test]
fn partokencontext_one_emits_the_par_token_at_the_end_of_a_vbox() {
    let it = run(concat!(
        "\\let\\origpar=\\par ",
        "\\def\\par{\\message{PAR}\\origpar} ",
        "\\partokencontext=1 ",
        "\\setbox0=\\vbox{a}"
    ));
    assert_eq!(it.transcript(), "PAR");
}

#[test]
fn partokencontext_two_also_ends_a_noalign_item_with_the_par_token() {
    let it = run(concat!(
        "\\let\\origpar=\\par ",
        "\\def\\par{\\message{PAR}\\origpar} ",
        "\\partokencontext=2 ",
        "\\setbox0=\\vbox{\\halign{#\\cr\\noalign{a}}}"
    ));
    assert_eq!(it.transcript(), "PAR");
}

#[test]
fn partokencontext_two_ends_a_valign_item_with_the_par_token() {
    let it = run(concat!(
        "\\let\\origpar=\\par ",
        "\\def\\par{\\message{PAR}\\origpar} ",
        "\\partokencontext=2 ",
        "\\setbox0=\\hbox{\\valign{#\\cr a\\cr}}"
    ));
    assert!(it.transcript().contains("PAR"), "{}", it.transcript());
}

// ----------------------------------------------------------------
// \tracingstacklevels
// ----------------------------------------------------------------

#[test]
fn tracingstacklevels_prefixes_and_abbreviates_macro_traces() {
    let it = run(concat!(
        "\\tracingmacros=2 \\tracingstacklevels=2 ",
        "\\def\\a#1{\\relax}\\def\\b#1{\\a{#1}}\\b1"
    ));
    assert_eq!(
        it.transcript(),
        "~.\\b #1->\\a {#1}\n#1<-1\n~~\\a \n"
    );
}

#[test]
fn tracingstacklevels_prints_input_traces_regardless_of_tracingmacros() {
    let it = run_with_file(
        "\\tracingstacklevels=2 \\input a ",
        "a",
        "\\message{in}",
    );
    assert!(
        it.transcript().contains("(./a.tex\n~.INPUT a.tex\n"),
        "{}",
        it.transcript()
    );
}

// ----------------------------------------------------------------
// \suppress*error
// ----------------------------------------------------------------

#[test]
fn suppresslongerror_hides_a_runaway_argument() {
    let loud = run("\\def\\a#1{} \\a{x\\par}");
    assert!(
        loud
            .diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::ParagraphEnded { .. })),
        "{:?}",
        loud.diagnostics()
    );
    let quiet = run("\\suppresslongerror=1 \\def\\a#1{\\message{after}} \\a{x\\par}");
    assert!(quiet.diagnostics().is_empty(), "{:?}", quiet.diagnostics());
    assert_eq!(quiet.transcript(), "after");
}

#[test]
fn suppressoutererror_allows_an_outer_macro_in_a_message() {
    let loud = run("\\outer\\def\\F{hoge}\\message{\\F}");
    assert!(
        loud
            .diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::ForbiddenControlSequence { .. })),
        "{:?}",
        loud.diagnostics()
    );
    let quiet = run("\\suppressoutererror=1 \\outer\\def\\F{hoge}\\message{\\F}");
    assert!(quiet.diagnostics().is_empty(), "{:?}", quiet.diagnostics());
    assert_eq!(quiet.transcript(), "hoge");
}

#[test]
fn suppressmathparerror_ignores_par_in_math_mode() {
    let loud = run("$x\\par y$");
    assert!(
        loud
            .diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::MissingMathShiftInserted),
        "{:?}",
        loud.diagnostics()
    );
    let quiet = run("\\suppressmathparerror=1 $x\\par y$ \\message{after}");
    assert!(
        !quiet
            .diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::MissingMathShiftInserted),
        "{:?}",
        quiet.diagnostics()
    );
    assert_eq!(quiet.transcript(), "after");
}

#[test]
fn suppressifcsnameerror_skips_to_endcsname_and_tests_false() {
    let loud = run("\\ifcsname a\\relax b\\endcsname x\\else y\\fi");
    assert!(
        loud
            .diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::MissingEndCsname),
        "{:?}",
        loud.diagnostics()
    );
    let quiet = run(
        "\\count0=0 \\suppressifcsnameerror=1 \
         \\ifcsname a\\relax b\\endcsname \\count0=1\\fi \\showthe\\count0",
    );
    assert!(quiet.diagnostics().is_empty(), "{:?}", quiet.diagnostics());
    assert_eq!(quiet.transcript(), "> 0.\n");
}

#[test]
fn suppressprimitiveerror_hides_a_missing_primitive_name() {
    let loud = run("\\primitive\\nosuchname \\message{after}");
    assert!(
        loud
            .diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::MissingPrimitiveName),
        "{:?}",
        loud.diagnostics()
    );
    let quiet = run("\\suppressprimitiveerror=1 \\primitive\\nosuchname \\message{after}");
    assert!(quiet.diagnostics().is_empty(), "{:?}", quiet.diagnostics());
    assert_eq!(quiet.transcript(), "after");
}

// ----------------------------------------------------------------
// \ifcondition
// ----------------------------------------------------------------

#[test]
fn ifcondition_is_a_noop_that_a_macro_can_follow_with_a_real_test() {
    let it = run(concat!(
        "\\def\\cond#1#2{\\edef\\ta{#1}\\edef\\tb{#2}\\ifx\\ta\\tb}",
        "\\ifcondition\\cond{a}{a}\\message{yes}\\else\\message{no}\\fi ",
        "\\ifcondition\\cond{a}{b}\\message{bad}\\else\\message{ok}\\fi"
    ));
    assert_eq!(it.transcript(), "yes ok");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn ifcondition_counts_as_a_conditional_when_skipping() {
    let it = run(concat!(
        "\\def\\cond#1#2{\\ifx#1#2}",
        "\\iffalse \\ifcondition\\cond{a}{b} skipped \\fi \\fi ",
        "\\message{after}"
    ));
    assert_eq!(it.transcript(), "after");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

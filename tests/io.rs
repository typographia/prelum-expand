//! `\write`, `\input` and `\end`: the commands that reach outside the
//! token stream.
//!
//! Test names follow the obligations in spec/io.allium.

use std::collections::HashMap;

use prelum_expand::{DiagnosticKind, FileSource, Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable};

/// A run with an empty file system.
fn run(src: &str) -> Interpreter {
    run_with(src, &[])
}

/// A run whose `\input` finds the given files.
fn run_with(src: &str, files: &[(&str, &str)]) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    let mut map = HashMap::new();
    for (name, text) in files {
        map.insert((*name).to_string(), text.as_bytes().to_vec());
    }
    it.set_file_source(Box::new(Files(map)));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

struct Files(HashMap<String, Vec<u8>>);

impl FileSource for Files {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).cloned()
    }
}

// ----------------------------------------------------------------
// rule-success.AWritePrintsALine
// ----------------------------------------------------------------

#[test]
fn rule_success_a_write_prints_a_line() {
    // The line stands alone, even after a message that did not end one.
    let it = run(r"\message{one}\immediate\write16{two}");
    assert_eq!(it.transcript(), "one\ntwo\n");
}

// ----------------------------------------------------------------
// rule-success.AWriteExpandsItsTokens
// ----------------------------------------------------------------

#[test]
fn rule_success_indent_in_an_hbox_adds_the_parindent_box() {
    let it = run(r"\parindent=10pt \setbox0=\hbox{\indent\global\setbox1=\lastbox}\showthe\wd1");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("> 10.0pt."), "{}", it.transcript());
}

#[test]
fn rule_success_scan_box_skips_relax() {
    let it = run(r"\setbox0=\relax\relax\hbox{}\showboxdepth=10 \showbox0");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("> \\box0="), "{}", it.transcript());
}

#[test]
fn rule_success_lastskip_is_a_complete_glue_specification() {
    let it = run(
        r"\setbox0=\vbox{\hbox{}\vskip 5pt plus 1fil}\setbox1=\vbox{\unvbox0 \showthe\gluestretchorder\lastskip \unskip}\showboxdepth=10 \showboxbreadth=10 \showbox1",
    );
    let text = it.transcript();
    assert!(text.contains("> 1."), "{text}");
    assert!(!text.contains("\\glue 5.0"), "{text}");
}

#[test]
fn rule_success_a_log_only_write_keeps_the_terminal_offset() {
    // A negative write stream is log-only: it ends the transcript line but
    // leaves the terminal mid-line, so the next \message separates itself.
    let it = run(r"\message{A}\immediate\write-1{W}\message{B}");
    assert_eq!(it.transcript(), "A\nW\n B");
}

#[test]
fn rule_success_a_write_expands_its_tokens() {
    let it = run(r"\def\x{world}\immediate\write16{hello \x}");
    assert_eq!(it.transcript(), "hello world\n");
}

// ----------------------------------------------------------------
// rule-success.AWriteWithoutImmediateIsDeferred
// ----------------------------------------------------------------

#[test]
fn rule_success_a_write_without_immediate_is_deferred() {
    // The tokens wait in a whatsit.  The listing shows it as \write*{...}
    // -- the * is stream 16, the log -- and nothing is written until the
    // box that holds it ships.
    let it = run(r"\showboxdepth=1 \setbox0=\hbox{\write16{late}}\showbox0\shipout\box0");
    let text = it.transcript();
    assert!(text.contains(r".\write*{late}"), "{text}");
    assert!(text.ends_with("late\n"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// ----------------------------------------------------------------
// rule-success.ADeferredWriteExpandsWhenThePageShips
// ----------------------------------------------------------------

#[test]
fn rule_success_a_deferred_write_expands_when_the_page_ships() {
    // The macro is redefined between the \write and the shipout, and the
    // shipout's meaning is the one that reaches the transcript: \write
    // stores its tokens unexpanded (tex.web:24708).
    let it = run(r"\def\x{old}\setbox0=\hbox{\write16{<\x>}}\def\x{new}\shipout\box0");
    assert!(it.transcript().ends_with("<new>\n"), "{}", it.transcript());

    // LaTeX's `\protected@write` depends on the same delay: it sets \protect
    // to \noexpand before shipping, and the protected macro keeps its name
    // instead of being expanded.
    let it = run(
        r"\def\cc{[x]}\let\protect\relax
          \setbox0=\hbox{\write16{<\protect\cc>}}\let\protect\noexpand\shipout\box0",
    );
    // The listing puts a space after a control word, as TeX's token_show
    // does, so `\cc` is followed by one before the `>`.
    assert!(it.transcript().ends_with("<\\cc >\n"), "{}", it.transcript());
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_a_deferred_write_expands_when_the_page_ships_1() {
    // An immediate write is not deferred: it expands where it stands, so the
    // later redefinition is too late for it.
    let it = run(r"\def\x{old}\setbox0=\hbox{\immediate\write16{<\x>}}\def\x{new}\shipout\box0");
    assert!(it.transcript().ends_with("<old>\n"), "{}", it.transcript());
}

// ----------------------------------------------------------------
// rule-success.InputRunsAFile
// ----------------------------------------------------------------

#[test]
fn rule_success_input_runs_a_file() {
    let it = run_with(r"\input a", &[("a", r"\message{in}")]);
    assert_eq!(it.transcript(), "(./a.tex in)");
    assert!(it.diagnostics().is_empty());
}

// ----------------------------------------------------------------
// rule-success.AFileIsTracedInTheTranscript
// ----------------------------------------------------------------

#[test]
fn rule_success_a_file_is_traced_in_the_transcript() {
    // start_input prints `(` and the name (tex.web:10392); a file still open
    // when the run ends is closed by final_cleanup with ` )`
    // (tex.web:24386).  A token list or \scantokens buffer is not a file and
    // is not traced, which is why every other test's transcript is unchanged.
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::file(
        "doc.tex",
        br"\message{hi}\end".to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "(doc.tex hi )");
}

// ----------------------------------------------------------------
// rule-success.InputReadsTheNameUpToASpace
// ----------------------------------------------------------------

#[test]
fn rule_success_input_reads_the_name_up_to_a_space() {
    // The space ends the name and is not part of it, so the rest of the line
    // runs after the file.
    let it = run_with(r"\input a \message{after}", &[("a", r"\message{in}")]);
    assert_eq!(it.transcript(), "(./a.tex in) after");
}

// ----------------------------------------------------------------
// rule-success.AMissingFileIsReported
// ----------------------------------------------------------------

#[test]
fn rule_success_a_missing_file_is_reported() {
    let it = run(r"\input nope");
    assert_eq!(it.diagnostics().len(), 1);
    assert_eq!(
        it.diagnostics()[0].kind,
        DiagnosticKind::FileNotFound {
            name: "nope".to_string()
        }
    );
}

// ----------------------------------------------------------------
// rule-success.AFileIsReadALineAtATime
// ----------------------------------------------------------------

#[test]
fn rule_success_a_file_is_read_a_line_at_a_time() {
    // \read stores the line unexpanded, one line per call, and \ifeof says
    // when there is nothing left.
    let it = run_with(
        r"\openin0=cfg \read0 to\line \message{[\line]}
          \read0 to\line \message{[\line]}
          \closein0 \ifeof0\message{eof}\else\message{more}\fi",
        &[("cfg", "first line\nsecond\n")],
    );
    // The endline character becomes a space token, as it does in a file:
    // TeX prints "[abc ]" for a line "abc".
    assert_eq!(it.transcript(), "[first line ] [second ] eof");
}

#[test]
fn rule_success_a_line_ends_at_a_carriage_return_too() {
    // The manual's EPS images use classic-Mac line ends (CR only).  A
    // `\read` that broke only at LF gave `graphics` one enormous line, so
    // the `%%BoundingBox:` it looks for at the start of a line was never
    // found and the image had no size.
    // `graphics` reads these files with every special character made
    // "other", so `%` is data there and not a comment; do the same here or
    // the line reads as empty for the wrong reason.
    let it = run_with(
        r"\catcode`\%=12 \openin0=eps \read0 to\line \message{[\line]}
          \read0 to\line \message{[\line]}",
        &[("eps", "%!PS-Adobe-3.0\r%%BoundingBox: 0 0 342 387\r%%EndComments\r")],
    );
    assert_eq!(it.transcript(), "[%!PS-Adobe-3.0 ] [%%BoundingBox: 0 0 342 387 ]");
}

#[test]
fn rule_success_the_line_is_trimmed_and_the_end_is_an_empty_line() {
    // `input_ln` drops trailing blanks (tex.web:965), CR/LF/CRLF all end a
    // line, and a read past the last line returns the empty line TeX appends
    // to a read file before `\ifeof` turns true (tex.web:9508, 9765).
    // The bytes and the expected lines are `pdftexdir/tests/fileread.tex`.
    let it = run_with(
        r"\def\readall{\ifeof0 \else \read0 to\x \message{[\x]}%
           \expandafter\readall\fi}
          \openin0=f \readall",
        &[(
            "f",
            "lf line\ncrlf line\r\ncr line\rtrailing spaces   \n\r\n\rno final newline",
        )],
    );
    // `\read` appends the endline character as a space token, so each
    // nonempty line prints with a trailing space; an empty line (including
    // the one at end of file) is therefore `\par`, just as in TeX.
    assert_eq!(
        it.transcript(),
        "[lf line ] [crlf line ] [cr line ] [trailing spaces ] [\\par ] [\\par ]\n[no final newline ] [\\par ]"
    );
}

#[test]
fn rule_success_a_blank_line_and_the_end_of_file_read_as_par() {
    // LaTeX tests `\ifx\unicodedataline\storedpar` with `\storedpar` equal to
    // `\par` to stop at the blank line the Unicode data file ends with.
    // Losing the endline of an empty line makes `\read` store an empty macro
    // instead, and the caller scans the rest of the file as a macro argument.
    let it = run_with(
        r"\def\storedpar{\par}
          \openin0=one
          \read0 to\line
          \ifx\line\storedpar\message{par}\else\message{other}\fi
          \read0 to\line
          \ifx\line\storedpar\message{par}\else\message{other}\fi",
        &[("one", "\na\n")],
    );
    assert_eq!(it.transcript(), "par other");
}

#[test]
fn rule_success_ifeof_turns_true_only_after_the_empty_end_line() {
    let it = run_with(
        r"\openin0=one \read0 to\line \message{[\line]}
          \ifeof0\message{eof}\else\message{more}\fi
          \read0 to\line \message{[\line]}
          \ifeof0\message{eof}\else\message{more}\fi",
        &[("one", "a\n")],
    );
    assert_eq!(it.transcript(), "[a ] more [\\par ] eof");
}

#[test]
fn rule_failure_a_line_ends_at_a_carriage_return_too_1() {
    // A file whose lines end at LF does not need the rule at all: the split
    // is the same either way, and this says so rather than leaving the
    // other branch of the rule untested.
    let it = run_with(
        r"\openin0=cfg \read0 to\line \message{[\line]}
          \read0 to\line \message{[\line]}",
        &[("cfg", "one\ntwo\n")],
    );
    assert_eq!(it.transcript(), "[one ] [two ]");
}

// ----------------------------------------------------------------
// rule-failure.AFileIsReadALineAtATime.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_file_is_read_a_line_at_a_time_1() {
    // A file that is not there leaves the stream closed, so \ifeof is true
    // at once and \read has nothing to give.
    let it = run_with(
        r"\openin0=missing \ifeof0\message{eof}\else\message{more}\fi
          \read0 to\line \message{[\line]}",
        &[],
    );
    assert_eq!(it.transcript(), "eof []");
}

// ----------------------------------------------------------------
// rule-success.EndinputEndsTheFile
// ----------------------------------------------------------------

#[test]
fn rule_success_endinput_ends_the_file() {
    // The rest of the line runs, the next line does not, and the caller of
    // \input carries on.
    let it = run_with(
        r"\input a \message{outer}",
        &[(
            "a",
            "\\message{in}\\endinput\\message{line}\n\\message{next}",
        )],
    );
    assert_eq!(it.transcript(), "(./a.tex in line) outer");
}

// ----------------------------------------------------------------
// rule-success.AnErrorMessageIsPrinted
// ----------------------------------------------------------------

#[test]
fn rule_success_an_error_message_is_printed() {
    // The text is expanded as it is printed, the line starts with `!`, and
    // the help in \errhelp follows it (tex.web:1315).
    let it = run(r"\errhelp{Use the other one.}\errmessage{Bad value \the\count0}");
    // `\count0` is plain's `\pageno`, and the first page is number 1.
    assert_eq!(it.transcript(), "! Bad value 1.\nUse the other one.\n");
    // The document's message is an error: the driver sees it, and the run
    // goes on, which is what \nonstopmode does.
    assert_eq!(
        it.diagnostics()
            .iter()
            .map(|d| d.kind.clone())
            .collect::<Vec<_>>(),
        [DiagnosticKind::ErrorMessage("Bad value 1".to_string())]
    );
    assert_eq!(it.transcript().matches('!').count(), 1);
}

// ----------------------------------------------------------------
// rule-failure.EndinputEndsTheFile.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_endinput_ends_the_file_1() {
    // Without it the next line is read like any other.
    let it = run_with(
        r"\input a ",
        &[("a", "\\message{in}\\message{line}\n\\message{next}")],
    );
    assert_eq!(it.transcript(), "(./a.tex in line next)");
}

// ----------------------------------------------------------------
// rule-failure.AnErrorMessageIsPrinted.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_an_error_message_is_printed_1() {
    // A message with no braces is empty, and the missing brace is reported
    // like any other: the line is still printed, so the log has the marker.
    let it = run(r"\errmessage");
    assert_eq!(
        it.transcript(),
        "! .\n\
This error message was generated by an \\errmessage\n\
command, so I can't give any explicit help.\n\
Pretend that you're Hercule Poirot: Examine all clues,\n\
and deduce the truth by order and method.\n"
    );
    // The text is scanned before the message is printed, so the brace the scan
    // had to insert is complained about first (tex.web:12576, 11088).
    let kinds: Vec<_> = it.diagnostics().iter().map(|d| d.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            DiagnosticKind::MissingBrace,
            DiagnosticKind::ErrorMessage(String::new())
        ]
    );
}

// ----------------------------------------------------------------
// rule-success.EndStopsTheRun
// ----------------------------------------------------------------

#[test]
fn rule_success_end_stops_the_run() {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new(
        "test",
        br"\message{one}\end\message{two}".to_vec(),
    )));
    assert_eq!(it.run(), Stop::EndOfInput);
    assert_eq!(it.transcript(), "one");
}

// ----------------------------------------------------------------
// rule-failure.AWritePrintsALine.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_write_prints_a_line_1() {
    // Only \write ends the line: two messages stay on one line, separated by
    // the space print_char puts before a message that does not start one.
    let it = run(r"\message{one}\message{two}");
    assert_eq!(it.transcript(), "one two");
}

// ----------------------------------------------------------------
// rule-failure.AWriteExpandsItsTokens.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_write_expands_its_tokens_1() {
    // A list with no macro in it is written as it stands: characters are not
    // expanded, and a backslash stays a backslash.
    let it = run(r"\immediate\write16{1+1}");
    assert_eq!(it.transcript(), "1+1\n");
}

// ----------------------------------------------------------------
// rule-failure.AWriteWithoutImmediateIsDeferred.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_write_without_immediate_is_deferred_1() {
    // \immediate writes at once: by the time the next command runs the text
    // is already on the transcript and no whatsit joined the list.
    let it = run(r"\immediate\write16{a}\setbox0=\hbox{b}\showbox0");
    let text = it.transcript();
    assert!(text.starts_with("a\n"), "{text}");
    assert!(!text.contains("write"), "{text}");
}

// ----------------------------------------------------------------
// rule-failure.InputRunsAFile.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_input_runs_a_file_1() {
    // An empty file is still a file: it runs, contributes nothing, and the
    // rest of the source follows.
    let it = run_with(r"\input a \message{after}", &[("a", "")]);
    assert_eq!(it.transcript(), "(./a.tex) after");
    assert!(it.diagnostics().is_empty());
}

// ----------------------------------------------------------------
// rule-failure.InputReadsTheNameUpToASpace.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_input_reads_the_name_up_to_a_space_1() {
    // Everything before the space is one name, so ab is not a followed by b.
    let it = run_with(r"\input ab \message{after}", &[("ab", r"\message{in}")]);
    assert_eq!(it.transcript(), "(./ab.tex in) after");
    assert!(it.diagnostics().is_empty());
}

// ----------------------------------------------------------------
// rule-failure.AMissingFileIsReported.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_missing_file_is_reported_1() {
    // A file that is found is not reported, and neither is a run with no
    // \input at all.
    let it = run_with(r"\input a", &[("a", "")]);
    assert!(it.diagnostics().is_empty());
    assert!(run(r"\message{x}").diagnostics().is_empty());
}

// ----------------------------------------------------------------
// rule-failure.EndStopsTheRun.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_end_stops_the_run_1() {
    // Without \end the run reads to the end of the source.
    let it = run(r"\message{one}\message{two}");
    assert_eq!(it.transcript(), "one two");
}

// ----------------------------------------------------------------
// Write streams: \openout, \closeout, and where a \write goes
// ----------------------------------------------------------------

/// A sink that keeps every file in memory, so a test can read it back.
#[derive(Clone, Default)]
struct Sink(std::rc::Rc<std::cell::RefCell<HashMap<String, String>>>);

impl prelum_expand::FileSink for Sink {
    fn write(&mut self, name: &str, text: &str) -> bool {
        self.0
            .borrow_mut()
            .insert(name.to_string(), text.to_string());
        true
    }
}

/// A run with a sink, and the files it wrote.
fn run_to_files(src: &str) -> (Interpreter, HashMap<String, String>) {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    let sink = Sink::default();
    it.set_file_sink(Box::new(sink.clone()));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    let files = sink.0.borrow().clone();
    (it, files)
}

#[test]
fn rule_success_an_open_stream_is_a_file() {
    let (it, files) =
        run_to_files(r"\immediate\openout0=toc \immediate\write0{chapter one}\closeout0");
    assert_eq!(files["toc.tex"], "chapter one\n");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_success_a_write_goes_to_its_stream() {
    let (it, files) = run_to_files(
        r"\immediate\openout0=aux \immediate\write0{to the file}\immediate\write16{to the log}\immediate\closeout0",
    );
    assert_eq!(files["aux.tex"], "to the file\n");
    assert_eq!(
        it.transcript(),
        "\\openout0 = `aux.tex'.\n\nto the log\n"
    );
}

#[test]
fn rule_success_a_closed_stream_is_a_file_no_more() {
    let (it, files) =
        run_to_files(r"\immediate\openout0=aux \immediate\write0{one}\immediate\closeout0 \immediate\write0{two}");
    assert_eq!(files["aux.tex"], "one\n");
    assert_eq!(
        it.transcript(),
        "\\openout0 = `aux.tex'.\n\ntwo\n",
        "a closed stream is the terminal"
    );
    // TeX does not report it: write_out only checks write_open and prints on
    // the terminal when it is false (tex.web:24852).
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    // Closing it again is not an error: TeX closes only a stream that is open
    // and says nothing otherwise (tex.web:24923).  latex.ltx closes stream 15
    // twice for that reason.
    let (it, _) = run_to_files(r"\immediate\openout0=aux \immediate\closeout0 \immediate\closeout0");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_success_a_stream_number_must_be_a_stream() {
    // A number that is not 0 to 15 is reported and becomes zero, so the bad
    // number names stream 0 and the write that follows reaches its file.
    let (it, files) = run_to_files(r"\immediate\openout16=log \immediate\write0{one}\immediate\closeout0");
    assert_eq!(files["log.tex"], "one\n");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::BadNumber(16)),
        "{:?}",
        it.diagnostics()
    );

    // The name after the bad number is still read.  \openout-'78terminal
    // stops at the 8, which is not an octal digit, so the name is "8terminal"
    // and the word is not left behind to be typeset.
    let (it, files) = run_to_files(r"\immediate\openout-'78terminal \immediate\closeout0");
    assert_eq!(files.len(), 1, "{:?}", files.keys().collect::<Vec<_>>());
    assert!(
        files.contains_key("8terminal.tex"),
        "{:?}",
        files.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        it.transcript(),
        "\\openout0 = `8terminal.tex'.\n\n",
        "the rest of the name is not typeset"
    );
}

// ----------------------------------------------------------------
// rule-success.AWriteStreamNumberIsNeverWrong
// ----------------------------------------------------------------

#[test]
fn rule_success_a_write_stream_number_is_never_wrong() {
    // \write has no bad number: below zero is 17 and above 15 is 16, and
    // both are the transcript, without a word of complaint.
    let (it, files) = run_to_files(r"\immediate\write-1{low}\immediate\write99{high}");
    assert!(files.is_empty());
    assert_eq!(it.transcript(), "low\nhigh\n");
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::BadNumber(_))),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn an_open_stream_is_closed_at_the_end() {
    let (_, files) = run_to_files(r"\immediate\openout0=aux \immediate\write0{one}\end");
    assert_eq!(files["aux.tex"], "one\n", "\\end closes the streams");
}

#[test]
fn a_stream_cannot_be_opened_twice() {
    let (it, files) =
        run_to_files(r"\immediate\openout0=aux \immediate\openout0=other \immediate\write0{one}\immediate\closeout0");
    assert_eq!(files["aux.tex"], "one\n", "the first name wins");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::StreamAlreadyOpen { number: 0 }),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn a_deferred_openout_and_closeout_run_when_the_page_ships() {
    // `\openout`, `\write` and `\closeout` without `\immediate` are
    // whatsits: the page is shipped, then the file is opened, written and
    // closed in the order the nodes sit in the box (tex.web:24847).
    let (it, files) = run_to_files(
        r"\shipout\vbox{\openout0=aux \write0{deferred}\closeout0}",
    );
    assert_eq!(files["aux.tex"], "deferred\n");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// ----------------------------------------------------------------
// rule-failure.AWriteGoesToItsStream.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_write_goes_to_its_stream_1() {
    // A stream that was never opened is not a file: its text is the
    // terminal's, and nothing is reported -- write_out falls through to the
    // terminal when write_open is false (tex.web:24852).
    let (it, files) = run_to_files(r"\immediate\write0{nowhere}");
    assert!(files.is_empty());
    assert_eq!(it.transcript(), "nowhere\n");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// ----------------------------------------------------------------
// rule-failure.AStreamNumberMustBeAStream.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_stream_number_must_be_a_stream_1() {
    // A number that is a stream is not reported.
    let (it, _) = run_to_files(r"\immediate\openout15=x \immediate\closeout15");
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::BadNumber(_))),
        "{:?}",
        it.diagnostics()
    );
}

// ----------------------------------------------------------------
// rule-failure.AWriteStreamNumberIsNeverWrong.1
// ----------------------------------------------------------------

#[test]
fn rule_failure_a_write_stream_number_is_never_wrong_1() {
    // A number that is a stream is a file, not a pseudo-stream: the text
    // reaches the file and the transcript stays empty.
    let (it, files) = run_to_files(r"\immediate\openout3=aux \immediate\write3{one}\immediate\closeout3");
    assert_eq!(files["aux.tex"], "one\n");
    assert_eq!(it.transcript(), "\\openout3 = `aux.tex'.\n\n");
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::BadNumber(_))),
        "{:?}",
        it.diagnostics()
    );
}

// ----------------------------------------------------------------
// rule-success.AnErrorNamesTheContext
// ----------------------------------------------------------------

#[test]
fn rule_success_an_error_names_the_context() {
    // `error` prints a period and then show_context (tex.web:1884); a
    // file-backed run therefore names the line the scanner is on.  An
    // in-memory source has no file context and reports through
    // `diagnostics()` instead, which is why the other error tests keep
    // their old transcripts.
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::file(
        "ctx.tex",
        br"\undefined".to_vec(),
    )));
    it.run();
    let text = it.transcript();
    assert!(text.contains("! Undefined control sequence."), "{text}");
    assert!(text.contains("l.1 \\undefined"), "{text}");
}

/// A \read of a number that is not a stream reads the terminal, and TeX
/// makes that fatal in the nonstop modes (tex.web:9520).  latex.ltx relies on
/// it: the \read -1 in its "LaTeX requires expl3" branch is there to stop.
#[test]
fn a_read_from_the_terminal_is_fatal() {
    let it = run(r"\read -1 to \x \message{after}");
    assert_eq!(it.stop(), Some(Stop::Fatal));
    let text = it.transcript();
    assert!(
        !text.lines().any(|line| line.trim() == "after"),
        "nothing after it runs: {text:?}"
    );
    assert!(text.contains("! Emergency stop."), "{text}");
    assert!(
        text.ends_with("*** (cannot \\read from terminal in nonstop modes)\n"),
        "{text}"
    );
}

// ----------------------------------------------------------------
// rule-success.AReadLineTakesTheLineLiterally
// ----------------------------------------------------------------

#[test]
fn rule_success_a_read_line_takes_the_line_literally() {
    // \readline is \read with chr_code=1 (pdftex.web:31850): the line is not
    // tokenized, so a comment is text and a brace is a character, and the
    // endline character is part of the result (pdftex.web:38609).
    let it = run_with(
        r"\openin0=cfg \readline0 to\line \message{[\meaning\line]}
          \readline0 to\line \message{[\meaning\line]}",
        &[("cfg", "a% b {c}\nnext\n")],
    );
    assert_eq!(it.transcript(), "[macro:->a% b {c}^^M] [macro:->next^^M]");
}

#[test]
fn rule_failure_a_read_line_takes_the_line_literally_1() {
    // A plain \read does tokenize.  The comment swallows the rest of the
    // line, and the endline character becomes the space token that ends the
    // read (`read_toks`, tex.web:31850): the space is the terminator and is
    // not stored, so the body is just `a`.  Checked against pdfTeX.
    let it = run_with(
        r"\openin0=cfg \read0 to\line \message{[\meaning\line]}",
        &[("cfg", "a% b {c}\n")],
    );
    assert_eq!(it.transcript(), "[macro:->a]");
}

#[test]
fn rule_success_the_synthetic_eof_marker_is_hidden_after_sanitizing() {
    // SHOWFILE sets everyeof to \noexpand and makes backslash catcode 12
    // before expanding \message{\@@input file}.  The marker must still be
    // the internal control sequence, never text that the message prints.
    let it = run_with(
        r"\def\run{\catcode`\\=12 \show}
          \def\show{\message{\input data }}
          \everyeof{\noexpand}
          \run",
        &[("data", "hello\n")],
    );
    assert_eq!(it.transcript(), "(./data.tex) hello ");
}

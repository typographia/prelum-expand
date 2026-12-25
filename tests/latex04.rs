//! P0 LATEX-04: hook/ltcmd/lttemplates diagnostics, error context, expandable
//! `\input`, and the transcript details the validation suite depends on.

use std::collections::HashMap;

use prelum_expand::{DiagnosticKind, FileSource, Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable};

struct Files(HashMap<String, Vec<u8>>);

impl FileSource for Files {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).cloned()
    }
}

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn run_file(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::file(
        "test.lvt",
        src.as_bytes().to_vec(),
    )));
    it.run();
    it
}

fn run_with_files(src: &str, files: &[(&str, &str)]) -> Interpreter {
    let mut map = HashMap::new();
    for (name, text) in files {
        map.insert((*name).to_string(), text.as_bytes().to_vec());
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_file_source(Box::new(Files(map)));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn paragraph_ended_carries_the_runaway_text_and_backs_the_par_up() {
    let it = run_file(r"\def\a#1{}\a{xy\par}");
    let Some(diag) = it
        .diagnostics()
        .iter()
        .find(|d| matches!(d.kind, DiagnosticKind::ParagraphEnded { .. }))
    else {
        panic!("no ParagraphEnded: {:?}", it.diagnostics());
    };
    let DiagnosticKind::ParagraphEnded { name, runaway } = &diag.kind else {
        unreachable!()
    };
    assert_eq!(name.trim(), r"\a");
    assert_eq!(runaway, "{xy");
    // The `\par` is put back before the snapshot: it is the token to be read
    // again in the context TeX prints.
    let context = diag
        .context
        .as_ref()
        .unwrap_or_else(|| panic!("no context in {diag:?}; transcript={:?}", it.transcript()));
    let top = &context[0];
    assert!(top.top);
    assert_eq!(top.description, "<to be read again> ");
    assert_eq!(format!("{}{}", top.before, top.after), r"\par ");
    assert!(context.last().is_some_and(|entry| entry.bottom));
}

#[test]
fn delimiter_not_found_names_the_macro_and_snapshots_context() {
    let it = run_file(r"\def\a z#1{}\a y");
    let diag = it
        .diagnostics()
        .iter()
        .find(|d| matches!(d.kind, DiagnosticKind::DelimiterNotFound { .. }))
        .expect("DelimiterNotFound");
    let DiagnosticKind::DelimiterNotFound { name } = &diag.kind else {
        unreachable!()
    };
    assert!(name.contains(r"\a"), "{name:?}");
    assert!(diag.context.is_some());
    assert!(
        it.transcript()
            .contains("! Use of \\a doesn't match its definition."),
        "{}",
        it.transcript()
    );
}

#[test]
fn showing_a_macro_writes_ok_and_the_file_context_only() {
    let it = run_file(r"\setbox0=\hbox{A}\showbox0");
    let text = it.transcript();
    assert!(text.contains("! OK."), "{text}");
    assert!(text.contains("l.1 "), "{text}");
    assert!(!text.contains("..."), "{text}");
}

#[test]
fn a_parameter_token_in_horizontal_mode_reports_its_mode_and_help() {
    let it = run_file("abc#");
    let text = it.transcript();
    assert!(
        text.contains("! You can't use `macro parameter character #' in horizontal mode."),
        "{text}"
    );
    assert!(
        text.contains("If you're in the wrong mode, you might be able to"),
        "{text}"
    );
}

#[test]
fn active_character_meaning_is_its_macro_definition() {
    let it = run(r"\def~{x}\message{[\meaning~]}");
    assert_eq!(it.transcript(), "[macro:->x]");
}

#[test]
fn expandable_input_interpolates_into_a_message_and_trims_line_ends() {
    let it = run_with_files(r"\message{[\input f ]}", &[("f", "A  \nB\t \n")]);
    assert_eq!(it.transcript(), "(./f.tex) [A B ]");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn endinput_stops_reading_the_file_but_not_the_caller() {
    let it = run_with_files(
        r"\message{[\input f ]after}",
        &[("f", "A\\endinput\nB")],
    );
    assert_eq!(it.transcript(), "(./f.tex) [A]after");
}

#[test]
fn halign_in_horizontal_mode_ends_the_paragraph_before_aligning() {
    let it = run_file(r"abc\halign{#\cr x\cr}");
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::CantUseTokenInMode { .. })),
        "{:?}",
        it.diagnostics()
    );
    assert!(
        !it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::MisplacedAlignCommand { .. })),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn shipout_records_the_page_bracket_when_file_backed() {
    let it = run_file(r"\setbox0=\hbox{A}\shipout\box0");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    let text = it.transcript();
    assert!(text.contains("[1]"), "{text}");
    assert!(text.contains("(test.lvt"), "{text}");
    assert!(text.ends_with(')'), "{text:?}");
}

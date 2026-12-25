//! The engine's identity: \pdftexversion, \pdftexrevision, \pdfstrcmp and
//! \pdffilesize.
//!
//! Test names follow the obligations in spec/engine.allium.  Every value here
//! was read from the oracle, pdfTeX 1.40.28 (TeX Live 2025).

use std::collections::HashMap;

use prelum_expand::{FileSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

/// A run with an empty file system.
fn run(src: &str) -> Interpreter {
    run_with(src, &[])
}

/// A run whose files have the given contents.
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
// rule-success.TheEngineIsPdftex
// ----------------------------------------------------------------

#[test]
fn rule_success_the_engine_is_pdftex() {
    // 140 is pdfTeX 1.40 and 28 is the revision the oracle prints.  The
    // \ifdefined test is the one LaTeX makes (latex.ltx:1117).
    let it = run(concat!(
        r"\message{[\the\pdftexversion][\pdftexrevision]}",
        r"\ifdefined\pdffilesize\message{[defined]}\fi",
    ));
    // \message prints a space first when the line is not empty
    // (tex.web:23556), which is why the second one starts with a space.
    assert_eq!(it.transcript(), "[140][28] [defined]");
}

#[test]
fn rule_failure_the_engine_is_pdftex_1() {
    // The version is a last_item, not a convert: \the reads it and \message
    // does not expand it, which is why the claim is about \the.
    let it = run(r"\message{[\pdftexversion]}");
    assert_eq!(it.transcript(), "[\\pdftexversion ]");
}

#[test]
fn pdfoutput_says_dvi_output() {
    // `pdflatex -output-format=dvi`, the acceptance oracle, prints 0: the
    // claim about the version is about behaviour, and so is this one
    // (docs/08-open-decisions.md, B2).  It is an integer parameter, so a
    // group restores it and a format may set it.
    let it = run(concat!(
        r"\message{[\the\pdfoutput]}",
        r"\begingroup\pdfoutput=1 \message{[\the\pdfoutput]}\endgroup",
        r"\message{[\the\pdfoutput]}",
    ));
    assert_eq!(it.transcript(), "[0] [1] [0]");
}

// ----------------------------------------------------------------
// rule-success.AStringComparisonComparesBytes
// ----------------------------------------------------------------

#[test]
fn rule_success_a_string_comparison_compares_bytes() {
    // -1 when the first text is smaller, 1 when it is greater, and an upper
    // case letter is smaller than its lower case one.
    let it = run(concat!(
        r"\message{[\pdfstrcmp{a}{b}][\pdfstrcmp{b}{a}][\pdfstrcmp{A}{a}]}",
        r"\edef\x{\pdfstrcmp{a}{b}}\message{[\x]}",
    ));
    assert_eq!(it.transcript(), "[-1][1][-1] [-1]");
}

#[test]
fn rule_failure_a_string_comparison_compares_bytes_1() {
    // Equal texts are not a difference: the answer is 0, and so is the
    // answer for two empty ones.
    let it = run(r"\message{[\pdfstrcmp{a}{a}][\pdfstrcmp{}{}]}");
    assert_eq!(it.transcript(), "[0][0]");
}

// ----------------------------------------------------------------
// rule-success.APrefixComesFirst
// ----------------------------------------------------------------

#[test]
fn rule_success_a_prefix_comes_first() {
    // When one text is a prefix of the other the shorter one is smaller.
    let it = run(r"\message{[\pdfstrcmp{ab}{a}][\pdfstrcmp{a}{ab}]}");
    assert_eq!(it.transcript(), "[1][-1]");
}

#[test]
fn rule_failure_a_prefix_comes_first_1() {
    // The length does not decide when the bytes differ first: "b" is greater
    // than "aa" although it is shorter.
    let it = run(r"\message{[\pdfstrcmp{b}{aa}]}");
    assert_eq!(it.transcript(), "[1]");
}

// ----------------------------------------------------------------
// rule-success.TheSizeOfAFileIsItsLength
// ----------------------------------------------------------------

#[test]
fn rule_success_the_size_of_a_file_is_its_length() {
    // The size is the byte count, and an empty file is zero.
    let it = run_with(
        r"\message{[\pdffilesize{hostname}][\pdffilesize{empty}]}",
        &[("hostname", "12345678901"), ("empty", "")],
    );
    assert_eq!(it.transcript(), "[11][0]");
}

#[test]
fn rule_failure_the_size_of_a_file_is_its_length_1() {
    // A file that does not exist has no size: nothing is inserted, which is
    // what the oracle leaves behind.
    let it = run(r"\message{[\pdffilesize{nope}]}");
    assert_eq!(it.transcript(), "[]");
}

#[test]
fn rule_success_the_engine_reports_restricted_shell_escape() {
    // TeX Live's reference default is restricted shell escape: 2
    // (pdftex.web:9889).  The engine never runs a shell itself; pipe input
    // is a declared host input source and \write18 stays disabled.
    let it = run(r"\showthe\pdfshellescape");
    assert_eq!(it.transcript(), "> 2.\n");
}

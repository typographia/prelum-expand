//! The file readers: `\pdffiledump`/`\filedump` and `\pdfmdfivesum`/`\mdfivesum`.
//!
//! The expected strings are pdftex's and xetex's own output for the same
//! documents (`md5sum` agrees with them).

use prelum_expand::{FileSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality};

struct Files;

impl FileSource for Files {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        match name {
            "f.bin" => Some(b"abc".to_vec()),
            "g.bin" => Some(b"abcdef".to_vec()),
            "h.bin" => Some(vec![0x00, 0x9f, 0xab]),
            _ => None,
        }
    }

    fn modified(&mut self, name: &str) -> Option<std::time::SystemTime> {
        match name {
            "f.bin" => Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)),
            _ => None,
        }
    }
}

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.set_file_source(Box::new(Files));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn run(src: &str) -> Interpreter {
    run_for(Personality::PdfTeX, src)
}

#[test]
fn filedump_reads_before_and_after_the_offset() {
    let it = run("\\message{[\\pdffiledump length 3 {f.bin}]}");
    assert_eq!(it.transcript(), "[616263]");
    let it = run("\\message{[\\pdffiledump offset 1 length 2 {g.bin}]}");
    assert_eq!(it.transcript(), "[6263]");
    let it = run("\\message{[\\pdffiledump offset 1 length 99 {g.bin}]}");
    assert_eq!(it.transcript(), "[6263646566]");
    let it = run("\\message{[\\pdffiledump {g.bin}]}");
    assert_eq!(it.transcript(), "[]");
    // `getfiledump` prints `%.2X` (texk/web2c/lib/texmfmp.c:3736).
    let it = run("\\message{[\\pdffiledump length 3 {h.bin}]}");
    assert_eq!(it.transcript(), "[009FAB]");
}

#[test]
fn mdfivesum_hashes_the_file_or_the_text() {
    let it = run("\\message{\\pdfmdfivesum file {f.bin}}");
    assert_eq!(it.transcript(), "900150983CD24FB0D6963F7D28E17F72");
    let it = run("\\message{\\pdfmdfivesum {abc}}");
    assert_eq!(it.transcript(), "900150983CD24FB0D6963F7D28E17F72");
    let it = run("\\message{\\pdfmdfivesum {x}}");
    assert_eq!(it.transcript(), "9DD4E461268C8034F5C8564E155C67A6");
}

#[test]
fn xetex_has_the_same_readers() {
    let it = run_for(
        Personality::XeTeX,
        "\\message{[\\filedump offset 1 length 2 {g.bin}]}",
    );
    assert_eq!(it.transcript(), "[6263]");
    // XeTeX takes the same `%.2X` branch (texmfmp.c:3718).
    let it = run_for(
        Personality::XeTeX,
        "\\message{[\\filedump length 3 {h.bin}]}",
    );
    assert_eq!(it.transcript(), "[009FAB]");
    let it = run_for(
        Personality::XeTeX,
        "\\message{\\mdfivesum file {f.bin}}",
    );
    assert_eq!(it.transcript(), "900150983CD24FB0D6963F7D28E17F72");
}

#[test]
fn filemoddate_is_a_pdf_date_string() {
    let it = run("\\message{\\pdffilemoddate{f.bin}}");
    let text = it.transcript();
    assert!(text.starts_with("D:"), "{text}");
    assert!(text.ends_with('\''), "{text}");
    assert_eq!(text.len(), 23, "{text}");
    assert!(text[2..16].chars().all(|c| c.is_ascii_digit()), "{text}");
    assert!(text.as_bytes()[16] == b'+' || text.as_bytes()[16] == b'-', "{text}");
    assert!(text[17..19].chars().all(|c| c.is_ascii_digit()), "{text}");
    assert!(text[20..22].chars().all(|c| c.is_ascii_digit()), "{text}");
    let missing = run("\\message{[\\pdffilemoddate{nosuch}]}");
    assert_eq!(missing.transcript(), "[]");
    let xe = run_for(Personality::XeTeX, "\\message{\\filemoddate{f.bin}}");
    assert!(xe.transcript().starts_with("D:"));
}

#[test]
fn the_timer_reports_scaled_seconds_after_a_reset() {
    let it = run("\\pdfresettimer \\showthe\\pdfelapsedtime");
    let text = it.transcript();
    let value: i64 = text
        .trim()
        .trim_start_matches("> ")
        .trim_end_matches('.')
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("not a number: {text:?}"));
    assert!((0..65_536).contains(&value), "{value}");
    let it = run_for(Personality::XeTeX, "\\resettimer \\showthe\\elapsedtime");
    let text = it.transcript();
    let value: i64 = text
        .trim()
        .trim_start_matches("> ")
        .trim_end_matches('.')
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("not a number: {text:?}"));
    assert!((0..65_536).contains(&value), "{value}");
}

#[test]
fn unseeded_random_state_is_deterministic() {
    let src = "\\message{\\the\\pdfrandomseed,\\pdfuniformdeviate 100,\\pdfuniformdeviate 100}";
    let first = run(src);
    let second = run(src);
    assert_eq!(first.transcript(), second.transcript());
    assert!(first.transcript().starts_with("0,"), "{}", first.transcript());
}

#[test]
fn uniform_deviates_match_pdftex_for_a_seed() {
    let it = run(concat!(
        "\\pdfsetrandomseed 42 ",
        "\\message{\\the\\pdfrandomseed,\\pdfuniformdeviate 100,",
        "\\pdfuniformdeviate 100,\\pdfuniformdeviate 100,",
        "\\pdfuniformdeviate 100,\\pdfuniformdeviate 100}",
    ));
    assert_eq!(it.transcript(), "42,79,36,36,5,15");
}

#[test]
fn a_negative_range_keeps_the_sign() {
    let it = run(concat!(
        "\\pdfsetrandomseed 7 ",
        "\\message{\\pdfuniformdeviate -100,\\pdfuniformdeviate -100,",
        "\\pdfuniformdeviate 7}",
    ));
    assert_eq!(it.transcript(), "-50,-33,5");
}

#[test]
fn xetex_has_the_same_generator() {
    let it = run_for(
        Personality::XeTeX,
        concat!(
            "\\setrandomseed 42 ",
            "\\message{\\the\\randomseed,\\uniformdeviate 100,",
            "\\uniformdeviate 100,\\uniformdeviate 100,",
            "\\uniformdeviate 100,\\uniformdeviate 100}",
        ),
    );
    assert_eq!(it.transcript(), "42,79,36,36,5,15");
}

#[test]
fn normal_deviates_match_pdftex_for_a_seed() {
    let it = run(concat!(
        "\\pdfsetrandomseed 42 ",
        "\\message{\\pdfnormaldeviate,\\pdfnormaldeviate,\\pdfnormaldeviate,",
        "\\pdfnormaldeviate,\\pdfnormaldeviate}",
        "\\pdfsetrandomseed 7 ",
        "\\message{\\pdfnormaldeviate,\\pdfnormaldeviate,\\pdfnormaldeviate}",
    ));
    assert_eq!(
        it.transcript(),
        "90948,-63802,31008,44963,-31499 -477,26353,-2376"
    );
}

#[test]
fn xetex_normal_deviates_match_too() {
    let it = run_for(
        Personality::XeTeX,
        concat!(
            "\\setrandomseed 42 ",
            "\\message{\\normaldeviate,\\normaldeviate,\\normaldeviate,",
            "\\normaldeviate,\\normaldeviate}",
        ),
    );
    assert_eq!(it.transcript(), "90948,-63802,31008,44963,-31499");
}

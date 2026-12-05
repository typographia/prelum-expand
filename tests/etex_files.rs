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
    let it = run_for(
        Personality::XeTeX,
        "\\message{\\mdfivesum file {f.bin}}",
    );
    assert_eq!(it.transcript(), "900150983CD24FB0D6963F7D28E17F72");
}

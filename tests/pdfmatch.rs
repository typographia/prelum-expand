//! `\pdfmatch` and `\pdflastmatch`.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::PdfTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn match_answers_one_zero_and_minus_one() {
    let it = run("\\message{[\\pdfmatch{^abc}{abc}][\\pdfmatch{^abc}{xbc}][\\pdfmatch{[}{x}]}");
    assert!(it.transcript().contains("[1][0][-1]"), "{}", it.transcript());
}

#[test]
fn icase_and_subcount_captures_are_stored() {
    let it = run("\\message{[\\pdfmatch icase {ABC}{abc}]}\\pdfmatch subcount 2 {(a)(b)} {ab}\\message{[\\pdflastmatch0][\\pdflastmatch1][\\pdflastmatch2][\\pdflastmatch9]}");
    assert!(it.transcript().contains("[1] [0->ab][0->a][-1->][-1->]"), "{}", it.transcript());
}

#[test]
fn microtype_patterns_match_dimensions_and_integers() {
    let it = run("\\message{[\\pdfmatch{^-*[0-9]+ *$}{---42  }][\\pdfmatch{^-*[0-9]+ *$}{4x}][\\pdfmatch{^([0-9]+([.,][0-9]+)?|[.,][0-9]+)(em|ex|cm|mm|in|pc|pt|dd|cc|bp|sp|nd|nc|px)? *$}{12.5pt}][\\pdfmatch{^([0-9]+([.,][0-9]+)?|[.,][0-9]+)(em|ex|cm|mm|in|pc|pt|dd|cc|bp|sp|nd|nc|px)? *$}{12.5zz}]}");
    assert!(it.transcript().contains("[1][0][1][0]"), "{}", it.transcript());
}

#[test]
fn no_match_clears_previous_captures() {
    let it = run("\\pdfmatch{^(a)}{a}\\message{[\\pdflastmatch0]}\\pdfmatch{^(b)}{a}\\message{[\\pdflastmatch0]}");
    assert!(it.transcript().contains("[0->a] [-1->]"), "{}", it.transcript());
}

//! `\tracingmacros` (tex.web:7970): what a macro call looks like in the
//! transcript.
//!
//! The format is TeX's, and it is what makes a trace comparable with the
//! log `pdflatex` writes for the same document -- the instrument for
//! finding where two engines' expansion differs.

use prelum_expand::{Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable};

fn run(source: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", source.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn rule_success_tracingmacros_names_the_macro_its_parameters_and_its_arguments() {
    let it = run("\\def\\a#1#2{[#2/#1]}\\tracingmacros=1 \\a xy z");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(
        it.transcript(),
        "\\a #1#2->[#2/#1]\n#1<-x\n#2<-y\n\n",
        "a macro call is its name, its parameter text, its body, then each argument"
    );
}

#[test]
fn rule_failure_tracingmacros_says_nothing_when_it_is_off() {
    let it = run("\\def\\a{body}\\a");
    assert_eq!(it.transcript(), "");
}

#[test]
fn rule_success_tracingmacros_traces_a_macro_with_no_arguments() {
    let it = run("\\def\\a{B}\\tracingmacros=1 \\a");
    assert_eq!(it.transcript(), "\\a ->B\n\n");
}

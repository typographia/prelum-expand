//! Printing: \the, \number, \message, \show and \showthe.
//!
//! Test names follow the obligations in spec/print.allium: every obligation id,
//! snake-cased, is a test name here.  tools/check-obligations.py fails when one
//! is missing.
//!
//! The expected strings were taken from pdftex, so a test that passes here and
//! a run of the same input through pdftex agree.

use prelum_expand::{DiagnosticKind, Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable, Token};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The characters the loop recorded, without the endline space.
///
/// \the inserts character tokens into the input, so the way to see what it
/// printed is to read the tokens the main loop then records.
fn inserted(it: &Interpreter) -> String {
    let mut s: String = it
        .tokens()
        .iter()
        .map(|t| match t {
            Token::Char(c, _) => *c,
            _ => '?',
        })
        .collect();
    if s.ends_with(' ') {
        s.pop();
    }
    s
}

// ----------------------------------------------------------------
// \the
// ----------------------------------------------------------------

#[test]
fn rule_success_the_inserts_an_integer() {
    let it = run("\\count0=42 \\the\\count0");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(it.diagnostics().len(), 0);
    assert_eq!(inserted(&it), "42");
}

#[test]
fn rule_failure_the_inserts_an_integer_1() {
    // A dimension is not an integer: \the takes the other path.
    let it = run("\\dimen0=1.5pt \\the\\dimen0");
    assert_eq!(inserted(&it), "1.5pt");
}

#[test]
fn rule_success_the_inserts_a_dimension() {
    // print_scaled prints at least one digit after the point and rounds the
    // fifth, so one scaled point is 0.00002pt.
    assert_eq!(inserted(&run("\\dimen0=1.5pt \\the\\dimen0")), "1.5pt");
    assert_eq!(inserted(&run("\\dimen0=-1pt \\the\\dimen0")), "-1.0pt");
    assert_eq!(
        inserted(&run("\\dimen0=0.00001pt \\the\\dimen0")),
        "0.00002pt"
    );
    // 1in is 7227/100 pt, which is not a finite decimal: 72.26999pt.
    assert_eq!(inserted(&run("\\dimen0=1in \\the\\dimen0")), "72.26999pt");
}

#[test]
fn rule_failure_the_inserts_a_dimension_1() {
    // An integer is not a dimension: no unit is printed.
    let it = run("\\count0=42 \\the\\count0");
    assert_eq!(inserted(&it), "42");
}

#[test]
fn rule_success_the_rejects_a_non_internal() {
    let it = run("\\the a");
    assert_eq!(it.diagnostics().len(), 1);
    assert!(matches!(
        it.diagnostics()[0].kind,
        DiagnosticKind::CantUseAfterThe { ref what } if what == "the letter a"
    ));
    // The offending token is consumed, so only the endline space is left.
    assert_eq!(it.tokens().len(), 1);
    assert_eq!(inserted(&it), "");
}

#[test]
fn rule_failure_the_rejects_a_non_internal_1() {
    // An internal quantity is accepted, and plain's first page number is a
    // value like any other.
    let it = run("\\the\\count0");
    assert_eq!(it.diagnostics().len(), 0);
    assert_eq!(inserted(&it), "1");
}

// ----------------------------------------------------------------
// \number
// ----------------------------------------------------------------

#[test]
fn rule_success_number_prints_an_integer() {
    assert_eq!(inserted(&run("\\count0=42 \\number\\count0")), "42");
    assert_eq!(inserted(&run("\\number -3")), "-3");
}

#[test]
fn rule_failure_number_prints_an_integer_1() {
    // No unit is ever printed, and zero is one digit.
    assert_eq!(inserted(&run("\\number\\count0")), "1");
    assert_eq!(inserted(&run("\\number 0")), "0");
}

#[test]
fn rule_success_number_reads_a_dimension_as_scaled_points() {
    assert_eq!(inserted(&run("\\dimen0=1.5pt \\number\\dimen0")), "98304");
    assert_eq!(inserted(&run("\\dimen0=1pt \\number\\dimen0")), "65536");
}

#[test]
fn rule_failure_number_reads_a_dimension_as_scaled_points_1() {
    // An integer is already in scaled points, so it is not multiplied.
    assert_eq!(inserted(&run("\\count0=7 \\number\\count0")), "7");
}

// ----------------------------------------------------------------
// \romannumeral
// ----------------------------------------------------------------

#[test]
fn rule_success_roman_numeral_prints_lowercase() {
    assert_eq!(inserted(&run("\\romannumeral1")), "i");
    assert_eq!(inserted(&run("\\romannumeral1990")), "mcmxc");
}

#[test]
fn rule_failure_roman_numeral_prints_lowercase_1() {
    // The symbol is lowercase whatever the case of the command.
    assert_eq!(inserted(&run("\\romannumeral4")), "iv");
}

// ----------------------------------------------------------------
// \eTeXversion
// ----------------------------------------------------------------

#[test]
fn rule_success_the_extensions_version_is_two() {
    // An internal integer, not a convert (etex.ch:3219): it is read where a
    // number is scanned, so a format's number test sees 2, and \message
    // prints the control sequence itself because it does not expand.
    let it = run("\\message{[\\eTeXversion]}");
    assert_eq!(it.transcript(), "[\\eTeXversion ]");
    let it = run("\\count0=\\eTeXversion \\message{\\the\\count0}");
    assert_eq!(it.transcript(), "2");
    // It is not \undefined: a format's e-TeX test passes.
    let it = run("\\ifx\\eTeXversion\\undefined\\message{no}\\else\\message{yes}\\fi");
    assert_eq!(it.transcript(), "yes");
}

#[test]
fn rule_success_the_extensions_revision_is_dot_six() {
    // The other half of the e-TeX identity: pgf tests this one, so a missing
    // revision stops the package even when \eTeXversion is 2.
    let it = run("\\message{[\\eTeXrevision]}");
    assert_eq!(it.transcript(), "[.6]");
    let it = run("\\ifx\\eTeXrevision\\undefined\\message{no}\\else\\message{yes}\\fi");
    assert_eq!(it.transcript(), "yes");
}

#[test]
fn rule_success_the_newline_character_ends_the_line() {
    // LaTeX sets \newlinechar to 10; ^^J in a message is that character.
    let it = run("\\newlinechar=10 \\message{A^^JB}");
    assert_eq!(it.transcript(), "A\nB");
    // A character that is not the newline character keeps its ^^ notation.
    let it = run("\\message{A^^AB}");
    assert_eq!(it.transcript(), "A^^AB");
}

#[test]
fn rule_success_roman_numeral_is_subtractive() {
    assert_eq!(inserted(&run("\\romannumeral9")), "ix");
    assert_eq!(inserted(&run("\\romannumeral40")), "xl");
    assert_eq!(inserted(&run("\\romannumeral900")), "cm");
}

#[test]
fn rule_failure_roman_numeral_is_subtractive_1() {
    // Without a smaller symbol before a larger one the form is additive.
    assert_eq!(inserted(&run("\\romannumeral8")), "viii");
    assert_eq!(inserted(&run("\\romannumeral3000")), "mmm");
}

#[test]
fn rule_success_roman_numeral_below_one_prints_nothing() {
    assert_eq!(inserted(&run("\\romannumeral0")), "");
    assert_eq!(inserted(&run("\\romannumeral-5")), "");
}

#[test]
fn rule_failure_roman_numeral_below_one_prints_nothing_1() {
    // One is the smallest value that prints.
    assert_eq!(inserted(&run("\\romannumeral1")), "i");
}

// ----------------------------------------------------------------
// \meaning
// ----------------------------------------------------------------

#[test]
fn rule_success_meaning_uses_the_escapechar() {
    let it = run("\\escapechar=124 \\meaning\\relax");
    assert_eq!(inserted(&it), "|relax");
    let it = run("\\escapechar=124 \\meaning\\count0");
    assert_eq!(inserted(&it), "|count0");
}

#[test]
fn rule_failure_meaning_uses_the_escapechar_1() {
    // The default 92 is the backslash.
    let it = run("\\meaning\\relax");
    assert_eq!(inserted(&it), "\\relax");
}

#[test]
fn rule_success_meaning_prints_a_meaning() {
    let it = run("\\def\\a{x}\\message{[\\meaning\\a]}");
    assert_eq!(it.transcript(), "[macro:->x]");
    let it = run("\\message{[\\meaning\\a][\\meaning\\relax]}");
    assert_eq!(it.transcript(), "[undefined][\\relax]");
}

#[test]
fn rule_failure_meaning_prints_a_meaning_1() {
    // A character has no meaning in this sense; it has a description.
    let it = run("\\message{[\\meaning a]}");
    assert_eq!(it.transcript(), "[the letter a]");
}

#[test]
fn rule_success_meaning_prints_a_character() {
    let it = run("\\message{[\\meaning a][\\meaning1]}");
    assert_eq!(it.transcript(), "[the letter a][the character 1]");
}

#[test]
fn rule_failure_meaning_prints_a_character_1() {
    // A control sequence is not a character.
    let it = run("\\message{[\\meaning\\a]}");
    assert_eq!(it.transcript(), "[undefined]");
}

#[test]
fn rule_success_meaning_does_not_expand_its_argument() {
    // The body is printed by show_token_list, which puts a space after a
    // control sequence.
    let it = run("\\def\\b{x}\\def\\a{\\b}\\message{[\\meaning\\a]}");
    assert_eq!(it.transcript(), "[macro:->\\b ]");
}

#[test]
fn rule_failure_meaning_does_not_expand_its_argument_1() {
    // The macro itself, not its expansion.
    let it = run("\\def\\b{x}\\def\\a{\\b}\\message{[\\meaning\\a][\\a]}");
    assert_eq!(it.transcript(), "[macro:->\\b ][x]");
}

#[test]
fn rule_success_meaning_has_no_line_break() {
    let it = run("\\def\\a{x}\\message{[\\meaning\\a]}");
    assert!(!it.transcript().contains('\n'));
}

#[test]
fn rule_failure_meaning_has_no_line_break_1() {
    // \show does print the break, because its selector is the terminal.
    let it = run("\\def\\a{x}\\show\\a");
    assert_eq!(it.transcript(), "> \\a=macro:\n->x.\n");
}

// ----------------------------------------------------------------
// \message

// ----------------------------------------------------------------

#[test]
fn rule_success_message_expands_its_argument() {
    let it = run("\\def\\a{xy}\\message{<\\a>}");
    assert_eq!(it.transcript(), "<xy>");
}

#[test]
fn rule_failure_message_expands_its_argument_1() {
    // Expansion stops at a primitive: it is printed, not performed.
    let it = run("\\def\\a{xy}\\message{<\\a\\relax>}");
    assert_eq!(it.transcript(), "<xy\\relax >");
}

#[test]
fn rule_success_message_prints_commands_by_name() {
    // print_cs adds the space after a name of more than one character, so the
    // space in the source after \relax is not what separates the two words.
    let it = run("\\message{a\\relax b}");
    assert_eq!(it.transcript(), "a\\relax b");
}

#[test]
fn rule_failure_message_prints_commands_by_name_1() {
    // Characters print as themselves, with no space of their own.
    let it = run("\\message{ab}");
    assert_eq!(it.transcript(), "ab");
}

#[test]
fn rule_success_message_separates_from_what_came_before() {
    // issue_message prints a space when the terminal is mid-line.
    let it = run("\\message{A}\\message{B}");
    assert_eq!(it.transcript(), "A B");
}

#[test]
fn rule_failure_message_separates_from_what_came_before_1() {
    // The first message is at the start of a line, so it gets no space.
    let it = run("\\message{A}");
    assert_eq!(it.transcript(), "A");
}

// ----------------------------------------------------------------
// \show and \showthe
// ----------------------------------------------------------------

#[test]
fn rule_success_show_prints_a_meaning() {
    let it = run("\\show\\count");
    assert_eq!(it.transcript(), "> \\count=\\count.\n");
}

#[test]
fn rule_failure_show_prints_a_meaning_1() {
    // Not a control sequence: there is no name= part.
    let it = run("\\show a");
    assert_eq!(it.transcript(), "> the letter a.\n");
}

#[test]
fn rule_success_show_prints_a_macro() {
    // The parameter text, the end_match token as "->", then the body.
    let it = run("\\def\\b#1#2.{x#1y#2}\\show\\b");
    assert_eq!(it.transcript(), "> \\b=macro:\n#1#2.->x#1y#2.\n");
}

#[test]
fn rule_failure_show_prints_a_macro_1() {
    // A macro with no parameters has an empty parameter text.
    let it = run("\\def\\a{xy}\\show\\a");
    assert_eq!(it.transcript(), "> \\a=macro:\n->xy.\n");
}

#[test]
fn rule_success_show_the_prints_a_value() {
    let it = run("\\count0=42 \\showthe\\count0");
    assert_eq!(it.transcript(), "> 42.\n");
    let it = run("\\dimen0=1.5pt\\showthe\\dimen0");
    assert_eq!(it.transcript(), "> 1.5pt.\n");
}

#[test]
fn rule_success_a_character_without_a_visible_glyph_is_printed_in_caret_notation() {
    // print_char writes two carets and the code, so a byte with no glyph of
    // its own never reaches the transcript as itself: byte 1 is ^^A, byte
    // 128 is ^^80 and byte 200 is ^^c8.  (127 cannot be written at all: its
    // catcode is 15, so the reader drops it as an invalid character.)
    let it = run("\\message{^^01a^^80b^^c8c}");
    assert_eq!(it.transcript(), "^^Aa^^80b^^c8c");
}

#[test]
fn rule_failure_show_the_prints_a_value_1() {
    // A catcode is an integer, and prints without a unit.  A digit is catcode
    // 12 (other); a letter would be 11, which is also a plausible default, so
    // 12 is the value that proves the table was read.
    let it = run("\\showthe\\catcode48");
    assert_eq!(it.transcript(), "> 12.\n");
}

#[test]
fn rule_success_an_improper_alphabetic_constant_is_zero() {
    // A backtick before a control sequence of more than one character is
    // `0` (48), and the token goes back into the input (tex.web:8746):
    // `\delcode`\relax` in trip.tex is the case.
    let it = run("\\count0=\\number`\\relax \\message{[\\the\\count0]}");
    assert_eq!(it.transcript(), "[48]");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::ImproperAlphabeticConstant),
        "{:?}",
        it.diagnostics()
    );
}

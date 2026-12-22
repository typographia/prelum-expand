//! Active characters: a character with a meaning.
//!
//! Test names follow the obligations in spec/active.allium.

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
fn text(it: &Interpreter) -> String {
    let s: String = it
        .tokens()
        .iter()
        .map(|t| match t {
            Token::Char(c, _) => *c,
            _ => '?',
        })
        .collect();
    s.trim_end_matches(' ').to_string()
}

#[test]
fn rule_success_active_character_executes_its_meaning() {
    // The character is converted to the control sequence that names it, and
    // that sequence is a macro here.
    let it = run("\\catcode\u{60}z=13 \\def z{Q}z");
    assert_eq!(text(&it), "Q");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_failure_active_character_executes_its_meaning_1() {
    // The same character with no meaning is an undefined control sequence:
    // reported and skipped, not set.
    let it = run("\\catcode\u{60}z=13 z");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })));
    assert_eq!(text(&it), "");
}

#[test]
fn rule_success_active_character_is_expanded_when_it_is_read() {
    // \edef expands the character while it scans the body, so the Q is
    // frozen into \x before z is redefined.
    let it = run("\\catcode\u{60}z=13 \\def z{Q}\\edef\\x{z}\\def z{R}\\x");
    assert_eq!(text(&it), "Q");
}

#[test]
fn rule_failure_active_character_is_expanded_when_it_is_read_1() {
    // \def does not expand it, so the body holds the character and looks the
    // meaning up when it runs, after the redefinition.
    let it = run("\\catcode\u{60}z=13 \\def z{Q}\\def\\x{z}\\def z{R}\\x");
    assert_eq!(text(&it), "R");
}

#[test]
fn rule_success_let_copies_the_meaning_of_an_active_character() {
    // \let copies the meaning the character has now, so \a runs the body of
    // z; the character itself is not what is copied.
    let it = run("\\catcode\u{60}z=13 \\def z{Q}\\let\\a=z\\a");
    assert_eq!(text(&it), "Q");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_failure_let_copies_the_meaning_of_an_active_character_1() {
    // A character with no meaning is copied as undefined, not as the
    // character, so \a prints nothing and \meaning\a says so.
    let it = run("\\catcode\u{60}z=13 \\let\\a=z \\message{[\\meaning\\a]}");
    assert_eq!(it.transcript(), "[undefined]");
}

#[test]
fn rule_success_get_token_keeps_an_active_character() {
    // \string reads with get_token, so it sees the character and prints it
    // without the escape character.
    let it = run("\\string~");
    assert_eq!(text(&it), "~");
}

#[test]
fn rule_failure_get_token_keeps_an_active_character_1() {
    // A control symbol of the same name is a control sequence, and \string
    // prints the escape before it.
    let it = run("\\string\\~");
    assert_eq!(text(&it), "\\~");
}

#[test]
fn rule_success_an_active_character_has_its_own_namespace() {
    // An active z is active_base+"z" and the control symbol \z is
    // single_base+"z" (tex.web:7430, 7436).  Both names are one character,
    // which is where a shared namespace shows: defining one would replace
    // the other.
    let it = run("\\def\\z{S}\\catcode\u{60}z=13 \\def z{A}\\message{[\\z][z]}");
    assert_eq!(it.transcript(), "[S][A]");

    // The other order, and \let reads the active meaning rather than
    // writing through to the control symbol.
    let it = run("\\catcode\u{60}z=13 \\def z{A}\\let\\z=z\\message{[z][\\z]}");
    assert_eq!(it.transcript(), "[A][A]");

    // Redefining the active character leaves the control symbol alone.
    let it = run("\\def\\z{S}\\catcode\u{60}z=13 \\def z{A}\\def z{B}\\message{[\\z][z]}");
    assert_eq!(it.transcript(), "[S][B]");
}

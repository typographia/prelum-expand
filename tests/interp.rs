//! The main loop: assignments, conditionals, and the trip.tex frontier.
//!
//! Test names follow the obligations in spec/interp.allium: every obligation
//! id, snake-cased, is a test name here.  tools/check-obligations.py fails when
//! one is missing.
//!
//! TeX's character-constant prefix is written \u{60} in the sources below;
//! Rust reads that as the character itself.

use prelum_box::{is_running, Node};
use prelum_expand::{DiagnosticKind, FontSource, Interpreter, MathSize, Meaning, Stop};
use prelum_input::{BytesSource, Catcode, CatcodeTable, Personality, Token};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn run_xetex(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn text(it: &Interpreter) -> String {
    it.tokens()
        .iter()
        .map(|t| match t {
            Token::Char(c, _) => *c,
            _ => '?',
        })
        .collect()
}

#[test]
fn token_capture_is_opt_in() {
    let mut quiet = Interpreter::plain(CatcodeTable::plain());
    quiet.push_source(Box::new(BytesSource::new("quiet", b"ab".to_vec())));
    quiet.run();
    assert!(quiet.tokens().is_empty(), "no capture unless requested");

    let mut capturing = Interpreter::plain(CatcodeTable::plain());
    capturing.capture_tokens();
    capturing.push_source(Box::new(BytesSource::new("capture", b"ab".to_vec())));
    capturing.run();
    assert_eq!(text(&capturing), "ab ");
}

#[test]
fn macro_clones_share_body_and_parameter_storage() {
    let it = run("\\def\\x{ab}");
    let body = it
        .expander()
        .eqtb()
        .macros()
        .iter()
        .find(|m| m.body.len() == 2)
        .expect("the defined macro has its two-token body");
    let copy = body.clone();
    assert!(std::rc::Rc::ptr_eq(&body.body, &copy.body));
    assert!(std::rc::Rc::ptr_eq(&body.param_text, &copy.param_text));
}

/// The last token that is not the endline space.
fn last_non_space(it: &Interpreter) -> Option<&Token> {
    it.tokens()
        .iter()
        .rev()
        .find(|t| **t != Token::Char(' ', Catcode::Space))
}

// ----------------------------------------------------------------
// enum-comparable.StopReason
// ----------------------------------------------------------------

#[test]
fn enum_comparable_stop_reason() {
    assert_eq!(Stop::EndOfInput, Stop::EndOfInput);
    let it = run("\\dump");
    let stop = it.stop().expect("the run stops");
    assert_eq!(stop, Stop::Dumped);
    assert_ne!(stop, Stop::EndOfInput);
    assert_eq!(stop, it.stop().expect("and stays stopped"));
}

// ----------------------------------------------------------------
// invariant.Interpreter.ConditionalDepthIsNotNegative
// ----------------------------------------------------------------

#[test]
fn invariant_interpreter_conditional_depth_is_not_negative() {
    let it = run("\\iftrue \\iffalse \\fi \\fi");
    assert_eq!(it.conditional_depth(), 0);

    // An unmatched \fi is reported and does not go below zero.
    let it = run("\\fi");
    assert_eq!(it.conditional_depth(), 0);
    assert_eq!(it.diagnostics().len(), 1);
}

// ----------------------------------------------------------------
// entity-fields.Interpreter
// ----------------------------------------------------------------

#[test]
fn entity_fields_interpreter() {
    let it = run("\\iftrue a\\fi b");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(it.conditional_depth(), 0);
    assert_eq!(it.tokens().len(), 3, "a, b, and the endline space");
}

// ----------------------------------------------------------------
// \catcode
// ----------------------------------------------------------------

#[test]
fn rule_success_catcode_assignment_takes_effect() {
    let it = run("\\catcode\u{60}z=13 z");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'z')), Catcode::Active);
    // The character after the assignment was tokenized with the new table, so
    // it is converted to the active z and, being undefined, is reported as an
    // undefined control sequence (tex.web:22915).
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })));
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_failure_catcode_assignment_takes_effect_1() {
    // Only the named character changes.
    let it = run("\\catcode\u{60}z=13 +");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'z')), Catcode::Active);
    assert_eq!(
        last_non_space(&it),
        Some(&Token::Char('+', Catcode::Other))
    );
}

#[test]
fn rule_success_catcode_is_restored_by_a_group() {
    let it = run("{\\catcode\u{60}z=13}z");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'z')), Catcode::Letter);
    assert_eq!(
        last_non_space(&it),
        Some(&Token::Char('z', Catcode::Letter))
    );
}

#[test]
fn rule_failure_catcode_is_restored_by_a_group_1() {
    // Outside a group there is nothing to restore.
    let it = run("\\catcode\u{60}z=13");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'z')), Catcode::Active);
}

#[test]
fn a_definition_outside_a_group_does_not_disturb_the_next_group() {
    // `eq_define` saves only when `cur_level>level_one` (tex.web:5995), so a
    // top-level definition leaves nothing on the save stack.  If it did, the
    // entry would sit below the next group's boundary and the global `\let`
    // would drop it, moving the group's own `\catcode` entry to the boundary
    // where `end_group` never pops it: `\catcode` inside the group would then
    // outlive the `\endgroup`.
    let it = run("\\def\\a{x}\\begingroup\\catcode\u{60}z=13\\global\\let\\a\\relax\\endgroup z");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'z')), Catcode::Letter);
}

#[test]
fn rule_success_catcode_accepts_a_control_symbol_argument() {
    // The character constant: \u{60}\@ is 64, and \u{60}\^^@ is 0.
    let it = run("\\catcode\u{60}\\@=15 \\catcode\u{60}\\^^@=11");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'@')), Catcode::Invalid);
    assert_eq!(it.expander().lexer().catcodes().get(0), Catcode::Letter);
}

#[test]
fn rule_failure_catcode_accepts_a_control_symbol_argument_1() {
    // A multi-character control sequence is not a character constant: TeX
    // takes `0` and reads the token again, so what follows is scanned as
    // more input and `\ab` is an undefined name (pdftex reports the same
    // two errors in this order).
    let it = run("\\catcode\u{60}\\ab=15");
    assert_ne!(it.expander().lexer().catcodes().get(u32::from(b'@')), Catcode::Invalid);
    assert!(matches!(
        it.diagnostics()[0].kind,
        DiagnosticKind::ImproperAlphabeticConstant
    ));
}

#[test]
fn rule_success_catcode_can_be_queried_as_a_number() {
    // The right-hand side of the second assignment is a query.
    let it = run("\\catcode\u{60}#=6 \\catcode\u{60}U=\\catcode\u{60}#");
    assert_eq!(
        it.expander().lexer().catcodes().get(u32::from(b'U')),
        Catcode::Parameter
    );
}

#[test]
fn rule_failure_catcode_can_be_queried_as_a_number_1() {
    // A bare # is not a number.  TeX reports that and uses zero, so U becomes
    // an escape character rather than staying a letter (tex.web:8803).
    let it = run("\\catcode\u{60}U=#");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'U')), Catcode::Escape);
    assert_eq!(it.diagnostics().len(), 1);
}

#[test]
fn groups_are_recognized_by_catcode() {
    // A group is a catcode, not a character: with ! and ? made the group
    // delimiters, the definition between them is local to the group.
    let it = run("\\catcode`!=1 \\catcode`?=2 \\def\\x{outer}!\\def\\x{inner}?\\x");
    assert_eq!(text(&it).trim_end(), "outer");
}

#[test]
fn definition_bodies_use_brace_catcodes() {
    // With ! and ? as the brace characters, a body is still a body.
    let it = run("\\catcode`!=1 \\catcode`?=2 \\def\\x!ab?\\x");
    assert_eq!(text(&it).trim_end(), "ab");
}

// ----------------------------------------------------------------
// \endlinechar
// ----------------------------------------------------------------

#[test]
fn rule_success_endlinechar_is_assignable() {
    // The endline character is appended when a line is read, so the assignment
    // shows up on the next line.  -1 means no endline character at all.
    let it = run("\\endlinechar=-1\nx");
    assert_eq!(it.expander().lexer().endlinechar(), None);
    assert_eq!(text(&it), "x");
}

#[test]
fn rule_failure_endlinechar_is_assignable_1() {
    // 32 is a space, so the next line ends with one.
    let it = run("\\endlinechar=32\nx");
    assert_eq!(it.expander().lexer().endlinechar(), Some(32));
    assert_eq!(text(&it), "x ");
}

// ----------------------------------------------------------------
// scan_int
// ----------------------------------------------------------------

#[test]
fn rule_success_number_scan_discards_a_trailing_space() {
    let it = run("\\catcode\u{60}z=13 z");
    // The space ends the number, so the z is digested after the assignment:
    // it is active and undefined, which TeX reports and skips.
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })));
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn rule_failure_number_scan_discards_a_trailing_space_1() {
    // Without the space the z is read while the number is being scanned and is
    // backed up as a letter; the assignment comes too late to affect it.
    let it = run("\\catcode\u{60}z=13z");
    assert_eq!(it.expander().lexer().catcodes().get(u32::from(b'z')), Catcode::Active);
    assert_eq!(
        last_non_space(&it),
        Some(&Token::Char('z', Catcode::Letter))
    );
}

#[test]
fn rule_success_an_internal_unit_does_not_scan_the_space_after_it() {
    // The unit is a register, so scan_dimen reaches attach_sign without the
    // optional-space scan (tex.web:8983).  The \ifdim is therefore run by the
    // main loop, after the assignment: it sees 0pt and takes the else.  With
    // the space scanned it would run inside the assignment, see the old
    // 24.88pt, and take the then.
    let it = run("\\dimen0=24.88pt \\dimen1=1pt \
         \\dimen0=0\\dimen1 \\ifdim\\dimen0>1pt \\message{BIG}\\else \\message{SMALL}\\fi");
    assert_eq!(it.transcript(), "SMALL");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_an_internal_unit_does_not_scan_the_space_after_it_1() {
    // With a `pt` unit the optional space *is* scanned (attach_fraction
    // reaches `done`, tex.web:8864), so an expandable token there runs while
    // the assignment is still being scanned: \the sees the old value.
    let it = run("\\dimen0=24.88pt \\dimen0=1pt\\the\\dimen0");
    assert_eq!(text(&it), "24.88pt");
}

#[test]
fn rule_success_missing_number_is_zero() {
    // A # where a number belongs is reported and becomes zero, and the
    // assignment still happens: the endline character becomes 0.
    let it = run("\\endlinechar=#");
    assert_eq!(it.expander().lexer().endlinechar(), Some(0));
    assert_eq!(it.diagnostics().len(), 1);
}

#[test]
fn rule_failure_missing_number_is_zero_1() {
    let it = run("\\endlinechar=5");
    assert_eq!(it.expander().lexer().endlinechar(), Some(5));
    assert_eq!(it.diagnostics().len(), 0);
}

// ----------------------------------------------------------------
// \inputlineno
// ----------------------------------------------------------------

#[test]
fn rule_success_input_line_number_is_the_current_line() {
    let it = run("\\message{[\\the\\inputlineno]}\n\\message{[\\the\\inputlineno]}");
    assert_eq!(it.transcript(), "[1] [2]");
}

#[test]
fn rule_failure_input_line_number_is_the_current_line_1() {
    // A token list has no line of its own, so a macro body reports the line
    // that called it.
    let it = run("\\def\\x{\\the\\inputlineno}\n\n\\message{[\\x]}");
    assert_eq!(it.transcript(), "[3]");
}

#[test]
fn rule_success_input_line_number_is_read_only() {
    let it = run("\\inputlineno=5");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::CantUseInVerticalMode { .. })));
}

#[test]
fn rule_failure_input_line_number_is_read_only_1() {
    // The rejected assignment leaves the counter alone.
    let it = run("\\inputlineno=5\\message{[\\the\\inputlineno]}");
    assert_eq!(it.transcript(), "[1]");
}

#[test]
fn rule_success_ifodd_tests_the_low_bit() {
    assert_eq!(text(&run("\\ifodd1 y\\else n\\fi")).trim_end(), "y");
    assert_eq!(text(&run("\\ifodd2 y\\else n\\fi")).trim_end(), "n");
    // The low bit of -1 is 1, so a negative odd number is odd.
    assert_eq!(text(&run("\\ifodd-1 y\\else n\\fi")).trim_end(), "y");
}

#[test]
fn rule_failure_ifodd_tests_the_low_bit_1() {
    assert_eq!(text(&run("\\ifodd0 y\\else n\\fi")).trim_end(), "n");
}

#[test]
fn rule_success_ifodd_scans_an_integer() {
    let it = run("\\count0=3 \\ifodd\\count0 y\\else n\\fi");
    assert_eq!(text(&it).trim_end(), "y");
}

#[test]
fn rule_failure_ifodd_scans_an_integer_1() {
    // The count is read, not its name: 4 is even.
    let it = run("\\count0=4 \\ifodd\\count0 y\\else n\\fi");
    assert_eq!(text(&it).trim_end(), "n");
}

#[test]
fn rule_success_ifcase_selects_the_case() {
    let it = run("\\message{[\\ifcase0 a\\or b\\else c\\fi][\\ifcase1 a\\or b\\else c\\fi][\\ifcase2 a\\or b\\else c\\fi]}");
    assert_eq!(it.transcript(), "[a][b][c]");
}

#[test]
fn rule_failure_ifcase_selects_the_case_1() {
    // Case zero is the text before the first \or.
    let it = run("\\ifcase0 a\\or b\\fi");
    assert_eq!(text(&it).trim_end(), "a");
}

#[test]
fn rule_success_ifcase_uses_the_else_for_an_out_of_range_value() {
    let it = run("\\message{[\\ifcase2 a\\or b\\else c\\fi][\\ifcase-1 a\\or b\\else c\\fi]}");
    assert_eq!(it.transcript(), "[c][c]");
}

#[test]
fn rule_failure_ifcase_uses_the_else_for_an_out_of_range_value_1() {
    // A value that has a case does not reach the else.
    let it = run("\\ifcase1 a\\or b\\else c\\fi");
    assert_eq!(text(&it).trim_end(), "b");
}

#[test]
fn rule_success_ifcase_with_no_matching_case_and_no_else_runs_nothing() {
    let it = run("\\message{[\\ifcase1 a\\fi]}");
    assert_eq!(it.transcript(), "[]");
}

#[test]
fn rule_failure_ifcase_with_no_matching_case_and_no_else_runs_nothing_1() {
    let it = run("\\ifcase0 a\\fi");
    assert_eq!(text(&it).trim_end(), "a");
}

#[test]
fn rule_success_ifcase_skips_nested_conditionals() {
    let it = run("\\ifcase1 \\ifcase0 x\\or y\\fi\\or b\\fi");
    assert_eq!(text(&it).trim_end(), "b");
}

#[test]
fn rule_failure_ifcase_skips_nested_conditionals_1() {
    // The nested conditional is not skipped when its own case is selected.
    let it = run("\\ifcase0 \\ifcase1 x\\or y\\fi\\or b\\fi");
    assert_eq!(text(&it).trim_end(), "y");
}

#[test]
fn rule_success_ifcase_scans_an_integer() {
    let it = run("\\count0=2 \\ifcase\\count0 a\\or b\\or c\\fi");
    assert_eq!(text(&it).trim_end(), "c");
}

#[test]
fn rule_failure_ifcase_scans_an_integer_1() {
    let it = run("\\count0=1 \\ifcase\\count0 a\\or b\\or c\\fi");
    assert_eq!(text(&it).trim_end(), "b");
}

// ----------------------------------------------------------------
// conditionals
// ----------------------------------------------------------------

#[test]
fn rule_success_ifx_compares_meanings_not_names() {
    // Two undefined control sequences are equal.
    let it = run("\\ifx\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
    // A defined one is not.
    let it = run("\\def\\a{}\\ifx\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "no");
    // Two definitions of the same text are the same meaning, even though
    // they are different macros: expl3 relies on it, because the loader
    // and the code each define \ExplFileDate.
    let it = run("\\def\\a{x}\\def\\b{x}\\ifx\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
    // The body and the prefixes are part of the definition.
    let it = run("\\def\\a{x}\\def\\b{y}\\ifx\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "no");
    let it = run("\\def\\a{x}\\long\\def\\b{x}\\ifx\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "no");
    let it = run("\\def\\a{x}\\protected\\def\\b{x}\\ifx\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "no");
}

#[test]
fn rule_failure_ifx_compares_meanings_not_names_1() {
    // An undefined control sequence is not a character: the two meanings
    // differ.  A control sequence that was \let to a character is the
    // exception, and it has a rule of its own.
    let it = run("\\ifx a\\a same\\else differ\\fi");
    assert_eq!(text(&it).trim_end(), "differ");
}

#[test]
fn rule_success_ifx_compares_a_let_character() {
    // \let\b=/ gives \b the meaning of the character, so \ifx\b/ is true
    // even though one operand is a control sequence.
    let it = run("\\let\\b=/\\ifx\\b/yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
    // The code of the character is part of that meaning.
    let it = run("\\let\\b=a\\ifx\\b ayes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
    // \futurelet is built on this: it \let's a scratch control sequence to
    // the token that follows, and \ifx tells the caller what it was.  The
    // token itself stays in the input, so the `/` is still typeset.
    let it = run("\\def\\check{\\ifx\\x/slash\\else other\\fi}\\futurelet\\x\\check/");
    assert_eq!(text(&it).trim(), "slash/");
}

#[test]
fn rule_failure_ifx_compares_a_let_character_1() {
    // The control sequence must mean that character, not another one.
    let it = run("\\let\\b=x\\ifx\\b/yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
    // And a character is not a macro whose body is that character.
    let it = run("\\let\\b=a\\def\\c{a}\\ifx\\b\\c yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_success_if_compares_character_codes() {
    // The catcode is not part of the comparison.
    let it = run("\\if aa yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
}

#[test]
fn rule_failure_if_compares_character_codes_1() {
    let it = run("\\if ab yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_success_if_treats_a_non_character_as_one_value() {
    // Two control sequences both become (relax, 256), so they are equal.
    let it = run("\\if\\relax\\relax yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
}

#[test]
fn rule_failure_if_treats_a_non_character_as_one_value_1() {
    // A non-character is not equal to a character.
    let it = run("\\if\\relax a yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_success_if_expands_its_operands() {
    // Both macros expand to x before the comparison.
    let it = run("\\def\\a{x}\\def\\b{x}\\if\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
}

#[test]
fn rule_failure_if_expands_its_operands_1() {
    let it = run("\\def\\a{x}\\def\\b{y}\\if\\a\\b yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_success_ifcat_compares_category_codes() {
    // Letters match letters and other characters match other characters,
    // whatever the codes are.
    let it = run("\\ifcat ab yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
    let it = run("\\ifcat 12 yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
}

#[test]
fn rule_failure_ifcat_compares_category_codes_1() {
    // A letter and a control sequence are different command codes.
    let it = run("\\ifcat a\\relax yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn a_let_character_is_a_character_to_ifcat() {
    // `\let\x=6` puts a character *token* in the eqtb, and the test reads
    // the command from there (tex.web:9823): `\x` is an other character,
    // not a control sequence, so it matches `6` and not `\relax`.  A
    // `\chardef` control sequence is a control sequence
    // (`char_given > active_char`), which the second half checks.
    let it = run("\\let\\x=6 \\ifcat\\x6 yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
    let it = run("\\let\\x=6 \\ifcat\\x\\relax yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
    let it = run("\\chardef\\x=54 \\ifcat\\x6 yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_success_a_space_after_a_character_is_an_operand() {
    // After a character the lexer is in mid_line, so the space is a token:
    // the operands are a and the space, not a and a.
    let it = run("\\if a a yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_failure_a_space_after_a_character_is_an_operand_1() {
    // With no space the two characters are compared with each other.
    let it = run("\\if aa yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
}

#[test]
fn ifx_does_not_skip_a_space_after_a_character_either() {
    // The same rule for \ifx: the second operand is the space.
    let it = run("\\ifx a a same\\else differ\\fi");
    assert_eq!(text(&it).trim(), "differ");
}

#[test]
fn rule_success_ifnum_compares_numbers() {
    let it = run("\\ifnum 2<3 yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
    let it = run("\\ifnum 3<3 yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "no");
}

#[test]
fn rule_failure_ifnum_compares_numbers_1() {
    let it = run("\\ifnum 2>3 a\\else b\\fi");
    assert_eq!(text(&it).trim_end(), "b");
}

#[test]
fn rule_success_ifnum_reads_its_relation_with_expansion() {
    // Scanning the first integer stops as soon as it has one, so the inner
    // \if of the taken case is still open and its \else is the next token.
    // Only expanding gets past it, through the inner \fi, the \or of the
    // \ifcase and the outer \fi, to the relation: pdftex reads `>0`.
    let it = run("\\let\\iffoo\\iftrue\
         \\ifnum\\ifcase0 \\iffoo1\\else0 \\fi \\or1 \\fi>0 yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_failure_ifnum_reads_its_relation_with_expansion_1() {
    // When the relation is the next token there is nothing to expand.
    let it = run("\\ifnum1>0 yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
}

#[test]
fn rule_success_a_control_space_is_not_a_blank() {
    // `spacer` is the space *character* (tex.web:4077).  The control space
    // `\ ` is `ex_space` (tex.web:4143), a command of its own, so a scanner
    // that skips blanks leaves it alone and it ends the number: pdftex
    // reports "Missing = inserted for \ifnum" and compares 1 with 0, which
    // is the `no` branch.
    let it = run("\\def\\s{\\ }\\ifnum 1\\s>0 yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "no");
}

#[test]
fn rule_failure_a_control_space_is_not_a_blank_1() {
    // The character space is `spacer`, so the number scan does skip it and
    // the comparison sees the `>`: the same text with a plain space is yes.
    let it = run("\\ifnum 1 >0 yes\\else no\\fi");
    assert_eq!(text(&it).trim(), "yes");
}

#[test]
fn a_control_space_is_an_undelimited_argument() {
    // `@<Store the current token, but |goto continue| if it is a blank space
    // that would become an undelimited parameter@>` tests `cur_tok=space_token`
    // (tex.web:8049), a token value that names the space *character*.  A
    // control sequence that means a space has a control-sequence token value,
    // so it is a parameter like any other: `\a\x{y}` gives `#1` = `\x` and
    // `#2` = `y`, which is what pdftex prints.  Skipping it hands `{y}` to
    // `#1` and reads `#2` from beyond the call, which is how expl3's
    // `\exp_args:NNc \exp_after:wN \exp_stop_f: {newread}` lost its `\csname`
    // and ended a name that was never started.
    let it = run("\\expandafter\\let\\expandafter\\x\\csname \\endcsname\
         \\def\\a#1#2{\\message{ONE[\\detokenize{#1}] TWO[\\detokenize{#2}]}}\
         \\a\\x{y}");
    assert_eq!(it.transcript().trim(), "ONE[\\x ] TWO[y]");
}

#[test]
fn rule_success_nested_conditionals_are_skipped_correctly() {
    let it = run("\\iffalse a\\iftrue b\\fi c\\else d\\fi");
    assert_eq!(text(&it).trim_end(), "d");
}

#[test]
fn rule_failure_nested_conditionals_are_skipped_correctly_1() {
    // The inner \else belongs to the inner \if, so it does not end the skip.
    let it = run("\\iffalse \\iftrue a\\else b\\fi \\else c\\fi");
    assert_eq!(text(&it).trim_end(), "c");
}

#[test]
fn rule_success_else_selects_the_other_branch() {
    let it = run("\\iftrue a\\else b\\fi");
    assert_eq!(text(&it).trim_end(), "a");
    let it = run("\\iffalse a\\else b\\fi");
    assert_eq!(text(&it).trim_end(), "b");
}

#[test]
fn rule_failure_else_selects_the_other_branch_1() {
    // \else with nothing open is an error, not a branch.
    let it = run("a\\else b\\fi");
    assert!(!it.diagnostics().is_empty());
    assert_eq!(text(&it).trim_end(), "ab");
}

#[test]
fn rule_success_a_delimiter_met_twice_is_not_a_repeat() {
    // The \else of the inner \if arrives while \ifnum is still scanning, so
    // it is put back and read a second time once the conditional is
    // recorded.  That second read is ordinary, and the same shape later at
    // the same depth is ordinary too -- xcolor builds this pattern twice.
    let body = "\\let\\iffoo\\iftrue\
         \\ifnum\\ifcase0 \\iffoo1\\else0 \\fi \\or1 \\fi>0";
    let it = run(&format!("{body} A\\else B\\fi {body} C\\else D\\fi"));
    assert_eq!(text(&it).trim_end(), "AC");
    assert!(it.diagnostics().is_empty());

    // The same record must not survive the condition it belongs to: after
    // the scan has recorded its value and the skip has eaten the \fi, a
    // later condition at the same depth is a new one.  `\@arraycr` wraps
    // \cr in exactly this pair of tricks.
    let it = run(r"\ifnum0=`}\fi \ifnum0=`{\fi A");
    assert_eq!(text(&it).trim_end(), "A");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn rule_failure_a_delimiter_met_twice_is_not_a_repeat_1() {
    // Without an earlier delimiter there is no record to confuse the second
    // read, and the branch is chosen as usual.
    let it = run("\\iftrue A\\else B\\fi");
    assert_eq!(text(&it).trim_end(), "A");
}

// ----------------------------------------------------------------
// the dispatch loop
// ----------------------------------------------------------------

#[test]
fn rule_success_an_undefined_name_is_reported() {
    // An undefined name is TeX's "Undefined control sequence": complained
    // about and skipped, so a document with a typo runs to its end
    // (tex.web:22915).
    let it = run("\\frobnicate");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })));
}

#[test]
fn rule_success_an_unboundary_keeps_the_next_token() {
    // \noboundary reads the token after it and gives it back, so the x that
    // follows is still executed (tex.web:20047).
    let it = run("\\noboundary x");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(text(&it).trim(), "x");
}

#[test]
fn rule_failure_an_unimplemented_primitive_stops_the_run_1() {
    // An implemented primitive does not stop anything.
    let it = run("\\relax x");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(text(&it).trim_end(), "x");
}

#[test]
fn rule_success_character_token_is_recorded() {
    let it = run("ab");
    assert_eq!(text(&it), "ab ");
}

#[test]
fn rule_failure_character_token_is_recorded_1() {
    // A primitive is executed, not recorded.
    let it = run("\\relax");
    assert!(it.tokens().is_empty());
}

// ----------------------------------------------------------------
// \let of a primitive
// ----------------------------------------------------------------

#[test]
fn rule_success_a_let_of_a_primitive_copies_its_behaviour() {
    // \c is now the \count primitive, so it scans a register number.
    let it = run("\\let\\c=\\count \\c3=5");
    assert_eq!(it.expander().eqtb().count(3), 5);
    assert_eq!(it.diagnostics().len(), 0);

    // And the copy is visible to \ifx, because it is the same meaning.
    let it = run("\\let\\c=\\count \\ifx\\c\\count \\message{same}\\fi");
    assert_eq!(it.transcript(), "same");
}

#[test]
fn rule_failure_a_let_of_a_primitive_copies_its_behaviour_1() {
    // The copy is of the meaning, so a \relax target stays inert: the digits
    // are read as text and no register changes.
    let it = run("\\let\\c=\\relax \\c3=5");
    assert_eq!(it.expander().eqtb().count(3), 0);
    assert_eq!(text(&it), "3=5 ");
}

// ----------------------------------------------------------------
// definitions (specified in expand.allium, exercised through the loop)
// ----------------------------------------------------------------

#[test]
fn definitions_are_executed() {
    let it = run("\\def\\a{x}\\a");
    assert_eq!(text(&it).trim_end(), "x");
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
}

#[test]
fn xdef_expands_its_body() {
    let it = run("\\def\\a{x}\\xdef\\b{\\a}\\b");
    assert_eq!(text(&it).trim_end(), "x");
}

// ----------------------------------------------------------------
// trip.tex
// ----------------------------------------------------------------

/// trip.tex line 60, without the page builder: an empty \output inserts
/// nothing, \weird builds its name, and \inputlineno is the line of the
/// \message.
#[test]
fn rule_success_ifdefined_tests_whether_a_control_sequence_has_a_meaning() {
    let it = run(r"\ifdefined\count\message{a}\else\message{b}\fi
                    \ifdefined\nosuch\message{c}\else\message{d}\fi
                    \ifdefined a\message{e}\else\message{f}\fi");
    assert_eq!(it.transcript(), "a d e");
}

#[test]
fn rule_success_ifcsname_builds_the_name_and_only_tests_it() {
    let it = run(r"\ifcsname count\endcsname\message{a}\else\message{b}\fi
                    \ifcsname nosuch\endcsname\message{c}\else\message{d}\fi
                    \def\zz{1}\ifcsname zz\endcsname\message{e}\fi
                    \ifdefined\nosuch\message{f}\else\message{g}\fi");
    assert_eq!(it.transcript(), "a d e g");
}

#[test]
fn csname_and_a_single_character_control_sequence_are_the_same() {
    // A one-character name becomes the control symbol, not a hashed entry:
    // \expandafter\ifx\csname a\endcsname\a is true (tex.web:7783).
    let it = run(
        "\\def\\a{x}\\expandafter\\ifx\\csname a\\endcsname\\a\\message{same}\\else\\message{diff}\\fi",
    );
    assert_eq!(it.transcript(), "same");

    // XeTeX keeps one single-character slot per BMP scalar, so the same rule
    // covers \雪.  A non-BMP scalar needs two UTF-16 units and is hashed by
    // both \csname and \def (xetex.web:8683-8689, 9155-9160).
    let it = run_xetex(
        "\\def\\雪{snow}\\def\\🍌{banana}\\
         \\expandafter\\ifx\\csname 雪\\endcsname\\雪\\message{A}\\else\\message{B}\\fi\\
         \\expandafter\\ifx\\csname 🍌\\endcsname\\🍌\\message{C}\\else\\message{D}\\fi",
    );
    assert_eq!(it.transcript(), "A C");
}

#[test]
fn an_alphabetic_constant_reads_a_xetex_character_constant() {
    // `` `\雪 `` is the BMP scalar 38634.  `` `\🍌 `` is the non-BMP scalar
    // 127820: XeTeX stores it as a surrogate pair and
    // `scan_alphabetic` turns the pair back into the scalar
    // (xetex.web:8746).
    let it = run_xetex(
        "\\count255=`\\雪 \\relax \\count4095=`\\🍌 \\relax
         \\message{[\\the\\count255][\\the\\count4095]}",
    );
    assert_eq!(it.transcript(), "[38634][127820]");
}

#[test]
fn rule_success_unless_inverts_the_next_conditional() {
    let it = run(r"\unless\ifx\count\dimen\message{a}\else\message{b}\fi
                    \unless\iftrue\message{c}\else\message{d}\fi
                    \iftrue\message{e}\else\message{f}\fi");
    assert_eq!(it.transcript(), "a d e");
}

#[test]
fn rule_success_unless_belongs_to_the_conditional_it_names() {
    // `\unless` reads the conditional with `get_token` and marks *that*
    // token (etex.ch:4743), so a conditional expanded while the operands are
    // scanned does not take the negation.  A flag for "the next conditional"
    // did: `\one`'s `\iftrue` took it and the outer `\ifnum` lost it.
    // expl3's `\reverse_if:N \if_int_compare:w` is the same shape, and losing
    // the negation there turned every `<` comparison into `<=`.
    let it = run(r"\def\one{\iftrue1\fi}
                    \unless\ifnum\one=1 \message{a}\else\message{b}\fi
                    \unless\ifnum\one=2 \message{c}\else\message{d}\fi");
    assert_eq!(it.transcript(), "b c");
}

#[test]
fn rule_failure_unless_needs_a_conditional() {
    // etex.ch:4745: `\unless` before anything else complains and forgets it,
    // backing the token up so the run goes on.
    let it = run(r"\unless x\message{a}");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::UnlessNotConditional));
    assert_eq!(it.transcript(), "a");
}

#[test]
fn trip_line_60_message_lands() {
    let it = run(concat!(
        "\\def\\gobble#1{}\n",
        "\\def\\weird#1{\\csname\\expandafter\\gobble\\string#1 \\string\\csname\\endcsname}\n",
        "\\message{\\the\\output\\weird\\one on line \\the\\inputlineno}",
    ));
    assert_eq!(it.transcript(), "\\one \\csname on line 3");
}

/// Metric files from a directory, for the runs that load a real font.
struct DirFonts(std::path::PathBuf);

impl FontSource for DirFonts {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let mut path = self.0.clone();
        path.push(format!("{}.tfm", String::from_utf8_lossy(name)));
        std::fs::read(path).ok()
    }
}

/// Where the engine currently gives up on trip.tex.
fn trip_path() -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/web2c/triptrap/trip.tex");
    path.exists().then_some(path)
}

#[test]
fn trip_dumps_at_line_92() {
    let Some(path) = trip_path() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let mut it = Interpreter::new(CatcodeTable::plain());
    it.capture_tokens();
    // The trip font is the one TRIP.PL describes; tectonic keeps a TFM of it.
    let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/tectonic/tests/trip");
    if fonts.exists() {
        it.set_font_source(Box::new(DirFonts(fonts)));
    }
    it.push_source(Box::new(
        BytesSource::from_path(&path).expect("trip.tex is readable"),
    ));
    let stop = it.run();

    // Lines 22-92 run.  Line 90 is a \let of \next to \dump, and line 92
    // calls it: the dump ends the run, which is what the first pass of trip
    // is supposed to do.
    assert_eq!(stop, Stop::Dumped);
    assert!(it.transcript().contains("on line 60"));

    let lexer = it.expander().lexer();
    let cat = |c: u8| lexer.catcodes().get(u32::from(c));

    // Lines 2-5: the braces, the dollar, the alignment tab.
    assert_eq!(cat(b'{'), Catcode::BeginGroup);
    assert_eq!(cat(b'}'), Catcode::EndGroup);
    assert_eq!(cat(b'&'), Catcode::AlignTab);
    // Line 4: \$ was made active inside a group, so the group must have put
    // it back.
    assert_eq!(cat(b'$'), Catcode::MathShift);
    // Line 8: the \catcode inside the \xdef body must NOT have run.
    assert_eq!(cat(b'%'), Catcode::Comment);

    // Lines 12-20: the iniTeX branch of the \ifx was taken.
    assert_eq!(cat(b'#'), Catcode::Parameter);
    assert_eq!(cat(b'U'), Catcode::Parameter, "U = the catcode of #");
    assert_eq!(cat(b'^'), Catcode::Superscript);
    assert_eq!(cat(b'|'), Catcode::Subscript, "line 15: | is catcode 8");
    assert_eq!(cat(b'~'), Catcode::Ignored);
    assert_eq!(cat(b'*'), Catcode::Space);
    assert_eq!(cat(b'E'), Catcode::Other);
    assert_eq!(cat(b'@'), Catcode::Invalid);
    assert_eq!(cat(1), Catcode::Subscript, "from ^^A");
    assert_eq!(cat(0), Catcode::Letter, "from the control symbol ^^@");
    assert_eq!(cat(127), Catcode::Escape, "from ^^? = badness");

    // Line 21 gave the null font a twelfth parameter: 13pt.
    let font = it.expander().eqtb().font(0);
    assert_eq!(font.params.len(), 12);
    assert_eq!(font.params[11], 851_968);

    // Lines 22-24: trip at its design size, a half-size copy, and a
    // twenty-second parameter on the copy.
    let (trip, smalltrip) = {
        let ex = it.expander_mut();
        let trip = ex.lexer_mut().interner_mut().intern_multi(b"trip");
        let smalltrip = ex.lexer_mut().interner_mut().intern_multi(b"smalltrip");
        match (ex.eqtb().get(trip), ex.eqtb().get(smalltrip)) {
            (Meaning::Font(a), Meaning::Font(b)) => (a, b),
            other => panic!("lines 22-23 should define two fonts, got {other:?}"),
        }
    };
    let trip_font = it.expander().eqtb().font(trip);
    let small_font = it.expander().eqtb().font(smalltrip);
    assert_eq!(&trip_font.name[..], b"trip");
    assert_eq!(trip_font.size, 655_360, "10pt design size");
    assert_eq!(small_font.size, 327_680, "scaled 500");
    assert_eq!(small_font.params[21], 458_752, "7pt axis height");

    // Line 25 puts it in all three sizes of family 2.
    for size in MathSize::ALL {
        assert_eq!(it.expander().eqtb().math_font(size, 2), smalltrip);
    }

    // Line 29's \show prints the mode primitive.  Line 30 prints the font
    // line 23 selected, then the empty page's shrink and goal; line 60 adds
    // its \message.
    let transcript = it.transcript();
    // Lines 26 and 28 report the invalid mathchar and magnification; the
    // transcript also traces the opened file.  The `\show`/`\showthe`
    // outputs come before line 60's message.
    assert!(transcript.contains("! Bad mathchar (32768)."));
    assert!(transcript.contains("! Illegal magnification has been changed to 1000."));
    // Line 27 loads the same file at the same size, so the record is
    // reused and renamed: the current font now prints as \rip.
    let shown = [
        "> \\errorstopmode=\\errorstopmode.",
        "> \\rip .",
        "> 0.0pt.",
        "> 16383.99998pt.",
        "\\one \\csname on line 60",
    ];
    let mut at = 0;
    for part in shown {
        let Some(found) = transcript[at..].find(part) else {
            panic!("missing transcript part {part:?}");
        };
        at += found + part.len();
    }
    // Line 78's \showlists prints the nest the alignment left behind, and
    // line 79's \showbox0 prints the box line 76 built.
    assert!(transcript.contains("### horizontal mode entered at line 77"));
    assert!(transcript.contains("> \\box0="));

    // Line 33 builds a vbox holding an hrule and \skip200 (10pt), then sets
    // its width to -2pt; the rule's width is running, so the box is 0 wide
    // before the assignment.  Its height is 0.4pt of rule plus 10pt of glue.
    let box200 = it.expander().eqtb().box_register(200).expect("box 200");
    let Node::VList(v) = box200 else {
        panic!("line 33 should store a vbox in 200, got {box200:?}");
    };
    assert_eq!(v.dims.width, -131_072, "-2pt");
    assert_eq!(v.dims.height, 681_574, "0.4pt + 10pt");
    assert_eq!(v.dims.depth, 0);
    assert_eq!(v.list.len(), 2);
    match &v.list[0] {
        Node::Rule(r) => {
            assert!(is_running(r.dims.width), "an hrule has a running width");
            assert_eq!(r.dims.height, 26_214, "0.4pt");
        }
        other => panic!("the vbox should start with a rule, got {other:?}"),
    }
    match &v.list[1] {
        Node::Glue(g) => assert_eq!(g.width, 655_360, "\\skip200 is 10pt"),
        other => panic!("the vbox should end with glue, got {other:?}"),
    }

    // Line 33 also sets box 100 to \hbox{A} in the font line 23 selected.
    let box100 = it.expander().eqtb().box_register(100).expect("box 100");
    let Node::HList(h) = box100 else {
        panic!("line 33 should store an hbox in 100, got {box100:?}");
    };
    assert_eq!(h.dims.width, 131_072, "A is 2pt wide in the trip font");
    match &h.list[0] {
        Node::Glyph(g) => {
            assert_eq!(g.font, trip);
            assert_eq!(g.ch, u32::from(b'A'));
        }
        other => panic!("the hbox should hold one glyph, got {other:?}"),
    }

    // Every diagnostic before the wall is one trip.tex asks for: two
    // out-of-range codes on line 26, and on lines 72-75 the three that the
    // pattern scanner is meant to produce.  Line 74's \the\skip8 expands to
    // 0.01015pt, whose "1"s are letters because line 72 gave them an
    // \lccode; line 75's \? is a character command, which \patterns refuses,
    // and 0B2B0 is the same pattern as bb1 because \lccode`B is b.
    //
    // Line 29's `\countdef\counta=256` is *not* a diagnostic here: trip was
    // written for classic TeX's 256 registers, and e-TeX accepts 32767
    // (pdftex.web:39416).  The register exists and the definition succeeds.
    //
    // Line 73's `{\parindent\\\looseness-1}` used to add an illegal-unit
    // report of our own, because the paragraph's `\hskip` scanned its width
    // before `\everypar` had run and read the everypar list instead.  The
    // paragraph-start rule now puts the token back first (tex.web:21104), so
    // the report is gone and this list is TeX's.
    let kinds: Vec<String> = it
        .diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "Bad character code (256)",
            "Bad mathchar (32768)",
            // Line 27 asks for a font at `scaled 32769`, one past the largest
            // legal magnification (tex.web:23358).
            "Illegal magnification has been changed to 1000",
            "Missing number, treated as zero",
            // Line 32 writes `5fil\ifdim...\fi lll`, which is four l's: TeX
            // clamps the unit to filll and says so (tex.web:8930).
            "Illegal unit of measure (replaced by filll)",
            // Line 61 uses \badness as a command, which TeX forbids in
            // every mode: it is a last_item, not a place.
            "You can't use `\\badness' in vertical mode",
            "Bad \\patterns",
            "Nonletter",
            "Duplicate pattern",
            // Line 78's alignment cell sets `1Z1pts`, and the trip font's
            // Z has a zero width index -- `char_exists` is `b0>0`
            // (tex.web:10837) -- so the character is not there.
            "Missing character: There is no Z in font trip!",
        ]
    );
}

#[test]
fn trip_dol_body_holds_an_active_dollar() {
    let Some(path) = trip_path() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(
        BytesSource::from_path(&path).expect("trip.tex is readable"),
    ));
    it.run();

    let ex = it.expander_mut();
    let dol = ex.lexer_mut().interner_mut().intern_multi(b"dol");
    match ex.eqtb().get(dol) {
        Meaning::Macro(id) => {
            let body = &ex.eqtb().macro_(id).body;
            assert_eq!(body.len(), 1);
            assert_eq!(body[0].0, Token::Char('$', Catcode::Active));
        }
        other => panic!("\\dol should be a macro, got {other:?}"),
    }
}

#[test]
fn rule_success_ifdim_compares_dimensions() {
    // Both sides are scanned as dimensions, so 1pt and 1.0pt are equal.
    let it = run("\\ifdim 1pt=1.0pt yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
    let it = run("\\ifdim 1.5pt<2pt yes\\else no\\fi");
    assert_eq!(text(&it).trim_end(), "yes");
}

#[test]
fn rule_failure_ifdim_compares_dimensions_1() {
    // A dimension register on either side is read at its value in scaled
    // points.
    let it = run("\\dimen0=2pt \\ifdim\\dimen0>1pt a\\else b\\fi");
    assert_eq!(text(&it).trim_end(), "a");
    let it = run("\\dimen0=2pt \\ifdim\\dimen0=1pt a\\else b\\fi");
    assert_eq!(text(&it).trim_end(), "b");
}

#[test]
fn rule_success_a_conditional_is_executed_while_scanning() {
    // \message expands its argument, and expansion executes conditionals: the
    // false branch never reaches the transcript.
    let it = run("\\message{\\ifnum 1>2\\else x\\fi}");
    assert_eq!(it.transcript(), "x");
}

#[test]
fn rule_failure_a_conditional_is_executed_while_scanning_1() {
    // The true branch is taken, and what follows the \else is skipped.
    let it = run("\\message{\\ifnum 1<2 y\\else z\\fi}");
    assert_eq!(it.transcript(), "y");
}

#[test]
fn rule_success_a_box_conditional_tests_the_register() {
    let it = run(
        "\\setbox0=\\hbox{A}\\setbox1=\\vbox{A}\\message{[\\ifvoid0 y\\else n\\fi][\\ifhbox0 y\\else n\\fi][\\ifvbox1 y\\else n\\fi][\\ifvoid2 y\\else n\\fi]}",
    );
    assert_eq!(it.transcript(), "[n][y][y][y]");
}

#[test]
fn rule_failure_a_box_conditional_tests_the_register_1() {
    // Each test is false for the other kinds: an \hbox is not a \vbox and a
    // filled register is not void.
    let it = run(
        "\\setbox0=\\hbox{A}\\setbox1=\\vbox{A}\\message{[\\ifvbox0 y\\else n\\fi][\\ifhbox1 y\\else n\\fi]}",
    );
    assert_eq!(it.transcript(), "[n][n]");
}

// ----------------------------------------------------------------
// rule-success.UnexpandedKeepsItsTokens
// ----------------------------------------------------------------

#[test]
fn rule_success_unexpanded_keeps_its_tokens() {
    // \edef stores the tokens as they stand; the document expands them.
    let it = run(r"\def\a{AAA}\edef\x{\unexpanded{\a}}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->\\a ]");
    // The same tokens in the document expand, because there they go back into
    // the input instead of being spliced into a definition.
    let it = run(r"\def\a{AAA}\message{[\unexpanded{\a}]}");
    assert_eq!(it.transcript(), "[\\a ]");
}

// ----------------------------------------------------------------
// rule-success.TheTokensOfTheAreNotExpanded
// ----------------------------------------------------------------

#[test]
fn rule_success_the_tokens_of_the_are_not_expanded() {
    // \the\toks0 prints the register's tokens into the body; they are not
    // expanded again on the way in (tex.web:9399).
    let it = run(r"\def\a{AAA}\toks0={\a}\edef\x{\the\toks0}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->\\a ]");
}

// ----------------------------------------------------------------
// rule-success.AProtectedMacroIsNotExpandedInADefinition
// ----------------------------------------------------------------

#[test]
fn rule_success_a_protected_macro_is_not_expanded_in_a_definition() {
    // \protected keeps the macro out of another definition but not out of the
    // document: macro_call runs it, expand does not (etex.ch:2754).
    let it = run(r"\def\a{AAA}\protected\def\p{PP}\edef\x{\p\a}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->\\p AAA]");
    // A message is expanded the same way, so the name is printed, not PP.
    let it = run(r"\protected\def\p{PP}\message{[\p]}");
    assert_eq!(it.transcript(), "[\\p ]");
    // In the document the macro runs: macro_call expands it.
    let it = run(r"\protected\def\p{PP}\p");
    assert_eq!(text(&it).trim_end(), "PP");
    // \show says so, with the prefix before `macro:` (etex.ch:3053).
    let it = run(r"\protected\def\p{PP}\show\p");
    assert!(
        it.transcript().contains("\\protected macro:"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_failure_unexpanded_keeps_its_tokens_1() {
    // Without it the body is the expansion: the same tokens, one step further.
    let it = run(r"\def\a{AAA}\edef\x{\a}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->AAA]");
}

#[test]
fn rule_failure_the_tokens_of_the_are_not_expanded_1() {
    // A body that does not use \the is expanded as usual.
    let it = run(r"\def\a{AAA}\toks0={\a}\edef\x{\a}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->AAA]");
}

#[test]
fn rule_failure_a_protected_macro_is_not_expanded_in_a_definition_1() {
    // Without \protected the macro is expanded into the body.
    let it = run(r"\def\p{PP}\edef\x{\p}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->PP]");
}

/// \detokenize (etex.ch:3682): the text as characters, verified against
/// `etex` -- `[\a ]`, `[a b]`, `[\a ##1$]`, `[macro:->\a ]`, `[]`.
#[test]
fn detokenize_prints_the_tokens_as_characters() {
    let it = run(r"\def\a{x}\message{[\detokenize{\a}]}");
    assert_eq!(it.transcript(), "[\\a ]");
    let it = run(r"\message{[\detokenize{a b}]}");
    assert_eq!(it.transcript(), "[a b]");
    // A parameter character is doubled, as the printer shows it.
    let it = run(r"\message{[\detokenize{\a#1$}]}");
    assert_eq!(it.transcript(), "[\\a ##1$]");
    // In a definition the characters are spliced like \the's tokens.
    let it = run(r"\def\a{x}\edef\x{\detokenize{\a}}\message{[\meaning\x]}");
    assert_eq!(it.transcript(), "[macro:->\\a ]");
    let it = run(r"\message{[\detokenize{}]}");
    assert_eq!(it.transcript(), "[]");
}

#[test]
fn expandafter_expands_its_second_token_once() {
    // One step, not to exhaustion: \csname becomes the name, and \ifx then
    // compares the name.  Expanding the name as well would compare its
    // meaning instead, which is the idiom expl3 uses to ask whether a
    // primitive exists (pdftex: `\expandafter\ifx\csname x\endcsname\relax`).
    let it = run(r"\expandafter\ifx\csname relax\endcsname\relax T\else F\fi");
    assert_eq!(text(&it).trim(), "T");
    let it = run(r"\def\x{q}\expandafter\ifx\csname x\endcsname\relax T\else F\fi");
    assert_eq!(text(&it).trim(), "F");
}

// ----------------------------------------------------------------
// rule.AConditionalKeepsItsPlace
// ----------------------------------------------------------------

#[test]
fn rule_success_a_conditional_keeps_its_place() {
    // \ifnum expands its operands, and \a begins a conditional that is still
    // open when the scan ends.  The comparison is true, so the branch runs;
    // the \else met next belongs to the inner \iftrue, so the \fi closes
    // that one and \ifnum is left open.  pdftex 1.40.28 prints "y" and
    // "(\end occurred when \ifnum on line 2 was incomplete)".
    let it = run(r"\def\a{\iftrue}\ifnum\a1=1 y\else n\fi ");
    assert_eq!(text(&it).trim(), "y");
    assert_eq!(it.conditional_depth(), 1);
    assert!(it.diagnostics().is_empty());
}

#[test]
fn rule_failure_a_conditional_keeps_its_place_1() {
    // A false comparison: the skip looks for the \fi of \ifnum, so the
    // \else branch is not taken and the \iftrue ... \fi after it is skipped
    // whole.  pdftex 1.40.28 stops with "Incomplete \ifnum; all text was
    // ignored after line 2", the same place the skip runs out of input.
    let it = run(r"\def\a{\iftrue}\ifnum\a1=2 y\else n\fi \iftrue t\fi ");
    assert_eq!(text(&it).trim(), "");
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| d.kind == DiagnosticKind::UnbalancedConditional));
}

#[test]
fn nested_conditionals_in_an_operand_scan_stay_balanced() {
    // The shape of expl3's \__cs_generate_variant_loop_base:N: the second
    // operand of \if expands to nine nested conditionals, each with its own
    // \else: and \fi:.  A \fi met while skipping belongs to the innermost
    // conditional, not to the one being skipped, so the skip has to pop one
    // entry per \fi.  pdftex 1.40.28 prints "Tnn Fvn FNn Fxn Tnn DONE" and
    // reports no error.
    let it = run(concat!(
        r"\def\scan_stop:{\relax}",
        r"\def\base#1{\if c#1N\else\if o#1n\else\if V#1n\else\if v#1n\else",
        r"\if f#1n\else\if e#1n\else\if x#1n\else\if n#1n\else\if N#1N\else",
        r"\scan_stop:\fi\fi\fi\fi\fi\fi\fi\fi\fi}",
        r"\def\t#1#2{\if#1\base{#2}\message{T#1#2}\else\message{F#1#2}\fi}",
        r"\t nn\t vn\t Nn\t xn\t nn\message{DONE}",
    ));
    assert_eq!(it.transcript(), "Tnn Fvn FNn Fxn Tnn DONE");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

// ----------------------------------------------------------------
// rule-success.IgnorespacesSkipsSpaceTokens
// ----------------------------------------------------------------

#[test]
fn rule_success_ignorespaces_skips_space_tokens() {
    // `repeat get_x_token until cur_cmd<>spacer` (tex.web:20384): the spaces
    // after the command are consumed, and a macro that expands to one is
    // expanded as the look goes.
    let it = run(r"a\ignorespaces   b");
    assert_eq!(text(&it).trim_end(), "ab");
    let it = run(r"\def\s{ }\ignorespaces\s x");
    assert_eq!(text(&it).trim_end(), "x");
}

// ----------------------------------------------------------------
// rule-success.JobnameIsTheNameOfTheRun
// ----------------------------------------------------------------

#[test]
fn rule_success_jobname_is_the_name_of_the_run() {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.set_jobname("trip");
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\message{[\\jobname]}".to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "[trip]");
    // TeX's fallback when the host never named the run (tex.web:10319).
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new(
        "test",
        b"\\message{[\\jobname]}".to_vec(),
    )));
    it.run();
    assert_eq!(it.transcript(), "[texput]");
}

// ----------------------------------------------------------------
// rule-success.UnskipRemovesTheTailGlue
// ----------------------------------------------------------------

#[test]
fn rule_success_unskip_removes_the_tail_glue() {
    // `\hskip3pt` leaves one node, `\unskip` takes it away again, and
    // `\lastskip` reads the new tail, which is not glue (tex.web:21250).
    let it = run(r"\setbox0=\hbox{\hskip3pt\unskip\message{[\the\lastskip]}}");
    let box0 = it.expander().eqtb().box_register(0).expect("box 0");
    let Node::HList(h) = box0 else {
        panic!("box 0 should be an hbox, got {box0:?}");
    };
    assert!(h.list.is_empty(), "the glue should be gone: {:?}", h.list);
    assert_eq!(it.transcript(), "[0.0pt]");

    let it = run(r"\setbox0=\hbox{\hskip3pt}");
    let box0 = it.expander().eqtb().box_register(0).expect("box 0");
    let Node::HList(h) = box0 else {
        panic!("box 0 should be an hbox, got {box0:?}");
    };
    assert_eq!(h.list.len(), 1, "the glue is there before \\unskip");
}

#[test]
fn a_group_restores_the_outer_definition() {
    // A plain interpreter starts with the definitions of plain.tex that the
    // engine runs, so the count is measured against that.
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    let before = it.expander().eqtb().live_macro_count();
    let src = r"\def\a{one}{\def\a{two}\message{\a}}\message{\a}";
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    assert_eq!(it.transcript(), "two one");
    assert_eq!(it.expander().eqtb().live_macro_count(), before + 1);
}

// ----------------------------------------------------------------
// rule-success.LastPenaltyIsTheTailsPenalty
// rule-success.AnItalicCorrectionFollowsItsCharacter
// rule-success.CurrentGroupTypeNamesTheOpenGroup
// ----------------------------------------------------------------

#[test]
fn rule_success_last_penalty_is_the_tails_penalty() {
    // \lastpenalty is the value of the tail penalty node, and zero for any
    // other tail (tex.web:8543).
    let it = run(r"\setbox0=\hbox{\penalty5\showthe\lastpenalty}");
    assert_eq!(it.transcript(), "> 5.\n");
    let it = run(r"\setbox0=\hbox{\kern2pt\showthe\lastpenalty}");
    assert_eq!(it.transcript(), "> 0.\n");
}

/// Run a document with the TFM directory next to trip.tex, which holds the
/// fonts the trip tests need (cmti10 among them).
fn run_with_trip_fonts(src: &str) -> Option<Interpreter> {
    let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/web2c/tests");
    if !fonts.exists() {
        eprintln!("skipping: refs/ is not checked out");
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.set_font_source(Box::new(DirFonts(fonts.clone())));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

#[test]
fn rule_success_an_italic_correction_follows_its_character() {
    // `\/` is the italic correction of the character just set, which is the
    // kern a slanted font wants between it and the next glyph
    // (tex.web:13474).  cmti10 gives 'a' a non-zero correction.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/web2c/tests/cmti10.tfm");
    let Some(it) = run_with_trip_fonts(r"\font\i=cmti10 \setbox0=\hbox{\i a\/}") else {
        return;
    };
    let tfm = prelum_font_tfm::Tfm::parse(&std::fs::read(&path).expect("cmti10.tfm"))
        .expect("cmti10 parses");
    let italic = tfm
        .char_info(u16::from(b'a'))
        .expect("cmti10 has an a")
        .italic;
    assert!(
        italic > 0,
        "the test needs a font with an italic correction"
    );
    let box0 = it.expander().eqtb().box_register(0).expect("box 0");
    let Node::HList(h) = box0 else {
        panic!("box 0 should be an hbox, got {box0:?}");
    };
    assert_eq!(
        h.list.last(),
        Some(&Node::Kern(italic)),
        "the correction follows the glyph: {:?}",
        h.list
    );
    // TeX appends the kern even when the correction is zero: \@@italiccorr
    // in the equation tag form puts one after an upright digit.
    let Some(it) = run_with_trip_fonts(r"\font\r=cmr10 \setbox0=\hbox{\r a\/}") else {
        return;
    };
    let box0 = it.expander().eqtb().box_register(0).expect("box 0");
    let Node::HList(h) = box0 else {
        panic!("box 0 should be an hbox, got {box0:?}");
    };
    assert_eq!(h.list.last(), Some(&Node::Kern(0)), "{:?}", h.list);
}

#[test]
fn rule_success_current_group_type_names_the_open_group() {
    // e-TeX numbers the group a simple `{` opens as 1 and the bottom level
    // as 0 (etex.ch:4745).
    let it = run(r"{\showthe\currentgrouptype}");
    assert_eq!(it.transcript(), "> 1.\n");
    let it = run(r"\showthe\currentgrouptype");
    assert_eq!(it.transcript(), "> 0.\n");
}

// ----------------------------------------------------------------
// Scantokens
// ----------------------------------------------------------------

#[test]
fn rule_success_scantokens_reads_the_text_again() {
    // The balanced text is rendered to characters and read back as a file of
    // its own (etex.ch:4599), so what is inside it is expanded when the text
    // is read, not when the argument is scanned.
    let it = run(
        "\\catcode`\\@=11 \\def\\b{@} \\catcode`\\@=12 \
         \\scantokens{\\message{[\\b]}}\
         \\message{[\\b]}",
    );
    assert!(it.transcript().contains("[@]"), "{}", it.transcript());
}

#[test]
fn an_undefined_macro_expanded_in_an_edef_is_reported_and_dropped() {
    // expand() complains and destroys the token (tex.web:7693, 7723), so
    // the edef body does not keep the undefined name.
    let it = run(r"\edef\x{\A}\show\x");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, DiagnosticKind::UndefinedControlSequence { .. })),
        "{:?}",
        it.diagnostics()
    );
    assert!(
        it.transcript().contains("> \\x=macro:\n->."),
        "{}",
        it.transcript()
    );
}

#[test]
fn a_packed_hbox_reports_underfull_and_overfull_boxes() {
    let it = run(r"\setbox0=\hbox to 10pt{\hskip 0pt plus 1pt}");
    assert!(
        it.transcript()
            .contains("Underfull \\hbox (badness 10000) detected at line 1"),
        "{}",
        it.transcript()
    );
    let it = run(r"\setbox0=\hbox to 1pt{\kern 10pt}");
    assert!(
        it.transcript()
            .contains("Overfull \\hbox (9.0pt too wide) detected at line 1"),
        "{}",
        it.transcript()
    );
}

#[test]
fn badness_reads_the_last_packed_box_badness() {
    // hpack/vpackage set TeX's last_badness even when no warning is printed
    // (tex.web:13065, 13258); multicol's balancing loop reads it.
    let it = run(
        r"\setbox0=\vbox to 10pt{\hbox{A}\vskip 20pt}\message{[o\the\badness]}",
    );
    assert!(it.transcript().contains("[o1000000]"), "{}", it.transcript());
    let it = run(
        r"\setbox0=\vbox to 20pt{\hbox{A}\vskip 0pt plus 1pt}\message{[u\the\badness]}",
    );
    assert!(it.transcript().contains("[u10000]"), "{}", it.transcript());
    let it = run(r"\setbox0=\vbox{\hbox{A}}\message{[n\the\badness]}");
    assert!(it.transcript().contains("[n0]"), "{}", it.transcript());
}

#[test]
fn a_packed_vbox_reports_underfull_boxes() {
    let it = run(r"\setbox0=\vbox to 10pt{\vskip 0pt plus 1pt}");
    assert!(
        it.transcript()
            .contains("Underfull \\vbox (badness 10000) detected at line 1"),
        "{}",
        it.transcript()
    );
}

#[test]
fn rule_failure_scantokens_reads_the_text_again_1() {
    // A definition made inside the text is in force afterwards: the text
    // really was read, not just scanned and discarded.
    let it = run("\\scantokens{\\def\\c{C}}\\message{[\\c]}");
    assert!(
        it.transcript().contains("[C]"),
        "{}",
        it.transcript()
    );
}

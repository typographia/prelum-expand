//! The test matrix `allium plan spec/expand.allium` derives.
//!
//! Every obligation id appears in a test name: `rule-success.X` is
//! `rule_success_x`, `rule-failure.X.1` is `rule_failure_x_1`.
//!
//! The driver below is not an interpreter: it executes the seven primitives the
//! expander needs to be testable and prints everything else.  The real
//! interpreter (M2) will dispatch on the same tokens.

use prelum_expand::{DefKind, DiagnosticKind, Expander, Meaning};
use prelum_input::{BytesSource, Catcode, CatcodeTable, Token};

/// A space token, rendered as U+2423 so that it shows up in a diff.
const SP: &str = "\u{2423}";

struct Run {
    out: Vec<String>,
    diags: Vec<DiagnosticKind>,
    ex: Expander,
}

fn run(src: &str) -> Run {
    let mut ex = Expander::new(CatcodeTable::plain());
    ex.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    let mut out = Vec::new();
    while let Some(token) = ex.next_expanded() {
        if let Token::Cs(cs) = token {
            let name = ex.lexer().interner().name(cs).to_vec();
            match name.as_slice() {
                b"def" => {
                    ex.define(DefKind::Def);
                    continue;
                }
                b"gdef" => {
                    ex.define(DefKind::Gdef);
                    continue;
                }
                b"xdef" => {
                    ex.define(DefKind::Xdef);
                    continue;
                }
                b"edef" => {
                    ex.define(DefKind::Edef);
                    continue;
                }
                b"let" => {
                    ex.let_();
                    continue;
                }
                b"global" => {
                    ex.set_global(true);
                    continue;
                }
                b"long" => {
                    ex.set_long(true);
                    continue;
                }
                b"outer" => {
                    ex.set_outer(true);
                    continue;
                }
                b"begingroup" => {
                    ex.begin_group();
                    continue;
                }
                b"endgroup" => {
                    ex.end_group();
                    continue;
                }
                _ => {}
            }
        }
        out.push(render(&ex, token));
    }
    let diags = ex.take_diagnostics().into_iter().map(|d| d.kind).collect();
    Run { out, diags, ex }
}

fn render(ex: &Expander, token: Token) -> String {
    match token {
        Token::Char(' ', _) => SP.to_string(),
        Token::Char(c, _) => c.to_string(),
        Token::Cs(cs) => format!(
            "\\{}",
            String::from_utf8_lossy(ex.lexer().interner().name(cs))
        ),
        Token::Param(n) => format!("#{n}"),
        Token::DontExpand => String::from("\\notexpanded:"),
    }
}

// ----------------------------------------------------------------
// enum-comparable.MeaningKind
// ----------------------------------------------------------------

#[test]
fn enum_comparable_meaning_kind() {
    assert_eq!(Meaning::Undefined, Meaning::Undefined);
    assert_ne!(Meaning::Undefined, Meaning::Relax);
    assert_ne!(Meaning::Relax, Meaning::Undefined);

    let r = run("\\relax");
    assert_eq!(r.out, ["\\relax"]);
    let r = run("\\nosuchmacro");
    assert!(r.out.is_empty());
    assert!(
        r.diags
            .iter()
            .any(|d| matches!(d, DiagnosticKind::UndefinedControlSequence { .. }))
    );
}

// ----------------------------------------------------------------
// value-equality.Macro
// ----------------------------------------------------------------

#[test]
fn value_equality_macro() {
    let a = run("\\def\\a#1{x}\\def\\b#1{x}");
    let b = run("\\def\\a#1{x}\\def\\b#1{x}");
    let c = run("\\def\\a#1{y}\\def\\b#1{x}");
    let a0 = &a.ex.eqtb().macros()[0];
    let a1 = &a.ex.eqtb().macros()[1];
    let b0 = &b.ex.eqtb().macros()[0];
    let c0 = &c.ex.eqtb().macros()[0];
    assert_eq!(a0, a0, "reflexive");
    // A span is part of the value (spec §6.3 rule 5): the same text defined at
    // two offsets is two different values, because the diagnostics differ.
    assert_ne!(a0, a1);
    assert_eq!(a0.param_text, a1.param_text);
    assert_eq!(a0.body.len(), b0.body.len());
    assert_ne!(a0, c0, "the bodies differ");
}

// ----------------------------------------------------------------
// entity-fields.Macro
// ----------------------------------------------------------------

#[test]
fn entity_fields_macro() {
    let r = run("\\def\\a#1#2{<#1|#2>}\\def\\b{x}");
    let macros = r.ex.eqtb().macros();
    let a = &macros[0];
    assert_eq!(a.parameter_count(), 2);
    assert_eq!(a.body.len(), 5, "< #1 | #2 >");
    let b = &macros[1];
    assert_eq!(b.parameter_count(), 0);
    assert_eq!(b.body.len(), 1);
}

// ----------------------------------------------------------------
// invariant.Eqtb.SaveDepthIsNotNegative
// ----------------------------------------------------------------

#[test]
fn invariant_eqtb_save_depth_is_not_negative() {
    let mut r = run("\\def\\a{x}");
    assert_eq!(r.ex.eqtb().depth(), 0);
    // A top-level definition is not saved: `eq_define` saves only when
    // `cur_level>level_one` (tex.web:5995), and there is no group to end.
    assert_eq!(r.ex.eqtb().save_depth(), 0);
    let before = r.ex.eqtb().save_depth();

    let cs = r.ex.lexer_mut().interner_mut().intern_multi(b"c");
    r.ex.begin_group();
    r.ex.eqtb_mut().set(cs, Meaning::Relax, false);
    assert_eq!(r.ex.eqtb().save_depth(), before + 1);
    assert!(r.ex.end_group().is_some());
    assert_eq!(r.ex.eqtb().save_depth(), before);
    assert!(
        r.ex.end_group().is_none(),
        "closing a group that was not opened"
    );
    assert_eq!(r.ex.eqtb().depth(), 0);
}

// ----------------------------------------------------------------
// entity-fields.Eqtb
// ----------------------------------------------------------------

#[test]
fn entity_fields_eqtb() {
    let mut r = run("\\def\\a{x}\\def\\b{y}");
    assert_eq!(r.ex.eqtb().macro_count(), 2);
    assert_eq!(r.ex.eqtb().depth(), 0);
    assert_eq!(r.ex.eqtb().macros().len(), 2);

    let cs = r.ex.lexer_mut().interner_mut().intern_multi(b"c");
    r.ex.begin_group();
    assert_eq!(r.ex.eqtb().depth(), 1);
    r.ex.eqtb_mut().set(cs, Meaning::Relax, false);
    assert_eq!(r.ex.eqtb().get(cs), Meaning::Relax);
    assert!(r.ex.eqtb().save_depth() >= 1);
    assert!(r.ex.end_group().is_some());
    assert_eq!(r.ex.eqtb().depth(), 0);
    assert_eq!(r.ex.eqtb().get(cs), Meaning::Undefined);
}

// ----------------------------------------------------------------
// rule-success.MacroCallExpands / rule-failure.MacroCallExpands.1
// ----------------------------------------------------------------

#[test]
fn rule_success_macro_call_expands() {
    assert_eq!(run("\\def\\a{x}\\a").out, ["x"]);
    // The body is read before the rest of the line, so the order is the order
    // of the calls.
    assert_eq!(run("\\def\\a{1}\\def\\b{2}\\a\\b").out, ["1", "2"]);
}

#[test]
fn rule_failure_macro_call_expands_1() {
    // A control sequence that is not a macro is returned unchanged.
    assert_eq!(run("\\def\\a{x}\\relax").out, ["\\relax"]);
    // An undefined one is what `expand` complains about and drops
    // (tex.web:7693).
    let r = run("\\def\\a{x}\\b");
    assert!(r.out.is_empty());
    assert!(
        r.diags
            .iter()
            .any(|d| matches!(d, DiagnosticKind::UndefinedControlSequence { .. }))
    );
}

// ----------------------------------------------------------------
// rule-success.ParametersAreSubstituted
// rule-failure.ParametersAreSubstituted.1
// ----------------------------------------------------------------

#[test]
fn rule_success_parameters_are_substituted() {
    assert_eq!(run("\\def\\a#1{<#1>}\\a{xy}").out, ["<", "x", "y", ">", SP]);
    assert_eq!(run("\\def\\a#1{#1#1}\\a z").out, ["z", "z", SP]);
    assert_eq!(
        run("\\def\\a#1#2{#2#1}\\a xy").out,
        ["y", "x", SP],
        "parameters are substituted in body order, not argument order"
    );
}

#[test]
fn rule_failure_parameters_are_substituted_1() {
    // A macro with no parameters copies its body unchanged.
    assert_eq!(run("\\def\\a{xy}\\a").out, ["x", "y"]);
}

// ----------------------------------------------------------------
// rule-success.UndelimitedArgumentIsOneTokenOrAGroup
// rule-failure.UndelimitedArgumentIsOneTokenOrAGroup.1
// ----------------------------------------------------------------

#[test]
fn rule_success_undelimited_argument_is_one_token_or_group() {
    // One token.
    assert_eq!(run("\\def\\a#1{[#1]}\\a xy").out, ["[", "x", "]", "y", SP]);
    // One group, braces stripped.
    assert_eq!(run("\\def\\a#1{[#1]}\\a{xy}").out, ["[", "x", "y", "]", SP]);
    // Leading spaces are skipped before the argument.
    assert_eq!(run("\\def\\a#1{[#1]}\\a   z").out, ["[", "z", "]", SP]);
}

#[test]
fn rule_failure_undelimited_argument_is_one_token_or_group_1() {
    // A delimited parameter takes everything up to its delimiter instead.
    assert_eq!(
        run("\\def\\a#1.{[#1]}\\a xy.").out,
        ["[", "x", "y", "]", SP]
    );
}

// ----------------------------------------------------------------
// rule-success.DelimitedArgumentStopsAtTheDelimiter
// rule-failure.DelimitedArgumentStopsAtTheDelimiter.1
// ----------------------------------------------------------------

#[test]
fn rule_success_delimited_argument_stops_at_the_delimiter() {
    assert_eq!(
        run("\\def\\a#1,#2.{#1/#2}\\a 1,2.").out,
        ["1", "/", "2", SP]
    );
    // A group argument keeps its braces out of the argument, and the delimiter
    // follows immediately.
    assert_eq!(
        run("\\def\\a#1.{<#1>}\\a{xy}.").out,
        ["<", "x", "y", ">", SP]
    );
}

// ----------------------------------------------------------------
// rule-success.DelimitedParameterTakesAWholeGroup
// rule-failure.DelimitedParameterTakesAWholeGroup.1
// ----------------------------------------------------------------

#[test]
fn rule_success_delimited_parameter_takes_a_whole_group() {
    // A brace that is not part of the delimiter contributes its whole group
    // and the scan goes on looking for the delimiter (tex.web:8060).  The
    // braces stay, because the parameter is more than one group
    // (tex.web:8162) -- pdftex prints \detokenize{#1} as {xy}z here.
    assert_eq!(
        run("\\def\\a#1.{[#1]}\\a{xy}z.").out,
        ["[", "{", "x", "y", "}", "z", "]", SP]
    );
}

#[test]
fn rule_failure_delimited_parameter_takes_a_whole_group_1() {
    // The group is the whole parameter, so it is one group and nothing else
    // and loses its braces (tex.web:8162): the parameter is xy, not {xy}.
    assert_eq!(
        run("\\def\\a#1.{[#1]}\\a{xy}.").out,
        ["[", "x", "y", "]", SP]
    );
}

#[test]
fn rule_failure_delimited_argument_stops_at_the_delimiter_1() {
    // Without a delimiter the parameter takes one token, and the rest is left
    // on the input.
    assert_eq!(
        run("\\def\\a#1{[#1]}\\a x,y").out,
        ["[", "x", "]", ",", "y", SP]
    );
}

// ----------------------------------------------------------------
// rule-success.OnlyALoneGroupLosesItsBraces
// rule-failure.OnlyALoneGroupLosesItsBraces.1
// ----------------------------------------------------------------

#[test]
fn rule_success_only_a_lone_group_loses_its_braces() {
    // The group ends the parameter but `x` is in front of it, so it is not
    // the whole parameter and the braces stay (tex.web:8162).  pdftex prints
    // `<x{y}>` here; dropping the first token because the last one is a brace
    // would print `<y>` and leave the argument a token short.
    assert_eq!(
        run("\\def\\a#1.{<#1>}\\a x{y}.").out,
        ["<", "x", "{", "y", "}", ">", SP]
    );
}

#[test]
fn rule_failure_only_a_lone_group_loses_its_braces_1() {
    // The group is the whole parameter, so it is one group and nothing else
    // and loses its braces: pdftex prints `<y>`.
    assert_eq!(run("\\def\\a#1.{<#1>}\\a {y}.").out, ["<", "y", ">", SP]);
}

// ----------------------------------------------------------------
// rule-success.DelimiterMatchBacktracks
// rule-failure.DelimiterMatchBacktracks.1
// ----------------------------------------------------------------

#[test]
fn rule_success_delimiter_match_backtracks() {
    // The delimiter is aab and the input aaab: the third token breaks the
    // match, so the first a goes to the argument and the match resumes on the
    // remaining aa (tex.web:8109).
    assert_eq!(run("\\def\\a#1aab{[#1]}\\a aaab").out, ["[", "a", "]", SP]);
}

#[test]
fn rule_failure_delimiter_match_backtracks_1() {
    // The same delimiter, met without a break, is consumed whole: the argument
    // is empty.
    assert_eq!(run("\\def\\a#1aab{[#1]}\\a aab").out, ["[", "]", SP]);
}

// ----------------------------------------------------------------
// rule-success.DoubleHashIsALiteralHash
// rule-failure.DoubleHashIsALiteralHash.1
// ----------------------------------------------------------------

#[test]
fn rule_success_double_hash_is_literal_hash() {
    assert_eq!(run("\\def\\a{##}\\a").out, ["#"]);
    assert_eq!(run("\\def\\a#1{#1##}\\a z").out, ["z", "#", SP]);
}

#[test]
fn rule_failure_double_hash_is_literal_hash_1() {
    // A single `#` in an argument is just a character.
    assert_eq!(run("\\def\\a#1{#1}\\a{#}").out, ["#", SP]);
}

// ----------------------------------------------------------------
// rule-success.HashBraceEndsTheParameterText
// rule-failure.HashBraceEndsTheParameterText.1
// ----------------------------------------------------------------

#[test]
fn rule_success_hash_brace_ends_the_parameter_text() {
    // The brace after the hash joins the parameter text, so it is part of the
    // delimiter and the body ends with the same brace: the call has to spell
    // 01001{ and gets back a brace of its own (tex.web:9338).
    assert_eq!(
        run("\\def\\b#101001#{[#1]}\\b001001{Y}").out,
        ["[", "0", "]", "{", "Y", "}", SP]
    );
}

#[test]
fn rule_failure_hash_brace_ends_the_parameter_text_1() {
    // Without the brace the hash is an ordinary parameter number: one token is
    // taken and no brace is added to the body.
    assert_eq!(run("\\def\\b#1{[#1]}\\b0").out, ["[", "0", "]", SP]);
}

// ----------------------------------------------------------------
// rule-success.EdefExpandsItsBody / rule-failure.EdefExpandsItsBody.1
// ----------------------------------------------------------------

#[test]
fn rule_success_edef_expands_its_body() {
    // \edef stores the expansion, so redefining \a afterwards changes nothing.
    assert_eq!(run("\\def\\a{x}\\edef\\b{\\a}\\def\\a{y}\\b").out, ["x"]);
}

#[test]
fn rule_failure_edef_expands_its_body_1() {
    // \def stores the call, so the later definition of \a is what \b sees.
    assert_eq!(run("\\def\\a{x}\\def\\b{\\a}\\def\\a{y}\\b").out, ["y"]);
}

// ----------------------------------------------------------------
// rule-success.DefinitionIsLocalToItsGroup
// rule-failure.DefinitionIsLocalToItsGroup.1
// ----------------------------------------------------------------

#[test]
fn rule_success_definition_is_local_to_its_group() {
    let r = run("\\begingroup\\def\\a{x}\\endgroup\\a");
    assert!(
        r.out.is_empty(),
        "the definition is gone, so the control sequence reports undefined"
    );
    assert!(
        r.diags
            .iter()
            .any(|d| matches!(d, DiagnosticKind::UndefinedControlSequence { .. }))
    );
}

#[test]
fn rule_failure_definition_is_local_to_its_group_1() {
    // Outside a group there is nothing to restore.
    assert_eq!(run("\\def\\a{x}\\a").out, ["x"]);
}

// ----------------------------------------------------------------
// rule-success.ARedefinitionAtTheSameLevelReplacesTheMeaning
// rule-failure.ARedefinitionAtTheSameLevelReplacesTheMeaning.1
// ----------------------------------------------------------------

#[test]
fn rule_success_a_redefinition_at_the_same_level_replaces_the_meaning() {
    // `eq_define` saves only when the level differs (tex.web:5994), so the
    // second `\def` destroys the first body instead of leaving it on the save
    // stack.  Without this a format load keeps every definition it ever made.
    let r = run("\\def\\a{one}\\def\\a{two}");
    assert_eq!(r.ex.eqtb().live_macro_count(), 1);
}

#[test]
fn rule_failure_a_redefinition_at_the_same_level_replaces_the_meaning_1() {
    // In a group the levels differ, so the outer body survives on the save
    // stack and comes back at `\endgroup`.
    let r = run("\\def\\a{one}\\begingroup\\def\\a{two}\\endgroup\\a");
    assert_eq!(r.out.concat(), "one");
    assert_eq!(r.ex.eqtb().live_macro_count(), 1);
}

// ----------------------------------------------------------------
// rule-success.ALetSharesTheMacroBody
// rule-failure.ALetSharesTheMacroBody.1
// ----------------------------------------------------------------

#[test]
fn rule_success_a_let_shares_the_macro_body() {
    // `\let\b\a` makes both names hold one body (tex.web:6017 adds a
    // reference), so redefining \a must not free what \b still uses.
    let r = run("\\def\\a{one}\\let\\b\\a\\def\\a{two}\\b");
    assert_eq!(r.out.concat(), "one");
    assert_eq!(r.ex.eqtb().live_macro_count(), 2);
}

#[test]
fn rule_failure_a_let_shares_the_macro_body_1() {
    // A `\let` of something that is not a macro adds no reference.
    let r = run("\\let\\b\\relax");
    assert_eq!(r.ex.eqtb().live_macro_count(), 0);
}

// ----------------------------------------------------------------
// rule-success.GlobalDefinitionSurvivesTheGroup
// rule-success.GlobalDefinitionSurvivesTheGroup.2
// rule-success.GlobalDefinitionSurvivesTheGroup.3
// rule-failure.GlobalDefinitionSurvivesTheGroup.1
// ----------------------------------------------------------------

#[test]
fn rule_success_global_definition_survives_the_group() {
    assert_eq!(
        run("\\begingroup\\global\\def\\a{x}\\endgroup\\a").out,
        ["x"]
    );
}

#[test]
fn rule_success_global_definition_survives_the_group_2() {
    // A local definition made first leaves a save-stack entry behind, and the
    // global one must still win: `@<Store \(s)|save_stack[save_ptr]| in
    // |eqtb[p]|@>` (tex.web:6070) keeps a value whose level is `level_one`
    // instead of restoring the saved one.  pdftex prints `x`.
    assert_eq!(
        run("\\def\\a{o}\\begingroup\\def\\a{y}\\global\\def\\a{x}\\endgroup\\a").out,
        ["x"]
    );
}

#[test]
fn rule_success_global_definition_survives_the_group_3() {
    // The same rule seen through `\csname`: it saved the name as undefined
    // before the `\gdef` defined it, and that save must not undo the
    // definition when the group closes.
    assert_eq!(
        run("\\begingroup\\expandafter\\gdef\\csname zzq\\endcsname{q}\\endgroup\\zzq").out,
        ["q"]
    );
}

#[test]
fn rule_success_global_definition_survives_the_group_4() {
    // The save belongs to an *outer* group and the definition is made in an
    // inner one.  A global assignment sets the entry's level to `level_one`
    // whatever the group depth, so neither `\endgroup` restores anything
    // (tex.web:6078).  pdftex prints `q`; voiding only the entries of the
    // innermost group left the outer save in place and restored `undefined`,
    // which is how expl3's `\msg_error:nne` disappeared half-way through
    // `latex.ltx`.
    assert_eq!(
        run("\\begingroup\\csname zzr\\endcsname\\begingroup\\global\\def\\zzr{q}\\endgroup\\endgroup\\zzr")
            .out,
        // The first `\csname` puts the (then undefined) name on the output.
        ["\\zzr", "q"]
    );
}

#[test]
fn rule_failure_global_definition_survives_the_group_1() {
    // The same definition without `\global` does not survive: the name is
    // undefined again, so `expand` reports and drops it.
    let r = run("\\begingroup\\def\\a{x}\\endgroup\\a");
    assert!(r.out.is_empty());
    assert!(
        r.diags
            .iter()
            .any(|d| matches!(d, DiagnosticKind::UndefinedControlSequence { .. }))
    );
}

// ----------------------------------------------------------------
// rule-success.EndGroupRestoresTheSavedMeaning
// rule-failure.EndGroupRestoresTheSavedMeaning.1
// ----------------------------------------------------------------

#[test]
fn rule_success_end_group_restores_the_saved_meaning() {
    assert_eq!(
        run("\\def\\a{x}\\begingroup\\def\\a{y}\\endgroup\\a").out,
        ["x"]
    );
}

#[test]
fn rule_failure_end_group_restores_the_saved_meaning_1() {
    // Without a group the last definition wins.
    assert_eq!(run("\\def\\a{x}\\def\\a{y}\\a").out, ["y"]);
}

// ----------------------------------------------------------------
// rule-success.LetCopiesTheMeaning / rule-failure.LetCopiesTheMeaning.1
// ----------------------------------------------------------------

#[test]
fn rule_success_let_copies_the_meaning() {
    // Redefining the source afterwards does not change the copy.
    assert_eq!(run("\\def\\a{x}\\let\\b=\\a\\def\\a{y}\\b").out, ["x"]);
}

#[test]
fn rule_failure_let_copies_the_meaning_1() {
    // `\let` of an undefined control sequence leaves the target undefined.
    let mut r = run("\\let\\b=\\a");
    assert!(r.out.is_empty());
    let cs_b = r.ex.lexer_mut().interner_mut().intern_single(u32::from(b'b'));
    assert_eq!(r.ex.eqtb().get(cs_b), Meaning::Undefined);
}

// ----------------------------------------------------------------
// rule-success.LetOfUndefinedStaysUndefined
// rule-failure.LetOfUndefinedStaysUndefined.1
// ----------------------------------------------------------------

#[test]
fn rule_success_let_of_undefined_stays_undefined() {
    let mut r = run("\\let\\b=\\a");
    assert!(r.out.is_empty());
    let cs_b = r.ex.lexer_mut().interner_mut().intern_single(u32::from(b'b'));
    assert_eq!(r.ex.eqtb().get(cs_b), Meaning::Undefined);
}

#[test]
fn rule_success_let_skips_one_space_after_the_equals() {
    // The body of \body ends in a space and \sp supplies another, so the
    // operand is the second one: \a becomes a space, not the token after it.
    let mut r = run("\\def\\tmp{\\let\\a= }\\def\\two{ \\relax}\\expandafter\\tmp\\two");
    let cs_a = r.ex.lexer_mut().interner_mut().intern_single(u32::from(b'a'));
    assert_eq!(
        r.ex.eqtb().get(cs_a),
        Meaning::CharToken {
            ch: ' ',
            cat: Catcode::Space
        }
    );
}

#[test]
fn rule_failure_let_skips_one_space_after_the_equals_1() {
    // One space only: the operand is the token after it, so \a copies
    // \relax and the run goes on.
    let mut r = run("\\let\\a= \\relax");
    let cs_a = r.ex.lexer_mut().interner_mut().intern_single(u32::from(b'a'));
    assert_eq!(r.ex.eqtb().get(cs_a), Meaning::Relax);
}

#[test]
fn rule_failure_let_of_undefined_stays_undefined_1() {
    // `\relax` is defined, so `\let` of it gives a defined meaning.  The
    // token is still \b — copying a meaning does not rename it.
    let mut r = run("\\let\\b=\\relax\\b");
    assert_eq!(r.out, ["\\b"]);
    let cs_b = r.ex.lexer_mut().interner_mut().intern_single(u32::from(b'b'));
    assert_eq!(r.ex.eqtb().get(cs_b), Meaning::Relax);
}

// ----------------------------------------------------------------
// rule-success.CsnameNamesTheControlSequence
// rule-failure.CsnameNamesTheControlSequence.1
// ----------------------------------------------------------------

#[test]
fn rule_success_csname_names_the_control_sequence() {
    // A name of one character is the control symbol of that character, so
    // `\csname a\endcsname` is `\a` and expands to what `\a` was defined as
    // (tex.web:7783).
    assert_eq!(run("\\def\\a{x}\\csname a\\endcsname").out, ["x"]);
    // A longer name is hashed, and matches the definition either way.
    assert_eq!(run("\\def\\bb{y}\\csname bb\\endcsname").out, ["y"]);
    // `\endcsname` is a meaning and not a name, so an alias made with
    // `\let` ends the name too (tex.web:7862) — expl3 calls it `\cs_end:`.
    assert_eq!(
        run("\\def\\a{x}\\let\\endx\\endcsname\\csname a\\endx").out,
        ["x"]
    );
}

#[test]
fn rule_failure_csname_names_the_control_sequence_1() {
    // The name is the characters, not a prefix of them: `\csname aa\endcsname`
    // is `\aa`, which a definition of `\a` does not reach.
    assert_eq!(run("\\def\\a{x}\\csname aa\\endcsname").out, ["\\aa"]);
}

#[test]
fn rule_success_csname_expands_its_characters() {
    // The macro inside the braces contributes its expansion to the name.
    assert_eq!(run("\\def\\g{x}\\csname a\\g\\endcsname").out, ["\\ax"]);
}

#[test]
fn rule_failure_csname_expands_its_characters_1() {
    // The same letter written literally is a letter, not the macro.
    assert_eq!(run("\\def\\g{x}\\csname ag\\endcsname").out, ["\\ag"]);
}

// ----------------------------------------------------------------
// rule-success.CsnameDefinesRelaxWhenUndefined
// rule-failure.CsnameDefinesRelaxWhenUndefined.1
// rule-failure.CsnameDefinesRelaxWhenUndefined.2
// ----------------------------------------------------------------

#[test]
fn rule_success_csname_defines_relax_when_undefined() {
    let mut r = run("\\csname foo\\endcsname");
    let foo = r.ex.lexer_mut().interner_mut().intern_multi(b"foo");
    assert_eq!(r.ex.eqtb().get(foo), Meaning::Relax);
    assert_eq!(r.out, ["\\foo"]);
}

#[test]
fn rule_failure_csname_defines_relax_when_undefined_1() {
    // An already-defined name keeps its meaning.
    let r = run("\\def\\foo{x}\\csname foo\\endcsname");
    assert_eq!(r.out, ["x"]);
}

#[test]
fn rule_failure_csname_defines_relax_when_undefined_2() {
    // The `\relax` is a local assignment: `eq_define(cur_cs,relax,256)`
    // (tex.web:7754) is the local `eq_define`, and the `256` is the `equiv`
    // a `\relax` carries, not a global flag.  So a group takes the name away
    // again -- pdftex answers NO here, and `\meaning` says `undefined` --
    // which is why `\ifdefined` on a name a format never made is false.
    let mut r = run("\\begingroup\\csname foo\\endcsname\\endgroup");
    let foo = r.ex.lexer_mut().interner_mut().intern_multi(b"foo");
    assert_eq!(r.ex.eqtb().get(foo), Meaning::Undefined);
    assert_eq!(r.out, ["\\foo"]);
}

// ----------------------------------------------------------------
// rule-success.CsnameStopsAtAControlSequence
// rule-failure.CsnameStopsAtAControlSequence.1
// ----------------------------------------------------------------

#[test]
fn rule_success_csname_stops_at_a_control_sequence() {
    // The loop stops at the first control sequence, whether or not it is
    // \endcsname, and the token is read again (tex.web:7747): the name is
    // `aa`, then \relax, then the text `bb`, then "Extra \endcsname".
    let r = run("\\message{[\\csname aa\\relax bb\\endcsname]}");
    assert_eq!(
        r.out,
        [
            "\\message",
            "{",
            "[",
            "\\aa",
            "\\relax",
            "b",
            "b",
            "\\endcsname",
            "]",
            "}",
            SP
        ]
    );
    assert!(r.diags.contains(&DiagnosticKind::MissingEndCsname));
}

#[test]
fn rule_failure_csname_stops_at_a_control_sequence_1() {
    // A name that is only characters ends at \endcsname, and nothing is
    // reported: \csname ab\endcsname is \ab.
    let mut r = run("\\csname ab\\endcsname");
    let ab = r.ex.lexer_mut().interner_mut().intern_multi(b"ab");
    assert_eq!(r.out, ["\\ab"]);
    assert!(r.diags.is_empty());
    assert_eq!(r.ex.eqtb().get(ab), Meaning::Relax);
}

// ----------------------------------------------------------------
// rule-success.ExpandafterExpandsTheNextTokenFirst
// rule-failure.ExpandafterExpandsTheNextTokenFirst.1
// ----------------------------------------------------------------

#[test]
fn rule_success_expandafter_expands_the_next_token_first() {
    // \expandafter\a\b expands \b once, so \a gets the *first* token of
    // the expansion and the rest follows it.
    assert_eq!(
        run("\\def\\a#1{[#1]}\\def\\b{xy}\\expandafter\\a\\b").out,
        ["[", "x", "]", "y"]
    );
}

#[test]
fn rule_failure_expandafter_expands_the_next_token_first_1() {
    // Without it, \a takes \b itself, so the whole expansion lands inside
    // the brackets.
    assert_eq!(
        run("\\def\\a#1{[#1]}\\def\\b{xy}\\a\\b").out,
        ["[", "x", "y", "]"]
    );
}

// ----------------------------------------------------------------
// rule-success.NonLongMacroStopsAtPar
// rule-failure.NonLongMacroStopsAtPar.1
// ----------------------------------------------------------------

#[test]
fn rule_success_non_long_macro_stops_at_par() {
    let r = run("\\def\\a#1{<#1>}\\a{x\\par}");
    assert!(r.diags.iter().any(|d| matches!(d, DiagnosticKind::ParagraphEnded { .. })));
    // The paragraph break aborts the call: `<#1>` never runs, and the `\par`
    // is read again as the paragraph break it is -- the closing brace follows
    // it as an unmatched token.
    assert_eq!(r.out, ["\\par", "}", SP]);
}

#[test]
fn rule_failure_non_long_macro_stops_at_par_1() {
    // No paragraph break in the argument, no error.
    let r = run("\\def\\a#1{<#1>}\\a{x}");
    assert!(!r.diags.iter().any(|d| matches!(d, DiagnosticKind::ParagraphEnded { .. })));
    assert_eq!(r.out, ["<", "x", ">", SP]);
}

// ----------------------------------------------------------------
// rule-success.LongMacroAcceptsPar / rule-failure.LongMacroAcceptsPar.1
// ----------------------------------------------------------------

#[test]
fn rule_success_long_macro_accepts_par() {
    let r = run("\\long\\def\\a#1{<#1>}\\a{x\\par}");
    assert!(!r.diags.iter().any(|d| matches!(d, DiagnosticKind::ParagraphEnded { .. })));
    assert_eq!(r.out, ["<", "x", "\\par", ">", SP]);
}

#[test]
fn rule_failure_long_macro_accepts_par_1() {
    // \long is about \par, not about running out of input.
    let r = run("\\long\\def\\a#1{<#1>}\\a");
    assert!(r.diags.contains(&DiagnosticKind::MissingBrace));
}

// ----------------------------------------------------------------
// rule-success.ExpandedExpandsItsText
// rule-failure.ExpandedExpandsItsText.1
// ----------------------------------------------------------------

#[test]
fn rule_success_expanded_expands_its_text() {
    // A chain of macros is expanded to the end before the tokens are read.
    let r = run("\\def\\a{\\b}\\def\\b{xy}\\expanded{\\a}");
    assert_eq!(&r.out[..2], ["x", "y"]);
}

#[test]
fn rule_failure_expanded_expands_its_text_1() {
    // Text without a macro is inserted as it stands...
    let r = run("\\expanded{ab}");
    assert_eq!(&r.out[..2], ["a", "b"]);
    // ...and the inserted tokens are read again, so the \noexpand below
    // survives \expanded and not the definition scan: this is what makes
    // \expanded different from \unexpanded.
    let r = run("\\def\\a{AAA}\\edef\\x{\\expanded{\\noexpand\\a}}\\x");
    assert_eq!(&r.out[..3], ["A", "A", "A"]);
}

// ----------------------------------------------------------------
// rule.ASelfExpandingMacroStops
// ----------------------------------------------------------------

#[test]
fn rule_success_a_self_expanding_macro_stops() {
    // \def\a{\a} would expand for ever.  The budget ends the scan and the
    // diagnostic says why; the tokens the scan would have produced are not
    // handed back.
    let r = run(r"\def\a{\a}\a");
    assert_eq!(r.diags, [DiagnosticKind::ExpansionLimit]);
    assert!(r.out.is_empty(), "{:?}", r.out);
}

#[test]
fn rule_failure_a_self_expanding_macro_stops_1() {
    // A macro that ends does not touch the budget: its body is read and the
    // run goes on.
    let r = run(r"\def\a{x}\a");
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    assert_eq!(r.out, ["x"]);
}

#[test]
fn rule_success_a_space_can_be_the_delimiter() {
    // Parameter scanning reads with `get_token` (tex.web:8028), so a space
    // that comes from a token list is the delimiter and not something to
    // skip: `\wrap{}` passes an empty argument to `\inner`, whose delimiter
    // is the space after `#1`.
    let r = run(r"\def\inner#1 {<#1>}\def\wrap#1{\inner #1 }\wrap{xy}\wrap{}");
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    assert_eq!(r.out, ["<", "x", "y", ">", "<", ">", SP]);
}

#[test]
fn rule_failure_a_space_can_be_the_delimiter_1() {
    // A delimiter that is not a space is matched the same way as before.
    let r = run(r"\def\a#1.{<#1>}\a xy.");
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    assert_eq!(r.out, ["<", "x", "y", ">", SP]);
}

#[test]
fn rule_success_an_extra_right_brace_ends_the_call() {
    // `@<Report an extra right brace@>` (tex.web:8069): the brace is
    // reported on the call, put back, and the inserted `\par` ends the call
    // as a runaway argument (tex.web:8085), so `<#1>` never runs.
    let r = run(r"\def\a#1.{<#1>}\a x}y.");
    assert_eq!(r.diags.len(), 2, "{:?}", r.diags);
    assert!(
        r.diags
            .iter()
            .any(|d| matches!(d, DiagnosticKind::ArgumentExtraBrace { .. })),
        "{:?}",
        r.diags
    );
    assert!(r.diags.iter().any(|d| matches!(d, DiagnosticKind::ParagraphEnded { .. })));
    assert_eq!(r.out, ["\\par", "}", "y", ".", SP]);
}

#[test]
fn rule_failure_an_extra_right_brace_ends_the_call_1() {
    // A call whose argument ends at the delimiter does not report.
    let r = run(r"\def\a#1.{<#1>}\a x.");
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    assert_eq!(r.out, ["<", "x", ">", SP]);
}

#[test]
fn rule_success_a_blank_is_not_an_undelimited_argument() {
    // `@<Store the current token, but |goto continue| if it is a blank
    // space that would become an undelimited parameter@>` (tex.web:8048):
    // a space token is skipped where an undelimited parameter is expected,
    // so `\a {x}` and `\a{x}` pass the same argument even from a token
    // list, where the blank is a real token.
    let r = run(r"\def\a#1{<#1>}\def\b{\a {x}}\b");
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    assert_eq!(r.out, ["<", "x", ">"]);
}

#[test]
fn rule_failure_a_blank_is_not_an_undelimited_argument_1() {
    // The blank is skipped only where it would become an undelimited
    // parameter: a parameter delimited by a space still ends at it, so
    // this argument is empty rather than the rest of the input.
    let r = run(r"\def\a#1 {<#1>}\def\b#1{\a#1}\b{ }");
    assert!(r.diags.is_empty(), "{:?}", r.diags);
    assert_eq!(r.out, ["<", ">", SP]);
}

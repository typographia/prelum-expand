//! XeTeX's Unicode math codes: the scalar-keyed tables, the two spellings of
//! each command, and the fifteen-bit view the pdfTeX primitives keep.
//!
//! Reference: xetex.web 5748 (the initial table), 9783 (the fetches) and
//! 27905-27918 (the assignments); the layout is in xetex.h:79-85.

use prelum_expand::{Interpreter, Meaning, Stop};
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run_for(personality: Personality, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(personality, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    let _ = it.run();
    it
}

fn defined(it: &Interpreter, name: &str) -> bool {
    let interner = it.expander().lexer().interner();
    let Some(cs) = interner
        .names()
        .find(|(_, n, _)| *n == name.as_bytes())
        .map(|(cs, _, _)| cs)
    else {
        return false;
    };
    !matches!(it.expander().eqtb().get(cs), Meaning::Undefined)
}

#[test]
fn the_thirteen_u_names_exist_only_under_xetex() {
    let names = [
        "Umathcode",
        "Umathcodenum",
        "Umathchardef",
        "Umathchar",
        "Umathcharnum",
        "Umathcharnumdef",
        "Umathaccent",
        "Uradical",
        "Udelcode",
        "Udelcodenum",
        "Udelimiter",
        "Uchar",
        "Ucharcat",
    ];
    let xe = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    let pdf = Interpreter::plain_with_personality(Personality::PdfTeX, CatcodeTable::plain());
    for name in names {
        assert!(defined(&xe, name), "{name} must exist under xetex");
        assert!(!defined(&pdf, name), "{name} must not exist under pdftex");
    }
}

#[test]
fn umathcode_sets_the_class_family_and_scalar() {
    // class 7 goes to bits 21..23, family 1 to 24..31, 'A' to 0..20.
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathcode`A=7 1 "41 \message{[\the\Umathcodenum`A]}"#,
    );
    assert_eq!(it.transcript(), "[31457345]");
}

#[test]
fn umathcodenum_is_the_same_table_as_umathcode() {
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathcodenum`A=31457345 \message{[\the\Umathcodenum`A][\the\mathcode`A]}"#,
    );
    assert_eq!(it.transcript(), "[31457345][28993]");
}

#[test]
fn a_group_restores_a_wide_math_code() {
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathcode`A=7 1 "41
          \begingroup \Umathcode`A=0 0 "42 \endgroup
          \message{[\the\Umathcodenum`A]}"#,
    );
    assert_eq!(it.transcript(), "[31457345]");
}

#[test]
fn a_wide_scalar_has_a_math_code() {
    // The initial code of an unassigned scalar is the scalar itself, class
    // and family zero (xetex.web:5748); an assignment above 255 sticks.
    let it = run_for(
        Personality::XeTeX,
        "\\Umathcode`\u{1F600}=3 2 \"41 \\message{[\\the\\Umathcodenum`\u{1F600}][\\the\\Umathcodenum`\u{1F601}]}",
    );
    // 3<<21 + 2<<24 + 0x41 = 6291456 + 33554432 + 65 = 39845953.
    // U+1F601 has no entry: class 0, family 0, scalar 128513.
    assert_eq!(it.transcript(), "[39845953][128513]");
}

#[test]
fn umathchardef_defines_a_wide_math_character() {
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathchardef\a=0 2 "41 \message{[\the\a]}"#,
    );
    // 2<<24 + 65 = 33554497.
    assert_eq!(it.transcript(), "[33554497]");
}

#[test]
fn umathcharnumdef_reads_one_number() {
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathcharnumdef\a=33554497 \message{[\the\a]}"#,
    );
    assert_eq!(it.transcript(), "[33554497]");
}

#[test]
fn the_pdftex_mathcode_is_still_narrow() {
    // Under pdftex the name does not exist and the fifteen-bit value is the
    // whole story, which is what phase 2's corpus depends on.
    let it = run_for(
        Personality::PdfTeX,
        r#"\mathcode`A=28993 \message{[\the\mathcode`A]}"#,
    );
    assert!(!defined(&it, "Umathcode"));
    assert_eq!(it.transcript(), "[28993]");
}

#[test]
fn udelcode_and_udelcodenum_agree() {
    let it = run_for(
        Personality::XeTeX,
        r#"\Udelcode`A=0 "28 \message{[\the\Udelcodenum`A]}"#,
    );
    // 0x40000000 + 0x28 = 1073741864.
    assert_eq!(it.transcript(), "[1073741864]");
}

#[test]
fn the_pdftex_style_delcode_can_still_be_written_under_xetex() {
    let it = run_for(
        Personality::XeTeX,
        r#"\delcode`A=1234 \message{[\the\delcode`A]}"#,
    );
    assert_eq!(it.transcript(), "[1234]");
}

#[test]
fn umathcode_as_a_number_is_an_error() {
    let it = run_for(Personality::XeTeX, r#"\message{[\the\Umathcode`A]}"#);
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, prelum_expand::DiagnosticKind::UmathcodeNotANumber)));
}

#[test]
fn uchar_and_ucharcat_make_one_character_token() {
    let it = run_for(
        Personality::XeTeX,
        r#"\message{[\Uchar"41][\Ucharcat"41 11]}"#,
    );
    assert_eq!(it.transcript(), "[A][A]");
}

#[test]
fn ucharcat_accepts_an_active_character() {
    // `illegal_Ucharcat_catcode` excludes only the codes below
    // `left_brace`, above `active_char`, `out_param` and `ignore`
    // (xetex.web:11129), so 13 is legal and makes an active character.
    let it = run_for(
        Personality::XeTeX,
        r#"\catcode`\A=13 \def A{Q}\message{[\Ucharcat"41 13]}"#,
    );
    assert_eq!(it.transcript(), "[Q]");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn an_unimplemented_extension_primitive_stops_the_run() {
    let it = run_for(Personality::XeTeX, r"\XeTeXlinebreaklocale");
    assert!(matches!(it.stop(), Some(Stop::Unsupported(_))));
}

#[test]
fn extended_math_commands_outside_a_formula_insert_a_dollar() {
    for command in [
        r#"\Umathchar 0 0 "41"#,
        r#"\Umathcharnum "41"#,
        r#"\Umathaccent fixed 0 0 "0302 A"#,
        r#"\Uradical 0 "221A A"#,
    ] {
        let it = run_for(Personality::XeTeX, command);
        assert!(
            it.diagnostics().iter().any(|d| matches!(
                d.kind,
                prelum_expand::DiagnosticKind::MissingMathShiftInserted
            )),
            "{command}: {:?}",
            it.diagnostics()
        );
    }
}
// ----------------------------------------------------------------
// What a wide math character means (xetex.web:27712)
// ----------------------------------------------------------------

#[test]
fn a_u_math_char_prints_its_three_fields() {
    // `XeTeX_math_given` prints \Umathchar and then the class, the family
    // and the scalar, each through print_hex (xetex.web:27712).  `amsmath`
    // splits that text on the quotes to find the parenthesis it measures, so
    // the fields must be separate: a single fifteen-bit number reads as one
    // field and the split fails.
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathchardef\a"5"3"2AB \message{[\meaning\a]}"#,
    );
    assert_eq!(it.transcript(), "[\\Umathchar\"5\"3\"2AB]");
}

#[test]
fn a_u_math_char_num_def_prints_the_same_way() {
    // The numeric spelling defines the same command code, so it prints the
    // same three fields (xetex.web:27695).
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathcharnumdef\a"1A2B3 \message{[\meaning\a]}"#,
    );
    assert_eq!(it.transcript(), "[\\Umathchar\"0\"0\"1A2B3]");
}

#[test]
fn a_u_math_char_is_not_ifx_equal_to_a_math_char() {
    // XeTeX's command codes differ (math_given and XeTeX_math_given), so two
    // characters with the same number are unequal to \ifx even though the
    // bits agree.
    let it = run_for(
        Personality::XeTeX,
        r#"\mathchardef\a"41 \Umathcharnumdef\b"41
           \ifx\a\b\message{same}\else\message{different}\fi"#,
    );
    assert_eq!(it.transcript(), "different");
}

#[test]
fn two_u_math_chars_with_the_same_fields_are_ifx_equal() {
    let it = run_for(
        Personality::XeTeX,
        r#"\Umathcharnumdef\a"800028 \Umathcharnumdef\b"800028
           \ifx\a\b\message{same}\else\message{different}\fi"#,
    );
    assert_eq!(it.transcript(), "same");
}

#[test]
fn a_math_char_still_prints_as_one_field() {
    // The fifteen-bit form keeps print_cmd_chr's single hex number
    // (tex.web:6355), which is what the pdfTeX branch of amsmath reads.
    let it = run_for(Personality::PdfTeX, r#"\mathchardef\a"4028 \message{[\meaning\a]}"#);
    assert_eq!(it.transcript(), "[\\mathchar\"4028]");
}

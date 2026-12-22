//! The character code tables, and the radix constants that feed them.
//!
//! Test names follow the obligations in spec/codes.allium: every obligation
//! id, snake-cased, is a test name here.  tools/check-obligations.py fails
//! when one is missing.
//!
//! Every value here was checked against pdftex, except where a format changes
//! the initial table: the engine starts from iniTeX's values, so \sfcode of a
//! letter is 999 and of a digit is 1000, while plain TeX has already changed
//! some of them.

use prelum_expand::{Code, DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality, Token};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn run_xe(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.capture_tokens();
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The characters the loop recorded, without the endline space.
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

fn code(it: &Interpreter, kind: Code, ch: u8) -> i32 {
    it.expander().eqtb().code(kind, ch)
}

fn has(it: &Interpreter, kind: &DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

// ----------------------------------------------------------------
// The tables
// ----------------------------------------------------------------

#[test]
fn rule_success_lccode_assignment_takes_effect() {
    // The initial table maps a letter to its lower case, and everything else
    // to zero.
    assert_eq!(inserted(&run("\\the\\lccode\u{60}A")), "97");
    assert_eq!(inserted(&run("\\the\\lccode\u{60}a")), "97");
    assert_eq!(inserted(&run("\\the\\lccode\u{60}!")), "0");
    // And an assignment replaces it.
    let it = run("\\lccode\u{60}A=1 \\the\\lccode\u{60}A");
    assert_eq!(inserted(&it), "1");
    assert_eq!(code(&it, Code::Lower, b'A'), 1);
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_failure_lccode_assignment_takes_effect_1() {
    // Only the character named changes: the lower-case of a is still a.
    let it = run("\\lccode\u{60}A=1 \\the\\lccode\u{60}a");
    assert_eq!(inserted(&it), "97");
    assert_eq!(code(&it, Code::Lower, b'A'), 1);
}

#[test]
fn rule_success_code_assignment_is_local() {
    let it = run("{\\lccode\u{60}A=1}\\the\\lccode\u{60}A");
    assert_eq!(inserted(&it), "97");
    assert_eq!(code(&it, Code::Lower, b'A'), 97);
}

#[test]
fn rule_failure_code_assignment_is_local_1() {
    // \global writes through the save stack, as it does for every assignment.
    let it = run("{\\global\\lccode\u{60}A=1}\\the\\lccode\u{60}A");
    assert_eq!(inserted(&it), "1");
}

#[test]
fn rule_success_invalid_code_becomes_zero() {
    let it = run("\\lccode\u{60}A=256 \\the\\lccode\u{60}A");
    assert_eq!(inserted(&it), "0");
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::InvalidCode {
            value: 256,
            max: 255,
            ..
        })
    ));
    assert_eq!(code(&it, Code::Lower, b'A'), 0);
}

#[test]
fn rule_failure_invalid_code_becomes_zero_1() {
    // 255 is the largest legal \lccode, so the assignment stands.
    let it = run("\\lccode\u{60}A=255 \\the\\lccode\u{60}A");
    assert_eq!(inserted(&it), "255");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_delcode_accepts_negative_values() {
    // -1 means "no delimiter", and -2 is stored as written.
    assert_eq!(inserted(&run("\\the\\delcode\u{60}A")), "-1");
    let it = run("\\delcode\u{60}A=-2 \\the\\delcode\u{60}A");
    assert_eq!(inserted(&it), "-2");
    assert_eq!(it.diagnostics().len(), 0);
    // The null delimiter is the one non-negative initial value.
    assert_eq!(inserted(&run("\\the\\delcode\u{60}.")), "0");
}

#[test]
fn rule_failure_delcode_accepts_negative_values_1() {
    // The upper bound still applies: 16777216 is one too many.
    let it = run("\\delcode\u{60}A=16777216 \\the\\delcode\u{60}A");
    assert_eq!(inserted(&it), "0");
    assert!(has(
        &it,
        &DiagnosticKind::InvalidCode {
            value: 16_777_216,
            max: 16_777_215,
            nonnegative: false
        }
    ));
}

#[test]
fn rule_success_mathcode_allows_the_active_flag() {
    // "8000 is 32768: the largest legal \mathcode, and the flag that makes a
    // character active in math mode.
    let it = run("\\mathcode\u{60}A=\"8000 \\the\\mathcode\u{60}A");
    assert_eq!(inserted(&it), "32768");
    assert_eq!(it.diagnostics().len(), 0);
    assert_eq!(code(&it, Code::Math, b'A'), 32_768);
}

#[test]
fn rule_failure_mathcode_allows_the_active_flag_1() {
    // One more is not legal.
    let it = run("\\mathcode\u{60}A=32769 \\the\\mathcode\u{60}A");
    assert_eq!(inserted(&it), "0");
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::InvalidCode {
            value: 32769,
            max: 32768,
            ..
        })
    ));
}

// ----------------------------------------------------------------
// The scalar-keyed tables under xetex
// ----------------------------------------------------------------

#[test]
fn xetex_lccode_above_255_is_stored_printed_and_restored() {
    // xetex keeps the case tables by scalar (xetex.web:5654), so the value
    // of `\lccode` on a scalar above 255 is an ordinary assignment; the
    // pdftex bound that `rule_success_invalid_code_becomes_zero` tests does
    // not apply there (`xetex.web:27996`).
    let it = run_xe("\\lccode\"10FFFF=\"10FFFE \\the\\lccode\"10FFFF");
    assert_eq!(inserted(&it), "1114110");
    assert_eq!(it.diagnostics().len(), 0);
    assert_eq!(
        it.expander().eqtb().code_at(Code::Lower, 0x10_FFFF),
        0x10_FFFE
    );
    // A group puts the scalar back to its initial value, and `\global`
    // writes through it, exactly as for the dense entries.
    let it = run_xe("{\\lccode\"10FFFF=1}\\the\\lccode\"10FFFF");
    assert_eq!(inserted(&it), "0");
    let it = run_xe("{\\global\\lccode\"10FFFF=1}\\the\\lccode\"10FFFF");
    assert_eq!(inserted(&it), "1");
}

#[test]
fn xetex_uccode_and_sfcode_are_scalar_keyed_too() {
    // INITEX sets the space factor of every scalar to 1000
    // (xetex.web:5746), and a wide assignment is read back.
    assert_eq!(inserted(&run_xe("\\the\\sfcode\"10FFFF")), "1000");
    let it = run_xe("\\sfcode\"10FFFF=999 \\the\\sfcode\"10FFFF");
    assert_eq!(inserted(&it), "999");
    let it = run_xe("\\uccode\"10FFFF=\"10FFFD \\the\\uccode\"10FFFF");
    assert_eq!(inserted(&it), "1114109");
}

#[test]
fn xetex_widens_the_case_mapping_bound_to_a_scalar() {
    // 1114112 is one past the largest scalar: reported against the new
    // bound, and zero is stored.
    let it = run_xe("\\lccode\u{60}A=\"110000 \\the\\lccode\u{60}A");
    assert_eq!(inserted(&it), "0");
    assert!(matches!(
        it.diagnostics().first().map(|d| &d.kind),
        Some(DiagnosticKind::InvalidCode {
            value: 1_114_112,
            max: 1_114_111,
            ..
        })
    ));
}

// ----------------------------------------------------------------
// Radix constants
// ----------------------------------------------------------------

#[test]
fn rule_success_hex_constant_is_scanned() {
    assert_eq!(inserted(&run("\\number\"10")), "16");
    assert_eq!(inserted(&run("\\number\"8000")), "32768");
    assert_eq!(inserted(&run("\\number\"FF")), "255");
    // Hex digits may be written in either case.
    assert_eq!(inserted(&run("\\number\"ff")), "255");
}

#[test]
fn rule_failure_hex_constant_is_scanned_1() {
    // Without the prefix the number is decimal.
    assert_eq!(inserted(&run("\\number 10")), "10");
}

#[test]
fn rule_success_octal_constant_is_scanned() {
    assert_eq!(inserted(&run("\\number'10")), "8");
    assert_eq!(inserted(&run("\\number'777")), "511");
}

#[test]
fn rule_failure_octal_constant_is_scanned_1() {
    // Without the prefix the number is decimal.
    assert_eq!(inserted(&run("\\number 10")), "10");
}

#[test]
fn rule_success_a_radix_stops_at_the_first_non_digit() {
    // 8 is not an octal digit, so the constant is empty: the number is zero
    // and the 8 is read again as text.
    let it = run("\\number'8");
    assert_eq!(inserted(&it), "08");
    assert!(has(&it, &DiagnosticKind::MissingNumber));
    // G is not a hexadecimal digit.
    let it = run("\\number\"G");
    assert_eq!(inserted(&it), "0G");
    assert!(has(&it, &DiagnosticKind::MissingNumber));
}

#[test]
fn rule_failure_a_radix_stops_at_the_first_non_digit_1() {
    // 7 is the largest octal digit, so nothing is reported.
    let it = run("\\number'7");
    assert_eq!(inserted(&it), "7");
    assert_eq!(it.diagnostics().len(), 0);
}

#[test]
fn rule_success_number_too_big_becomes_infinity() {
    // Eleven octal digits are more than 2^31-1.
    let it = run("\\number'77777777777");
    assert_eq!(inserted(&it), "2147483647");
    assert!(has(&it, &DiagnosticKind::NumberTooBig));
}

#[test]
fn rule_failure_number_too_big_becomes_infinity_1() {
    // Ten octal digits are exactly 2^30-1, which fits.
    let it = run("\\number'7777777777");
    assert_eq!(inserted(&it), "1073741823");
    assert_eq!(it.diagnostics().len(), 0);
}

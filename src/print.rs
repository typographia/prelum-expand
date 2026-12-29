//! Printing: the inverse of the scanners.
//!
//! `print_scaled` lives in `prelum_box` because the SVG writer needs it too;
//! this module re-uses it.  `print_cs` (`tex.web:5598`), `sprint_cs`
//! (`tex.web:5623`), `show_token_list` (`tex.web:6261`) and the parts of
//! `print_cmd_chr` (`tex.web:6355`) that `\show` needs.
//!
//! Everything here returns a `String` rather than writing to a file: the only
//! consumer is the transcript, and a `String` is what a test can compare.

use crate::eqtb::{
    AssignValue, Eqtb, Glue, IntPar, Macro, MathSize, Meaning, SaveKey, ATTRIBUTE_BASE,
};
use prelum_box::print_scaled;
use prelum_input::{Catcode, Cs, Lexer, Spanned, Token};

/// The decimal form of an integer.
#[must_use]
pub fn print_int(v: i32) -> String {
    v.to_string()
}

/// `print_roman_int` (`tex.web:12961`): lowercase roman numerals, taking the
/// largest subtractive form that fits at each step.  The loop is `while n>0`,
/// so zero and every negative number print nothing.
#[must_use]
pub fn print_roman_int(mut n: i32) -> String {
    const STEPS: [(i32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, symbol) in STEPS {
        while n >= value {
            out.push_str(symbol);
            n -= value;
        }
    }
    out
}
/// `print_hex` (`tex.web:2273`): hexadecimal, upper case, no leading zeros.
///
/// This is how `\show` prints a `\chardef` and a `\mathchardef`, so
/// `\chardef\a=65` shows as `\char"41`.
#[must_use]
pub fn print_hex(v: u32) -> String {
    format!("{v:X}")
}

/// `print_cmd_chr` for `XeTeX_math_given` (xetex.web:27712): the escape
/// and then the class, the family and the character, each through
/// `print_hex`, which supplies its own `"`.
#[must_use]
pub fn print_umathchar(escape: &str, m: u32) -> String {
    format!(
        "{escape}Umathchar\"{}\"{}\"{}",
        print_hex((m >> 21) & 0x07),
        print_hex((m >> 24) & 0xFF),
        print_hex(m & 0x1F_FFFF)
    )
}

/// A glue component with its unit: the unit for order 0, and `fil`, `fill`
/// or `filll` for the rest (`print_glue`, tex.web:2293).
fn print_glue_component(d: i32, order: u8, unit: &str) -> String {
    let mut s = print_scaled(d);
    if order == 0 {
        s.push_str(unit);
    } else {
        s.push_str("fi");
        for _ in 0..order {
            s.push('l');
        }
    }
    s
}

/// `print_spec` (tex.web:2300) with a unit: the width, then `plus` and
/// `minus` only when they are non-zero, so `10pt plus 0pt` prints as
/// `10.0pt`.
fn print_glue_unit(g: &Glue, unit: &str) -> String {
    let mut s = print_scaled(g.width);
    s.push_str(unit);
    if g.stretch != 0 {
        s.push_str(" plus ");
        s.push_str(&print_glue_component(g.stretch, g.stretch_order, unit));
    }
    if g.shrink != 0 {
        s.push_str(" minus ");
        s.push_str(&print_glue_component(g.shrink, g.shrink_order, unit));
    }
    s
}

/// The printed form of a glue specification, the way `the_toks` builds it
/// (tex.web:9195).
#[must_use]
pub fn print_glue(g: &Glue) -> String {
    print_glue_unit(g, "pt")
}

/// The printed form a node list uses: the same numbers with no unit at all
/// (`print_spec(...,0)`, tex.web:3797).
#[must_use]
pub fn print_spec(g: &Glue) -> String {
    print_glue_unit(g, "")
}

/// The printed form of a muglue specification: the same numbers with `mu`
/// where glue has `pt` (`print_spec(...,"mu")`, tex.web:4700).
#[must_use]
pub fn print_mu_glue(g: &Glue) -> String {
    print_glue_unit(g, "mu")
}

/// The escape character as a prefix, empty when there is none, for the node
/// printer.
#[must_use]
pub fn escape(eqtb: &Eqtb) -> String {
    esc(eqtb)
}

/// The character `print_esc` puts before a name (`tex.web:1594`): nothing
/// when `\escapechar` is outside `0..=255`.
#[must_use]
pub fn escape_char(eqtb: &Eqtb) -> Option<char> {
    u8::try_from(eqtb.int_par(IntPar::EscapeChar))
        .ok()
        .map(char::from)
}

/// The escape character as a prefix, empty when there is none.
fn esc(eqtb: &Eqtb) -> String {
    escape_char(eqtb).map(String::from).unwrap_or_default()
}

/// `sprint_cs` (`tex.web:5623`): a control sequence's name, with the escape
/// character and never a trailing space.
#[must_use]
pub fn sprint_cs(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    // An active character is one of the three namespaces, and it prints as
    // itself: `sprint_cs` takes the `p<single_base` branch and prints
    // `p-active_base` with no escape (tex.web:5622).  Only a control symbol
    // and a hashed name go through `print_esc`.
    let active = lexer.interner().kind(cs) == Some(prelum_input::NameKind::Active);
    let mut out = if active { String::new() } else { esc(eqtb) };
    out.push_str(&cs_name_text(lexer, lexer.interner().name(cs)));
    out
}

/// A control-sequence name as text.  Under a UTF-8 engine a multibyte name
/// is a scalar; under pdftex every name byte is a character of its own, and
/// a name built from bytes (such as `u8:`) must not be UTF-8 decoded.
fn cs_name_text(lexer: &Lexer, name: &[u8]) -> String {
    if lexer.personality().is_unicode() {
        String::from_utf8_lossy(name).into_owned()
    } else {
        name.iter().map(|&b| char::from(b)).collect()
    }
}

/// The text `\meaning` inserts: `print_meaning` (`tex.web:6323`) without the
/// line break that `\show` prints.  `print_ln` writes nothing when the
/// selector is a string (`tex.web:1473`), so the newline after a macro's
/// header is the only difference between the two forms.
#[must_use]
pub fn meaning_inline(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    meaning_value_inline(lexer, eqtb, eqtb.get(cs), None)
}

/// The inline form for an explicit meaning.
#[must_use]
pub fn meaning_value_inline(
    lexer: &Lexer,
    eqtb: &Eqtb,
    meaning: Meaning,
    macro_body: Option<&Macro>,
) -> String {
    let mut text = meaning_value(lexer, eqtb, meaning, macro_body);
    if let Some(i) = text.find('\n') {
        text.remove(i);
    }
    text
}
/// `print_cs` (`tex.web:5598`): the name, followed by a space when it is a
/// name of two or more characters, or a one-character name whose character is
/// a letter.  The space is what makes `\message{\count0}` print `\count 0`
/// rather than `\count0`.
///
/// XeTeX keeps one "single character" equivalent per BMP scalar, so a BMP
/// scalar is still a one-character name even when its UTF-8 spelling is
/// several bytes; a non-BMP scalar needs a surrogate pair (two units) and is
/// printed like a control word, with the space (`xetex.web:5403`, 6660).
///
/// The transcript spelling applies to the name characters too: a pdftex
/// control-sequence name may hold bytes outside ASCII, which `print_char`
/// writes as `^^xx`, while XeTeX prints a scalar above 255 as itself.
#[must_use]
pub fn print_cs(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    print_cs_raw(lexer, eqtb, cs)
        .chars()
        .map(|c| print_char_with(eqtb, c as u32))
        .collect()
}

/// `print_cs` without the transcript's character escaping, for building a
/// TeX string (`selector = new_string`).
#[must_use]
pub fn print_cs_raw(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    let name = lexer.interner().name(cs);
    let mut out = sprint_cs(lexer, eqtb, cs);
    let spaced = if lexer.personality().is_unicode() {
        match std::str::from_utf8(name) {
            Ok(text) => {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    // One UTF-16 code unit: {\tt print\_cs}'s
                    // `p<single_base` branch, with the catcode test.
                    (Some(c), None) if (c as u32) <= 0xFFFF => {
                        lexer.catcodes().get(c as u32) == Catcode::Letter
                    }
                    // A non-BMP scalar is a two-unit name, and any longer
                    // name is a control word.
                    _ => true,
                }
            }
            // A name that is not UTF-8 is not a scalar of this engine.
            Err(_) => true,
        }
    } else {
        match name {
            [c] => lexer.catcodes().get(u32::from(*c)) == Catcode::Letter,
            _ => true,
        }
    };
    if spaced {
        out.push(' ');
    }
    out
}

/// One token, the way `show_token_list` prints it.
///
/// A control sequence prints through `print_cs`; a character prints as itself,
/// whatever its catcode; a `#` of catcode 6 prints twice, because that is how a
/// macro parameter is written.
#[must_use]
pub fn show_token(lexer: &Lexer, eqtb: &Eqtb, token: Token) -> String {
    match token {
        Token::Cs(cs) => print_cs(lexer, eqtb, cs),
        // The name TeX gives the marker: `\notexpanded:` (tex.web:5525).
        Token::DontExpand => format!("{}notexpanded: ", esc(eqtb)),
        Token::Param(n) => format!("#{n}"),
        Token::Char(c, Catcode::Parameter) => {
            let mut out = String::new();
            out.push(c);
            out.push(c);
            out
        }
        Token::Char(c, _) => print_char_with(eqtb, c as u32),
    }
}

/// `print_char` (tex.web:1483) with `\newlinechar` in view: a character
/// equal to it ends the line instead of printing (tex.web:1485).  LaTeX sets
/// `\newlinechar` to 10 and writes `^^J` in its error messages, which is how
/// a one-line `\PackageError` becomes several lines in the log.
#[must_use]
pub fn print_char_with(eqtb: &Eqtb, c: u32) -> String {
    print_char_with_lua(eqtb, c, false)
}

/// [`print_char_with`], with LuaTeX's rule that tab, line feed and carriage
/// return are printed raw while other control characters are escaped.
#[must_use]
pub fn print_char_with_lua(eqtb: &Eqtb, c: u32, lua: bool) -> String {
    if u32::try_from(eqtb.int_par(IntPar::NewLineChar)).ok() == Some(c) {
        return String::from("\n");
    }
    if lua && matches!(c, 9 | 10 | 13) {
        return String::from(char::from_u32(c).unwrap_or('?'));
    }
    print_char(c)
}

/// `print_char` as the transcript shows it (tex.web:1483): a character with
/// no visible glyph is written in TeX's `^^` notation, so byte 128 is
/// `^^80` and byte 200 is `^^c8`.
#[must_use]
pub fn print_char(c: u32) -> String {
    // Above a byte there is no `^^` spelling: a XeTeX transcript prints the
    // scalar itself.
    if c > 255 {
        return char::from_u32(c).map_or_else(|| format!("U+{c:04X}"), String::from);
    }
    let c = u8::try_from(c).expect("at most a byte");
    if c < 32 {
        let mut s = String::from("^^");
        s.push(char::from(c + 64));
        s
    } else if c == 127 {
        String::from("^^?")
    } else if c < 127 {
        String::from(char::from(c))
    } else {
        format!("^^{c:02x}")
    }
}

/// A token list, the way `token_show` prints it.
#[must_use]
pub fn show_tokens(lexer: &Lexer, eqtb: &Eqtb, tokens: &[Spanned]) -> String {
    let mut out = String::new();
    for (token, _) in tokens {
        out.push_str(&show_token(lexer, eqtb, *token));
    }
    out
}

/// A token list as TeX's internal `show_token_list` builds a string
/// (`selector = new_string`, tex.web:15777): like `show_tokens`, but a byte
/// is kept as its character instead of the transcript's `^^xx` spelling.
#[must_use]
pub fn tokens_to_string(lexer: &Lexer, eqtb: &Eqtb, tokens: &[Spanned]) -> String {
    let mut out = String::new();
    for (token, _) in tokens {
        out.push_str(&token_to_string_raw(lexer, eqtb, *token));
    }
    out
}

/// A general text as a Lua chunk (`lua_code`, luatex): like
/// [`tokens_to_string`], except that a `\par` token (including the one a
/// blank line produces) becomes a newline instead of the text `\par`.
#[must_use]
pub fn tokens_to_lua_string(lexer: &Lexer, eqtb: &Eqtb, tokens: &[Spanned], par: Cs) -> String {
    let mut out = String::new();
    for (token, _) in tokens {
        if *token == Token::Cs(par) {
            out.push('\n');
        } else {
            out.push_str(&token_to_string_raw(lexer, eqtb, *token));
        }
    }
    out
}

fn token_to_string_raw(lexer: &Lexer, eqtb: &Eqtb, token: Token) -> String {
    match token {
        Token::Cs(cs) => print_cs_raw(lexer, eqtb, cs),
        Token::DontExpand => format!("{}notexpanded: ", esc(eqtb)),
        Token::Param(n) => format!("#{n}"),
        Token::Char(c, Catcode::Parameter) => {
            let mut out = String::new();
            out.push(c);
            out.push(c);
            out
        }
        Token::Char(c, _) => c.to_string(),
    }
}

/// The text `\meaning` inserts, with characters kept as themselves rather
/// than in the transcript's `^^xx` spelling (`selector = new_string`).
#[must_use]
pub fn meaning_inline_raw(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    let meaning = eqtb.get(cs);
    let Meaning::Macro(id) = meaning else {
        let mut text = meaning_value(lexer, eqtb, meaning, None);
        if let Some(i) = text.find('\n') {
            text.remove(i);
        }
        return text;
    };
    let m = eqtb.macro_(id);
    let e = esc(eqtb);
    let mut out = String::new();
    if m.protected {
        out.push_str(&format!("{e}protected"));
    }
    if m.long {
        out.push_str(&format!("{e}long"));
    }
    if m.outer {
        out.push_str(&format!("{e}outer"));
    }
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str("macro:");
    for token in m.param_text.iter() {
        out.push_str(&token_to_string_raw(lexer, eqtb, *token));
    }
    out.push_str("->");
    for (token, _) in m.body.iter() {
        out.push_str(&token_to_string_raw(lexer, eqtb, *token));
    }
    out
}

/// The meaning of a control sequence, the way `print_meaning` and
/// `print_cmd_chr` print it after the `=` of `\show`.
///
/// A macro prints its parameter text, then `->` (the `end_match` token,
/// `tex.web:6290`), then its body — all on the line after `macro:`.
#[must_use]
pub fn meaning(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    meaning_value(lexer, eqtb, eqtb.get(cs), None)
}

/// The meaning itself, with the macro body supplied when the caller already
/// has it.  `{changing ...}` and `{into ...}` print the value on either side
/// of an assignment, and the old one may no longer be in the eqtb by the time
/// the transcript is written (`assign_trace`, etex.ch:6017).
#[must_use]
pub fn meaning_value(
    lexer: &Lexer,
    eqtb: &Eqtb,
    meaning: Meaning,
    macro_body: Option<&Macro>,
) -> String {
    match meaning {
        Meaning::Undefined => String::from("undefined"),
        Meaning::Relax => format!("{}relax", esc(eqtb)),
        Meaning::Macro(id) => {
            let m = macro_body.unwrap_or_else(|| eqtb.macro_(id));
            let e = esc(eqtb);
            // The prefixes print in TeX's order: `\protected`, then
            // `\long`, then `\outer` (etex.ch:3053).
            let mut out = String::new();
            if m.protected {
                out.push_str(&format!("{e}protected"));
            }
            if m.long {
                out.push_str(&format!("{e}long"));
            }
            if m.outer {
                out.push_str(&format!("{e}outer"));
            }
            // The space goes before "macro:" and not between the prefixes:
            // `\long\outer macro:`, as TeX prints it.
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str("macro:");
            out.push('\n');
            for token in m.param_text.iter() {
                out.push_str(&show_token(lexer, eqtb, *token));
            }
            out.push_str("->");
            out.push_str(&show_tokens(lexer, eqtb, &m.body));
            out
        }
        Meaning::Primitive(p) => {
            let mut out = esc(eqtb);
            out.push_str(&String::from_utf8_lossy(p.name()));
            out
        }
        Meaning::Count(i) if i >= ATTRIBUTE_BASE => {
            format!("{}attribute{}", esc(eqtb), i - ATTRIBUTE_BASE)
        }
        Meaning::Count(i) => format!("{}count{i}", esc(eqtb)),
        Meaning::Dimen(i) => format!("{}dimen{i}", esc(eqtb)),
        // A character copied by \let prints as the token it was, and
        // `print_cmd_chr` reads the form off the catcode: `\meaning\bgroup`
        // is "begin-group character {", not "the character {".  `pgfparser`
        // keys its tables on exactly that string, so the difference is not
        // cosmetic.
        Meaning::CharToken { ch, cat } => describe_token(lexer, eqtb, Token::Char(ch, cat)),
        // `print_cmd_chr` prints the primitive's name and then the value in
        // hex (`tex.web:6355`), so a character and a math character stay
        // distinguishable in the transcript.
        Meaning::Char(c) => format!("{}char\"{}", esc(eqtb), print_hex(c as u32)),
        Meaning::MathChar(m) => {
            format!("{}mathchar\"{}", esc(eqtb), print_hex(m))
        }
        Meaning::UMathChar(m) => print_umathchar(&esc(eqtb), m),
        // `print_cmd_chr` prints a token register as `\toks<n>`
        // (`tex.web:6355`), whatever the list holds.
        Meaning::Toks(i) => format!("{}toks{i}", esc(eqtb)),
        // A glue register alias prints like a count alias: `\skip3`, and a
        // muglue register as `\muskip3`.
        Meaning::Skip(i) => format!("{}skip{i}", esc(eqtb)),
        Meaning::MuSkip(i) => format!("{}muskip{i}", esc(eqtb)),
        // `\show` prints a token parameter as its own name, not its list:
        // `> \everypar=\everypar.` (print_cmd_chr's assign_toks case).
        Meaning::ToksPar(p) => {
            format!("{}{}", esc(eqtb), String::from_utf8_lossy(p.name()))
        }
        // A parameter prints its value after the `=` that `do_show` already
        // wrote: show_eqtb's regions 3, 5 and 6 (tex.web:5440).
        Meaning::IntPar(p) => print_int(eqtb.int_par(p)),
        Meaning::DimenPar(p) => {
            let mut s = print_scaled(eqtb.dimen_par(p));
            s.push_str("pt");
            s
        }
        Meaning::GluePar(p) => {
            let g = eqtb.glue_par(p);
            if p.is_mu() {
                print_mu_glue(&g)
            } else {
                print_glue(&g)
            }
        }
        Meaning::Font(f) => select_font(eqtb, f),
        Meaning::LuaCall { id, expandable } => {
            if expandable {
                format!("expandable luacall {id}")
            } else {
                format!("luacall {id}")
            }
        }
    }
}

/// The printed form of a font identifier, `select font xyz`, with the size
/// when it is not the design size (`print_cmd_chr`, tex.web:23423).
fn select_font(eqtb: &Eqtb, f: u16) -> String {
    let font = eqtb.font(f);
    let name = String::from_utf8_lossy(&font.name).into_owned();
    // expl3's intarray is a font used at a few scaled points, and it
    // recognises its own tables by looking for this suffix, so the
    // distinction is load bearing rather than cosmetic.
    match font.metrics.as_ref() {
        Some(metrics) if font.size != metrics.design_size() => {
            format!("select font {name} at {}pt", print_scaled(font.size))
        }
        _ => format!("select font {name}"),
    }
}

/// `show_token_list(p,q,l)` (tex.web:6273): print tokens until `tally`
/// reaches `limit` characters, then `\ETC.` if any are left.  The limit
/// counts the characters printed, not the tokens.
fn limited_list(
    lexer: &Lexer,
    eqtb: &Eqtb,
    first: &[Token],
    arrow: bool,
    second: &[Spanned],
    limit: usize,
) -> String {
    let mut out = String::new();
    let mut tally = 0usize;
    let mut truncated = false;
    for token in first {
        if tally >= limit {
            truncated = true;
            break;
        }
        let text = show_token(lexer, eqtb, *token);
        tally += text.chars().count();
        out.push_str(&text);
    }
    if !truncated && arrow {
        // The `end_match` token prints as `->` and counts like any other.
        if tally >= limit {
            truncated = true;
        } else {
            tally += 2;
            out.push_str("->");
        }
    }
    if !truncated {
        for (token, _) in second {
            if tally >= limit {
                truncated = true;
                break;
            }
            let text = show_token(lexer, eqtb, *token);
            tally += text.chars().count();
            out.push_str(&text);
        }
    }
    if truncated {
        out.push_str(&esc(eqtb));
        out.push_str("ETC.");
    }
    out
}

/// The value `show_eqtb` prints for a token list: at most 32 characters,
/// then `\ETC.` (`show_token_list(...,32)`, tex.web:4860).
#[must_use]
pub fn show_tokens_limited(lexer: &Lexer, eqtb: &Eqtb, tokens: &[Spanned]) -> String {
    limited_list(lexer, eqtb, &[], false, tokens, 32)
}

/// The value `show_eqtb` prints for a macro: `macro:`, then the parameter
/// text, `->` and the body, cut at 32 characters.
#[must_use]
pub fn meaning_inline_limited(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    meaning_value_limited(lexer, eqtb, eqtb.get(cs), None)
}

/// The 32-character form for an explicit meaning, used by `show_eqtb`.
#[must_use]
pub fn meaning_value_limited(
    lexer: &Lexer,
    eqtb: &Eqtb,
    meaning: Meaning,
    macro_body: Option<&Macro>,
) -> String {
    let Meaning::Macro(id) = meaning else {
        return meaning_value_inline(lexer, eqtb, meaning, macro_body);
    };
    let m = macro_body.unwrap_or_else(|| eqtb.macro_(id));
    let e = esc(eqtb);
    let mut out = String::new();
    if m.protected {
        out.push_str(&format!("{e}protected"));
    }
    if m.long {
        out.push_str(&format!("{e}long"));
    }
    if m.outer {
        out.push_str(&format!("{e}outer"));
    }
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str("macro:");
    out.push_str(&limited_list(lexer, eqtb, &m.param_text, true, &m.body, 32));
    out
}

/// The text `show_cur_cmd_chr` prints for a token `main_control` is about
/// to execute (`print_cmd_chr`, tex.web:6355).
#[must_use]
pub fn trace_token(lexer: &Lexer, eqtb: &Eqtb, token: Token) -> String {
    match token {
        Token::Cs(cs) => trace_cs(lexer, eqtb, cs),
        Token::Char(c, cat) => describe_token(lexer, eqtb, Token::Char(c, cat)),
        // Neither marker reaches `main_control` in TeX; printing the token
        // is the least surprising thing to do if one ever does.
        Token::DontExpand | Token::Param(_) => show_token(lexer, eqtb, token),
    }
}

/// `print_cmd_chr` for a control sequence: the command its meaning stands
/// for, without the operand a scanner would read.
#[must_use]
pub fn trace_cs(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    let e = esc(eqtb);
    match eqtb.get(cs) {
        // `call: print("macro")`, `long_call: print_esc("long macro")`
        // and the outer variants (tex.web:23707).  The parameter text and
        // body belong to `\tracingmacros`, not here.
        Meaning::Macro(id) => {
            let m = eqtb.macro_(id);
            match (m.long, m.outer) {
                (true, true) => format!("{e}long{e}outer macro"),
                (true, false) => format!("{e}long macro"),
                (false, true) => format!("{e}outer macro"),
                (false, false) => String::from("macro"),
            }
        }
        // `undefined_cs: print("undefined")` (tex.web:23706): no escape.
        Meaning::Undefined => String::from("undefined"),
        Meaning::Relax => format!("{e}relax"),
        Meaning::Primitive(p) => {
            format!("{e}{}", String::from_utf8_lossy(p.name()))
        }
        Meaning::Count(i) if i >= ATTRIBUTE_BASE => {
            format!("{e}attribute{}", i - ATTRIBUTE_BASE)
        }
        Meaning::Count(i) => format!("{e}count{i}"),
        Meaning::Dimen(i) => format!("{e}dimen{i}"),
        Meaning::Font(f) => select_font(eqtb, f),
        Meaning::Char(c) => format!("{e}char\"{}", print_hex(c as u32)),
        Meaning::MathChar(m) => format!("{e}mathchar\"{}", print_hex(m)),
        Meaning::UMathChar(m) => print_umathchar(&e, m),
        Meaning::CharToken { ch, cat } => describe_token(lexer, eqtb, Token::Char(ch, cat)),
        Meaning::Toks(i) => format!("{e}toks{i}"),
        Meaning::Skip(i) => format!("{e}skip{i}"),
        Meaning::MuSkip(i) => format!("{e}muskip{i}"),
        Meaning::IntPar(p) => format!("{e}{}", String::from_utf8_lossy(p.name())),
        Meaning::DimenPar(p) => format!("{e}{}", String::from_utf8_lossy(p.name())),
        Meaning::GluePar(p) => format!("{e}{}", String::from_utf8_lossy(p.name())),
        Meaning::ToksPar(p) => format!("{e}{}", String::from_utf8_lossy(p.name())),
        Meaning::LuaCall { id, expandable } => {
            if expandable {
                format!("expandable luacall {id}")
            } else {
                format!("luacall {id}")
            }
        }
    }
}

/// A token, the way `print_cmd_chr` prints it (`tex.web:6355`).
///
/// This is what `\show` prints for a token that is not a control sequence,
/// where there is no `name=` part: `> the letter a.`
#[must_use]
pub fn describe_token(lexer: &Lexer, eqtb: &Eqtb, token: Token) -> String {
    match token {
        Token::Cs(_) | Token::Param(_) | Token::DontExpand => show_token(lexer, eqtb, token),
        Token::Char(c, cat) => {
            let ch = c;
            match cat {
                Catcode::BeginGroup => format!("begin-group character {ch}"),
                Catcode::EndGroup => format!("end-group character {ch}"),
                Catcode::MathShift => format!("math shift character {ch}"),
                Catcode::AlignTab => format!("alignment tab character {ch}"),
                Catcode::Parameter => format!("macro parameter character {ch}"),
                Catcode::Superscript => format!("superscript character {ch}"),
                Catcode::Subscript => format!("subscript character {ch}"),
                // `chr_cmd("blank space ")` prints the escape and then the
                // character, which for a space token is one more space.
                Catcode::Space => format!("blank space {ch}"),
                Catcode::Letter => format!("the letter {ch}"),
                Catcode::Other | Catcode::Active => format!("the character {ch}"),
                // `print_cmd_chr` has no case for these: the tokenizer never
                // hands them to the interpreter.
                Catcode::Escape
                | Catcode::EndLine
                | Catcode::Ignored
                | Catcode::Comment
                | Catcode::Invalid => String::from("[unknown command code!]"),
            }
        }
    }
}

/// The identifier a font is printed by: `print_esc(font_id_text(f))`
/// (tex.web:4879).
fn font_id(lexer: &Lexer, eqtb: &Eqtb, f: u16) -> String {
    let font = eqtb.font(f);
    match font.id {
        Some(cs) => sprint_cs(lexer, eqtb, cs),
        None => format!("{}{}", esc(eqtb), String::from_utf8_lossy(&font.name)),
    }
}

/// The value a slot holds now, in the form `show_value` renders.
#[must_use]
fn current_value(lexer: &Lexer, eqtb: &Eqtb, key: &SaveKey) -> AssignValue {
    match *key {
        SaveKey::Meaning(cs) => {
            let meaning = eqtb.get(cs);
            let body = match meaning {
                Meaning::Macro(id) => Some(eqtb.macro_(id).clone()),
                _ => None,
            };
            AssignValue::Meaning(meaning, body)
        }
        SaveKey::Catcode(ch) => {
            AssignValue::Catcode(u32::from(lexer.catcodes().get(ch).as_u8()))
        }
        SaveKey::Endlinechar => {
            AssignValue::Endlinechar(lexer.endlinechar().map_or(-1, i32::from))
        }
        SaveKey::Count(i) => AssignValue::Count(eqtb.count(i)),
        SaveKey::Dimen(i) => AssignValue::Dimen(eqtb.dimen(i)),
        SaveKey::IntPar(p) => AssignValue::IntPar(eqtb.int_par(p)),
        SaveKey::Code(kind, ch) => AssignValue::Code(eqtb.code(kind, ch)),
        SaveKey::Toks(i) => AssignValue::Toks(eqtb.toks(i).to_vec()),
        SaveKey::Skip(i) => AssignValue::Skip(eqtb.skip(i)),
        SaveKey::MuSkip(i) => AssignValue::MuSkip(eqtb.mu_skip(i)),
        SaveKey::DimenPar(p) => AssignValue::DimenPar(eqtb.dimen_par(p)),
        SaveKey::GluePar(p) => AssignValue::GluePar(eqtb.glue_par(p)),
        SaveKey::ToksPar(p) => AssignValue::ToksPar(eqtb.toks_par(p).to_vec()),
        SaveKey::ParShape => AssignValue::ParShape(eqtb.par_shape().len()),
        SaveKey::PenaltyArray(w) => {
            let arr = eqtb.penalty_array(w);
            AssignValue::PenaltyArray(w, arr.len(), arr.first().copied().unwrap_or(0))
        }
        SaveKey::MathFont(size, family) => AssignValue::MathFont(eqtb.math_font(size, family)),
        SaveKey::CurFont => AssignValue::CurFont(eqtb.cur_font()),
        SaveKey::Box(i) => AssignValue::Box(eqtb.box_register(i).cloned()),
    }
}

/// `show_eqtb` (tex.web:5444): the name and value of a slot in the table of
/// equivalents.  `\tracingrestores` prints it for a value a group put back,
/// and `\tracingassigns` for both sides of an assignment (etex.ch:5365,
/// `show_sa`).
#[must_use]
pub fn show_eqtb(lexer: &Lexer, eqtb: &Eqtb, key: &SaveKey) -> String {
    show_value(lexer, eqtb, key, &current_value(lexer, eqtb, key))
}

/// What `show_eqtb` prints for `value`, where the caller supplies the value
/// instead of reading it back from the table.  That is what lets the eqtb
/// report the old value of an assignment after it has already written the new
/// one.
#[must_use]
pub fn show_value(lexer: &Lexer, eqtb: &Eqtb, key: &SaveKey, value: &AssignValue) -> String {
    let esc = esc(eqtb);
    match (key, value) {
        (SaveKey::Meaning(cs), AssignValue::Meaning(meaning, body)) => format!(
            "{}={}",
            sprint_cs(lexer, eqtb, *cs),
            meaning_value_limited(lexer, eqtb, *meaning, body.as_ref())
        ),
        (SaveKey::Catcode(ch), AssignValue::Catcode(c)) => {
            format!("{esc}catcode{}={c}", *ch as i32)
        }
        (SaveKey::Endlinechar, AssignValue::Endlinechar(v)) => {
            format!("{esc}endlinechar={v}")
        }
        (SaveKey::Count(i), AssignValue::Count(v)) if *i >= ATTRIBUTE_BASE => {
            format!("{esc}attribute{}={v}", i - ATTRIBUTE_BASE)
        }
        (SaveKey::Count(i), AssignValue::Count(v)) => format!("{esc}count{i}={v}"),
        (SaveKey::Dimen(i), AssignValue::Dimen(v)) => {
            format!("{esc}dimen{i}={}pt", print_scaled(*v))
        }
        (SaveKey::IntPar(p), AssignValue::IntPar(v)) => {
            format!("{esc}{}={v}", String::from_utf8_lossy(p.name()))
        }
        (SaveKey::Code(kind, ch), AssignValue::Code(v)) => {
            format!("{esc}{}{}={v}", kind.name(), i32::from(*ch))
        }
        (SaveKey::Toks(i), AssignValue::Toks(list)) => {
            format!("{esc}toks{i}={}", show_tokens_limited(lexer, eqtb, list))
        }
        (SaveKey::Skip(i), AssignValue::Skip(g)) => {
            format!("{esc}skip{i}={}", print_glue(g))
        }
        (SaveKey::MuSkip(i), AssignValue::MuSkip(g)) => {
            format!("{esc}muskip{i}={}", print_mu_glue(g))
        }
        (SaveKey::DimenPar(p), AssignValue::DimenPar(v)) => {
            format!("{esc}{}={}pt", String::from_utf8_lossy(p.name()), print_scaled(*v))
        }
        (SaveKey::GluePar(p), AssignValue::GluePar(g)) => {
            let spec = if p.is_mu() {
                print_mu_glue(g)
            } else {
                print_glue(g)
            };
            format!("{esc}{}={spec}", String::from_utf8_lossy(p.name()))
        }
        (SaveKey::ToksPar(p), AssignValue::ToksPar(list)) => format!(
            "{esc}{}={}",
            String::from_utf8_lossy(p.name()),
            show_tokens_limited(lexer, eqtb, list)
        ),
        (SaveKey::ParShape, AssignValue::ParShape(n)) => format!("{esc}parshape={n}"),
        (SaveKey::PenaltyArray(w), AssignValue::PenaltyArray(_, n, first)) => {
            let name = String::from_utf8_lossy(w.name());
            if *n == 0 {
                format!("{esc}{name}=0")
            } else {
                let mut text = format!("{esc}{name}={n} {first}");
                if *n > 1 {
                    text.push_str(&format!("{esc}ETC."));
                }
                text
            }
        }
        (SaveKey::MathFont(size, family), AssignValue::MathFont(f)) => {
            let table = match size {
                MathSize::Text => "textfont",
                MathSize::Script => "scriptfont",
                MathSize::ScriptScript => "scriptscriptfont",
            };
            format!("{esc}{table}{family}={}", font_id(lexer, eqtb, *f))
        }
        (SaveKey::CurFont, AssignValue::CurFont(f)) => {
            format!("current font={}", font_id(lexer, eqtb, *f))
        }
        (SaveKey::Box(i), AssignValue::Box(b)) => {
            let value = crate::show::Printer::new(lexer, eqtb).box_value(b.as_ref());
            format!("{esc}box{i}={value}")
        }
        // The key and the value always agree; this arm keeps the match total.
        _ => String::new(),
    }
}

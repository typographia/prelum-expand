//! Printing: the inverse of the scanners.
//!
//! `print_scaled` lives in `prelum_box` because the SVG writer needs it too;
//! this module re-uses it.  `print_cs` (`tex.web:5598`), `sprint_cs`
//! (`tex.web:5623`), `show_token_list` (`tex.web:6261`) and the parts of
//! `print_cmd_chr` (`tex.web:6355`) that `\show` needs.
//!
//! Everything here returns a `String` rather than writing to a file: the only
//! consumer is the transcript, and a `String` is what a test can compare.

use crate::eqtb::{Eqtb, Glue, IntPar, Meaning};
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
    let mut out = esc(eqtb);
    out.push_str(&String::from_utf8_lossy(lexer.interner().name(cs)));
    out
}

/// The text `\meaning` inserts: `print_meaning` (`tex.web:6323`) without the
/// line break that `\show` prints.  `print_ln` writes nothing when the
/// selector is a string (`tex.web:1473`), so the newline after a macro's
/// header is the only difference between the two forms.
#[must_use]
pub fn meaning_inline(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    let mut text = meaning(lexer, eqtb, cs);
    if let Some(i) = text.find('\n') {
        text.remove(i);
    }
    text
}
/// `print_cs` (`tex.web:5598`): the name, followed by a space when it is a
/// name of two or more characters, or a one-character name whose character is
/// a letter.  The space is what makes `\message{\count0}` print `\count 0`
/// rather than `\count0`.
#[must_use]
pub fn print_cs(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    let name = lexer.interner().name(cs);
    let mut out = sprint_cs(lexer, eqtb, cs);
    let spaced = match name {
        [c] => lexer.catcodes().get(*c) == Catcode::Letter,
        _ => true,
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
            out.push(char::from(c));
            out.push(char::from(c));
            out
        }
        Token::Char(c, _) => print_char_with(eqtb, c),
    }
}

/// `print_char` (tex.web:1483) with `\newlinechar` in view: a character
/// equal to it ends the line instead of printing (tex.web:1485).  LaTeX sets
/// `\newlinechar` to 10 and writes `^^J` in its error messages, which is how
/// a one-line `\PackageError` becomes several lines in the log.
#[must_use]
pub fn print_char_with(eqtb: &Eqtb, c: u8) -> String {
    if eqtb.int_par(IntPar::NewLineChar) == i32::from(c) {
        return String::from("\n");
    }
    print_char(c)
}

/// `print_char` as the transcript shows it (tex.web:1483): a character with
/// no visible glyph is written in TeX's `^^` notation, so byte 128 is
/// `^^80` and byte 200 is `^^c8`.
#[must_use]
pub fn print_char(c: u8) -> String {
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

/// The meaning of a control sequence, the way `print_meaning` and
/// `print_cmd_chr` print it after the `=` of `\show`.
///
/// A macro prints its parameter text, then `->` (the `end_match` token,
/// `tex.web:6290`), then its body — all on the line after `macro:`.
#[must_use]
pub fn meaning(lexer: &Lexer, eqtb: &Eqtb, cs: Cs) -> String {
    match eqtb.get(cs) {
        Meaning::Undefined => String::from("undefined"),
        Meaning::Relax => format!("{}relax", esc(eqtb)),
        Meaning::Macro(id) => {
            let m = eqtb.macro_(id);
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
            for token in &m.param_text {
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
        Meaning::Char(c) => format!("{}char\"{}", esc(eqtb), print_hex(u32::from(c))),
        Meaning::MathChar(m) => {
            format!("{}mathchar\"{}", esc(eqtb), print_hex(u32::from(m)))
        }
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
        Meaning::Font(f) => {
            let font = eqtb.font(f);
            let name = String::from_utf8_lossy(&font.name).into_owned();
            // `print_cmd_chr` (tex.web:23423) appends the size when the font
            // is used at one other than its design size.  expl3's intarray is
            // a font used at a few scaled points, and it recognises its own
            // tables by looking for this suffix, so the distinction is load
            // bearing rather than cosmetic.
            match font.metrics.as_ref() {
                Some(metrics) if font.size != metrics.design_size() => {
                    format!("select font {name} at {}pt", print_scaled(font.size))
                }
                _ => format!("select font {name}"),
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
            let ch = char::from(c);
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

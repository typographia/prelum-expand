//! The main loop.
//!
//! `main_control` (`tex.web:20034`): read an expanded token, and if it is a
//! primitive, execute it.  This is the top of L1 and it will grow upwards — the
//! mode stack, the paragraph builder and `\\shipout` all attach here — but what
//! it does now is what trip.tex needs before it needs boxes: assignments,
//! definitions, conditionals, and `\\catcode`.
//!
//! A primitive that is not implemented **stops the run** rather than being
//! skipped.  Skipping would mean guessing its arity, and a wrong guess corrupts
//! the stream silently; stopping makes the frontier a fact instead of a guess.

use crate::diag::{Diagnostic, DiagnosticKind};
use crate::eqtb::{Meaning, Undo, REGISTERS};
use crate::expand::{DefKind, Expander};
use prelum_input::{Catcode, CatcodeTable, Cs, Source, SourceSpan, Spanned, Token};

/// Why the loop stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    EndOfInput,
    /// The first primitive this engine does not implement.
    Unsupported(Cs),
}

/// The unit at the end of a dimension.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unit {
    /// `sp`: the number is already in scaled points, and any fraction is lost.
    Sp,
    /// A conversion ratio: so many scaled points per unit, as num/denom.
    Ratio(i64, i64),
}

/// Which branch of a conditional we are in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cond {
    /// Executing.
    True,
    /// Skipping the rest of this branch.
    Skipping,
}

/// Integer parameters that are not registers.
struct Params {
    defaulthyphenchar: i32,
    defaultskewchar: i32,
    /// `\\badness`: the badness of the last paragraph line.  Nothing builds
    /// paragraphs yet, so it is zero — which is what it is at top level in TeX.
    badness: i32,
}

/// The primitives this loop knows, resolved to ids once.
#[derive(Clone, Copy)]
struct Prims {
    catcode: Cs,
    endlinechar: Cs,
    defaulthyphenchar: Cs,
    defaultskewchar: Cs,
    badness: Cs,
    def: Cs,
    gdef: Cs,
    xdef: Cs,
    let_: Cs,
    global: Cs,
    long: Cs,
    outer: Cs,
    begingroup: Cs,
    endgroup: Cs,
    ifx: Cs,
    ifnum: Cs,
    iftrue: Cs,
    iffalse: Cs,
    else_: Cs,
    fi: Cs,
    immediate: Cs,
    count: Cs,
    dimen: Cs,
    countdef: Cs,
    dimendef: Cs,
    fontdimen: Cs,
}

impl Prims {
    fn new(ex: &mut Expander) -> Self {
        let mut i = |name: &[u8]| ex.lexer_mut().interner_mut().intern_multi(name);
        Self {
            catcode: i(b"catcode"),
            endlinechar: i(b"endlinechar"),
            defaulthyphenchar: i(b"defaulthyphenchar"),
            defaultskewchar: i(b"defaultskewchar"),
            badness: i(b"badness"),
            def: i(b"def"),
            gdef: i(b"gdef"),
            xdef: i(b"xdef"),
            let_: i(b"let"),
            global: i(b"global"),
            long: i(b"long"),
            outer: i(b"outer"),
            begingroup: i(b"begingroup"),
            endgroup: i(b"endgroup"),
            ifx: i(b"ifx"),
            ifnum: i(b"ifnum"),
            iftrue: i(b"iftrue"),
            iffalse: i(b"iffalse"),
            else_: i(b"else"),
            fi: i(b"fi"),
            immediate: i(b"immediate"),
            count: i(b"count"),
            dimen: i(b"dimen"),
            countdef: i(b"countdef"),
            dimendef: i(b"dimendef"),
            fontdimen: i(b"fontdimen"),
        }
    }
}

/// The engine, as far as it exists.
pub struct Interpreter {
    ex: Expander,
    p: Prims,
    params: Params,
    cond: Vec<Cond>,
    tokens: Vec<Token>,
    diags: Vec<Diagnostic>,
    stop: Option<Stop>,
    /// Whether the last scan_int ended by dropping a space (tex.web:8770).
    /// scan_dimen needs it: a space ends a number, so no point may follow.
    int_ended_on_space: bool,
}

impl Interpreter {
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        let mut ex = Expander::new(catcodes);
        let p = Prims::new(&mut ex);
        // \nullfont exists before any \font runs (tex.web:10784).
        let nullfont = ex.lexer_mut().interner_mut().intern_multi(b"nullfont");
        ex.eqtb_mut().set(nullfont, Meaning::Font(0), true);
        Self {
            ex,
            p,
            params: Params {
                defaulthyphenchar: 0,
                defaultskewchar: -1,
                badness: 0,
            },
            cond: Vec::new(),
            tokens: Vec::new(),
            diags: Vec::new(),
            stop: None,
            int_ended_on_space: false,
        }
    }

    pub fn push_source(&mut self, source: Box<dyn Source>) {
        self.ex.push_source(source);
    }

    #[must_use]
    pub fn expander(&self) -> &Expander {
        &self.ex
    }

    pub fn expander_mut(&mut self) -> &mut Expander {
        &mut self.ex
    }

    /// The non-primitive tokens the loop has read, in order.
    #[must_use]
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diags
    }

    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diags)
    }

    #[must_use]
    pub fn stop(&self) -> Option<Stop> {
        self.stop
    }

    /// Conditionals opened and not yet closed.
    #[must_use]
    pub fn conditional_depth(&self) -> usize {
        self.cond.len()
    }

    /// Run until the input ends or an unimplemented primitive appears.
    pub fn run(&mut self) -> Stop {
        loop {
            let Some(token) = self.ex.next_expanded() else {
                self.stop = Some(Stop::EndOfInput);
                return Stop::EndOfInput;
            };
            match token {
                Token::Cs(cs) => {
                    if !self.execute(cs) {
                        self.stop = Some(Stop::Unsupported(cs));
                        return Stop::Unsupported(cs);
                    }
                }
                // A group is a *catcode*, not a character: \catcode`a=1
                // makes a begin-group token out of a.
                Token::Char(_, Catcode::BeginGroup) => self.ex.begin_group(),
                Token::Char(_, Catcode::EndGroup) => {
                    let undos = self.ex.end_group();
                    match undos {
                        Some(u) => self.apply(u),
                        None => self.diag(DiagnosticKind::ExtraBrace),
                    }
                }
                other => self.tokens.push(other),
            }
        }
    }

    /// Execute one primitive.  `false` means it is not implemented.
    fn execute(&mut self, cs: Cs) -> bool {
        let p = self.p;
        // A meaning set by \let or \countdef takes precedence over a primitive
        // of the same name: \let\count=\relax has to silence it.
        match self.ex.eqtb().get(cs) {
            Meaning::Count(i) => {
                self.do_count_assign(i);
                return true;
            }
            Meaning::Dimen(i) => {
                self.do_dimen_assign(i);
                return true;
            }
            Meaning::Relax => return true,
            _ => {}
        }
        if cs == p.immediate {
            return true;
        }
        if cs == self.ex.lexer().par_cs() {
            // A paragraph break with no paragraph builder: nothing observable.
            return true;
        }
        if cs == p.count {
            self.do_count();
        } else if cs == p.dimen {
            self.do_dimen();
        } else if cs == p.countdef {
            self.do_countdef();
        } else if cs == p.dimendef {
            self.do_dimendef();
        } else if cs == p.fontdimen {
            self.do_fontdimen();
        } else if cs == p.catcode {
            self.do_catcode();
        } else if cs == p.endlinechar {
            self.do_endlinechar();
        } else if cs == p.defaulthyphenchar {
            let v = self.int_parameter();
            self.params.defaulthyphenchar = v;
        } else if cs == p.defaultskewchar {
            let v = self.int_parameter();
            self.params.defaultskewchar = v;
        } else if cs == p.def {
            self.ex.define(DefKind::Def);
        } else if cs == p.gdef {
            self.ex.define(DefKind::Gdef);
        } else if cs == p.xdef {
            self.ex.define(DefKind::Xdef);
        } else if cs == p.let_ {
            self.ex.let_();
        } else if cs == p.global {
            self.ex.set_global(true);
        } else if cs == p.long {
            self.ex.set_long(true);
        } else if cs == p.outer {
            self.ex.set_outer(true);
        } else if cs == p.begingroup {
            self.ex.begin_group();
        } else if cs == p.endgroup {
            match self.ex.end_group() {
                Some(u) => self.apply(u),
                None => self.diag(DiagnosticKind::UnbalancedConditional),
            }
        } else if cs == p.ifx {
            self.do_ifx();
        } else if cs == p.ifnum {
            self.do_ifnum();
        } else if cs == p.iftrue {
            self.cond.push(Cond::True);
        } else if cs == p.iffalse {
            self.condition(false);
        } else if cs == p.else_ {
            self.do_else();
        } else if cs == p.fi {
            if self.cond.pop().is_none() {
                self.diag(DiagnosticKind::UnbalancedConditional);
            }
        } else {
            return false;
        }
        true
    }

    fn apply(&mut self, undos: Vec<Undo>) {
        for undo in undos {
            match undo {
                Undo::Catcode(ch, cat) => self.ex.lexer_mut().catcodes_mut().set(ch, cat),
                Undo::Endlinechar(e) => self.ex.lexer_mut().set_endlinechar(e),
            }
        }
    }

    // ------------------------------------------------------------
    // Assignments
    // ------------------------------------------------------------

    fn do_catcode(&mut self) {
        let n = self.scan_int();
        self.maybe_equals();
        let v = self.scan_int();
        let ch = self.char_code(n);
        let Some(cat) = u8::try_from(v).ok().and_then(Catcode::from_u8) else {
            self.diag(DiagnosticKind::InvalidCatcode(v));
            return;
        };
        let old = self.ex.lexer().catcodes().get(ch);
        let global = self.ex.take_global();
        self.ex.eqtb_mut().assign_catcode(ch, old, global);
        self.ex.lexer_mut().catcodes_mut().set(ch, cat);
    }

    fn do_endlinechar(&mut self) {
        self.maybe_equals();
        let v = self.scan_int();
        let new = if (0..=255).contains(&v) {
            Some(v as u8)
        } else {
            None
        };
        let old = self.ex.lexer().endlinechar();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().assign_endlinechar(old, global);
        self.ex.lexer_mut().set_endlinechar(new);
    }

    fn int_parameter(&mut self) -> i32 {
        self.maybe_equals();
        self.scan_int()
    }

    /// A character code: `scan_char_num` (`tex.web:8629`).  Out of range is
    /// reported and becomes zero, as in TeX.
    fn char_code(&mut self, n: i32) -> u8 {
        if !(0..=255).contains(&n) {
            self.diag(DiagnosticKind::BadCharacterCode(n));
            return 0;
        }
        n as u8
    }

    fn maybe_equals(&mut self) {
        if let Some((token, span)) = self.next_raw() {
            if token != Token::Char(b'=', Catcode::Other) {
                self.ex.push_back((token, span));
            }
        }
    }

    // ------------------------------------------------------------
    // Conditionals
    // ------------------------------------------------------------

    fn do_ifx(&mut self) {
        let a = self.next_raw().map(|t| t.0);
        let b = self.next_raw().map(|t| t.0);
        let equal = match (a, b) {
            (Some(a), Some(b)) => self.same_meaning(a, b),
            _ => false,
        };
        self.condition(equal);
    }

    fn do_ifnum(&mut self) {
        let a = self.scan_int();
        let rel = self.next_raw().map(|t| t.0);
        let b = self.scan_int();
        let equal = match rel {
            Some(Token::Char(op, _)) => match op {
                b'<' => a < b,
                b'>' => a > b,
                b'=' => a == b,
                _ => false,
            },
            _ => false,
        };
        self.condition(equal);
    }

    fn condition(&mut self, taken: bool) {
        self.cond
            .push(if taken { Cond::True } else { Cond::Skipping });
        if !taken {
            self.skip_branch();
        }
    }

    /// Skip to the `\\else` of the conditional on top of the stack (execute
    /// the other branch) or to its `\\fi` (close it).
    fn skip_branch(&mut self) {
        let mut depth = 1;
        while let Some((token, _)) = self.ex.next_spanned() {
            if let Token::Cs(cs) = token {
                if cs == self.p.fi {
                    depth -= 1;
                    if depth == 0 {
                        self.cond.pop();
                        return;
                    }
                } else if cs == self.p.else_ && depth == 1 {
                    if let Some(top) = self.cond.last_mut() {
                        *top = Cond::True;
                    }
                    return;
                } else if self.is_if(cs) {
                    depth += 1;
                }
            }
        }
        self.diag(DiagnosticKind::UnbalancedConditional);
    }

    fn do_else(&mut self) {
        match self.cond.last() {
            // The branch that just ended was executed, so the other one is
            // skipped; skip_to_fi closes the conditional.
            Some(Cond::True) => self.skip_to_fi(),
            // Not reachable: a skipping conditional is consumed by
            // skip_branch, which stops at its else or its fi.
            Some(Cond::Skipping) => self.diag(DiagnosticKind::UnbalancedConditional),
            None => self.diag(DiagnosticKind::UnbalancedConditional),
        }
    }

    fn skip_to_fi(&mut self) {
        let mut depth = 1;
        while let Some((token, _)) = self.ex.next_spanned() {
            if let Token::Cs(cs) = token {
                if cs == self.p.fi {
                    depth -= 1;
                    if depth == 0 {
                        self.cond.pop();
                        return;
                    }
                } else if self.is_if(cs) {
                    depth += 1;
                }
            }
        }
        self.diag(DiagnosticKind::UnbalancedConditional);
    }

    fn is_if(&self, cs: Cs) -> bool {
        cs == self.p.ifx || cs == self.p.ifnum || cs == self.p.iftrue || cs == self.p.iffalse
    }

    fn same_meaning(&self, a: Token, b: Token) -> bool {
        match (a, b) {
            (Token::Char(c1, k1), Token::Char(c2, k2)) => c1 == c2 && k1 == k2,
            (Token::Cs(x), Token::Cs(y)) => self.ex.eqtb().get(x) == self.ex.eqtb().get(y),
            _ => false,
        }
    }

    // ------------------------------------------------------------
    // Registers
    // ------------------------------------------------------------

    /// The primitive \count<n>.
    fn do_count(&mut self) {
        let i = self.scan_register();
        self.do_count_assign(i);
    }

    /// Assign one integer register.  Aliases made by \countdef land here too.
    fn do_count_assign(&mut self, i: u16) {
        self.maybe_equals();
        let v = self.scan_int();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_count(i, v, global);
    }

    /// The primitive \dimen<n>.
    fn do_dimen(&mut self) {
        let i = self.scan_register();
        self.do_dimen_assign(i);
    }

    /// Assign one dimension register.
    fn do_dimen_assign(&mut self, i: u16) {
        self.maybe_equals();
        let v = self.scan_dimen();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_dimen(i, v, global);
    }

    /// \countdef\cs<n>: give \cs the meaning of \count<n>.
    fn do_countdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else { return };
        self.maybe_equals();
        let i = self.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Count(i), global);
    }

    /// \dimendef\cs<n>.
    fn do_dimendef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else { return };
        self.maybe_equals();
        let i = self.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Dimen(i), global);
    }

    /// scan_eight_bit_int (tex.web:8618): a register number.  Out of range is
    /// reported and becomes zero, as in TeX.
    fn scan_register(&mut self) -> u16 {
        let n = self.scan_int();
        if !(0..REGISTERS as i32).contains(&n) {
            self.diag(DiagnosticKind::BadRegisterCode(n));
            return 0;
        }
        n as u16
    }

    // ------------------------------------------------------------
    // Fonts
    // ------------------------------------------------------------

    /// \fontdimen<n><font>=<dimen> (tex.web:11249).
    fn do_fontdimen(&mut self) {
        let n = self.scan_int();
        let f = self.scan_font_ident();
        // The error, and any growth, happens before the dimension is scanned,
        // as in TeX: the parameter list can grow even if the value is bad.
        let slot = self.find_font_dimen(f, n);
        self.maybe_equals();
        let d = self.scan_dimen();
        if let Some(slot) = slot {
            self.ex.eqtb_mut().font_mut(f).params[slot] = d;
        }
    }

    /// find_font_dimen (tex.web:11255): the parameter slot, or None after an
    /// error.  Only the last font loaded may be given more parameters; every
    /// other font reports how many it has.
    fn find_font_dimen(&mut self, f: u16, n: i32) -> Option<usize> {
        let count = self.ex.eqtb().font(f).params.len();
        let is_last = usize::from(f) + 1 == self.ex.eqtb().font_count();
        if n <= 0 || (n as usize > count && !is_last) {
            let name = String::from_utf8_lossy(&self.ex.eqtb().font(f).name).into_owned();
            self.diag(DiagnosticKind::FontDimenOutOfRange {
                name,
                params: count,
            });
            return None;
        }
        if n as usize > count {
            self.ex.eqtb_mut().font_mut(f).params.resize(n as usize, 0);
        }
        Some(n as usize - 1)
    }

    /// scan_font_ident (tex.web:11210): a control sequence whose meaning is a
    /// font.  Anything else is reported, put back, and becomes the null font.
    fn scan_font_ident(&mut self) -> u16 {
        let Some((token, span)) = self.next_raw() else {
            self.diag(DiagnosticKind::MissingFontIdentifier);
            return 0;
        };
        if let Token::Cs(cs) = token {
            if let Meaning::Font(f) = self.ex.eqtb().get(cs) {
                return f;
            }
        }
        self.ex.push_back((token, span));
        self.diag(DiagnosticKind::MissingFontIdentifier);
        0
    }

    // ------------------------------------------------------------
    // Scanning
    // ------------------------------------------------------------

    /// The next token, not expanded, with spaces skipped (`get_token`).
    fn next_raw(&mut self) -> Option<Spanned> {
        loop {
            let token = self.ex.next_spanned()?;
            if token.0 == Token::Char(b' ', Catcode::Space) {
                continue;
            }
            return Some(token);
        }
    }

    /// `scan_int` (`tex.web:8707`).  An error yields zero: TeX reports the
    /// error and continues with 0 (`tex.web:8803`), which is what makes
    /// \countdef\countz with no number mean \count0.
    fn scan_int(&mut self) -> i32 {
        self.scan_int_opt().unwrap_or(0)
    }

    /// `scan_int`, distinguishing a missing number from a scanned zero.
    fn scan_int_opt(&mut self) -> Option<i32> {
        let p = self.p;
        self.int_ended_on_space = false;
        let (mut token, mut span) = self.next_raw()?;
        let mut sign = 1i32;
        loop {
            match token {
                Token::Char(b'-', _) => sign = -sign,
                Token::Char(b'+', _) => {}
                _ => break,
            }
            let next = self.next_raw()?;
            token = next.0;
            span = next.1;
        }
        match token {
            Token::Char(b'`', _) => {
                let (t, _) = self.next_raw()?;
                let code = match t {
                    Token::Char(c, _) => c,
                    Token::Cs(cs) => match self.single_char(cs) {
                        Some(c) => c,
                        None => {
                            self.diag(DiagnosticKind::MissingNumber);
                            return None;
                        }
                    },
                    _ => {
                        self.diag(DiagnosticKind::MissingNumber);
                        return None;
                    }
                };
                Some(sign * i32::from(code))
            }
            Token::Char(c, _) if c.is_ascii_digit() => {
                let mut n = i32::from(c - b'0');
                // The terminator is read once and then either backed up or, if
                // it is a space, dropped (`tex.web:8770`).  Dropping matters:
                // in \catcode`z=13 z the space ends the number, so the
                // following z is digested *after* the assignment and is
                // therefore active.  Backing the space up would leave the
                // tokenizer in mid_line and the z would keep its old catcode.
                while let Some((t, sp)) = self.ex.next_spanned() {
                    match t {
                        Token::Char(d, _) if d.is_ascii_digit() => {
                            n = n.saturating_mul(10).saturating_add(i32::from(d - b'0'));
                        }
                        Token::Char(b' ', Catcode::Space) => {
                            self.int_ended_on_space = true;
                            break;
                        }
                        _ => {
                            self.ex.push_back((t, sp));
                            break;
                        }
                    }
                }
                Some(sign * n)
            }
            Token::Cs(cs) if cs == p.catcode => {
                let v = self.scan_int();
                if !(0..=255).contains(&v) {
                    self.diag(DiagnosticKind::MissingNumber);
                    return None;
                }
                Some(i32::from(self.ex.lexer().catcodes().get(v as u8).as_u8()))
            }
            Token::Cs(cs) if cs == p.badness => Some(self.params.badness),
            _ => {
                self.ex.push_back((token, span));
                self.diag(DiagnosticKind::MissingNumber);
                None
            }
        }
    }

    /// scan_dimen (tex.web:8843): a decimal number and a unit, or an internal
    /// dimension.  mu, fil and true are not modelled: they need muglue and the
    /// magnification ratio.
    fn scan_dimen(&mut self) -> i32 {
        let mut negative = false;
        let Some((mut token, mut span)) = self.next_raw() else {
            self.diag(DiagnosticKind::MissingNumber);
            return 0;
        };
        loop {
            match token {
                Token::Char(b'-', _) => negative = !negative,
                Token::Char(b'+', _) => {}
                _ => break,
            }
            let Some(next) = self.next_raw() else {
                self.diag(DiagnosticKind::MissingNumber);
                return 0;
            };
            token = next.0;
            span = next.1;
        }

        // An internal dimension: a register, or \dimen<n>.
        if let Token::Cs(cs) = token {
            let internal = match self.ex.eqtb().get(cs) {
                Meaning::Dimen(i) => Some(self.ex.eqtb().dimen(i)),
                _ if cs == self.p.dimen => {
                    let i = self.scan_register();
                    Some(self.ex.eqtb().dimen(i))
                }
                _ => None,
            };
            if let Some(v) = internal {
                return apply_sign(v, negative);
            }
        }
        self.ex.push_back((token, span));

        // The integer part, then an optional fraction.  A space ends the
        // number for good: scan_int drops it, so no point may follow.
        let mut cur_val = i64::from(self.scan_int());
        let mut f = 0i64;
        if !self.int_ended_on_space {
            if let Some((t, sp)) = self.ex.next_spanned() {
                if t == Token::Char(b'.', Catcode::Other) {
                    f = self.scan_fraction();
                } else {
                    self.ex.push_back((t, sp));
                }
            }
        }

        // Units.  pt needs no conversion, sp discards the fraction.
        let v = match self.scan_unit() {
            Unit::Sp => cur_val,
            Unit::Ratio(num, denom) => {
                let (q, r) = xn_over_d(cur_val, num, denom);
                cur_val = q;
                f = (num * f + UNITY * r) / denom;
                cur_val += f / UNITY;
                f %= UNITY;
                cur_val * UNITY + f
            }
        };
        if v > i64::from(MAX_DIMEN) {
            self.diag(DiagnosticKind::DimensionTooLarge);
            return apply_sign(MAX_DIMEN, negative);
        }
        apply_sign(v as i32, negative)
    }

    /// The digits after the decimal point (tex.web:8896), as a fraction in
    /// 0..65536.
    fn scan_fraction(&mut self) -> i64 {
        let mut digits = Vec::new();
        while let Some((t, sp)) = self.ex.next_spanned() {
            match t {
                Token::Char(d, _) if d.is_ascii_digit() => {
                    if digits.len() < 17 {
                        digits.push(d - b'0');
                    }
                }
                Token::Char(b' ', Catcode::Space) => break,
                _ => {
                    self.ex.push_back((t, sp));
                    break;
                }
            }
        }
        round_decimals(&digits)
    }

    /// The unit after a dimension (tex.web:9013).
    fn scan_unit(&mut self) -> Unit {
        if self.scan_keyword(b"pt") {
            return Unit::Ratio(1, 1);
        }
        if self.scan_keyword(b"in") {
            return Unit::Ratio(7227, 100);
        }
        if self.scan_keyword(b"pc") {
            return Unit::Ratio(12, 1);
        }
        if self.scan_keyword(b"cm") {
            return Unit::Ratio(7227, 254);
        }
        if self.scan_keyword(b"mm") {
            return Unit::Ratio(7227, 2540);
        }
        if self.scan_keyword(b"bp") {
            return Unit::Ratio(7227, 7200);
        }
        if self.scan_keyword(b"dd") {
            return Unit::Ratio(1238, 1157);
        }
        if self.scan_keyword(b"cc") {
            return Unit::Ratio(14856, 1157);
        }
        if self.scan_keyword(b"sp") {
            return Unit::Sp;
        }
        self.diag(DiagnosticKind::IllegalUnit);
        Unit::Ratio(1, 1)
    }

    /// scan_keyword (tex.web:10903): match a keyword made of letters,
    /// case-insensitively, and put it back if it does not match.
    fn scan_keyword(&mut self, kw: &[u8]) -> bool {
        let mut read: Vec<(u8, SourceSpan)> = Vec::with_capacity(kw.len());
        for _ in 0..kw.len() {
            let Some((t, sp)) = self.ex.next_spanned() else {
                break;
            };
            match t {
                Token::Char(c, Catcode::Letter) => read.push((c, sp)),
                _ => {
                    self.ex.push_back((t, sp));
                    break;
                }
            }
        }
        let matched = read.len() == kw.len()
            && read
                .iter()
                .zip(kw)
                .all(|((c, _), k)| c.to_ascii_lowercase() == *k);
        if matched {
            return true;
        }
        let back = read
            .into_iter()
            .map(|(c, sp)| (Token::Char(c, Catcode::Letter), sp))
            .collect();
        self.ex.push_back_all(back);
        false
    }

    /// The character code of a single-character control sequence: what
    /// \catcode`\@ and \catcode`\^^@ ask for.
    fn single_char(&self, cs: Cs) -> Option<u8> {
        match self.ex.lexer().interner().name(cs) {
            [c] => Some(*c),
            _ => None,
        }
    }

    fn diag(&mut self, kind: DiagnosticKind) {
        let span = self.ex.lexer().span();
        self.diag_at(kind, span);
    }

    fn diag_at(&mut self, kind: DiagnosticKind, span: SourceSpan) {
        self.diags.push(Diagnostic { kind, span });
    }
}

// ------------------------------------------------------------
// Fixed point
// ------------------------------------------------------------

/// 2^16 scaled points per point (\`unity\`, \`tex.web:2177\`).
const UNITY: i64 = 65536;
/// 2^17, the accumulator step in \`round_decimals\` (\`two\`, \`tex.web:2178\`).
const TWO: i64 = 131_072;
/// The largest dimension TeX will produce (\`max_dimen\`).
const MAX_DIMEN: i32 = (1 << 30) - 1;

/// \`round_decimals\` (\`tex.web:2189\`): k decimal digits as a fraction in
/// 0..65536, correctly rounded.
fn round_decimals(digits: &[u8]) -> i64 {
    let mut a: i64 = 0;
    for &d in digits.iter().rev() {
        a = (a + i64::from(d) * TWO) / 10;
    }
    (a + 1) / 2
}

/// \`xn_over_d\` (\`tex.web:2299\`): x*n/d and its remainder.  WEB splits the
/// product to stay inside 32 bits; i64 makes that unnecessary.
fn xn_over_d(x: i64, n: i64, d: i64) -> (i64, i64) {
    let p = x * n;
    (p / d, p % d)
}

fn apply_sign(v: i32, negative: bool) -> i32 {
    if negative {
        -v
    } else {
        v
    }
}

// PORT STATUS: confidence=medium todos=0 spec=spec/interp.allium

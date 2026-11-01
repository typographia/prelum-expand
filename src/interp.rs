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
use crate::eqtb::Undo;
use crate::expand::{DefKind, Expander};
use prelum_input::{Catcode, CatcodeTable, Cs, Source, SourceSpan, Spanned, Token};

/// Why the loop stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    EndOfInput,
    /// The first primitive this engine does not implement.
    Unsupported(Cs),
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
    relax: Cs,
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
            relax: i(b"relax"),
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
}

impl Interpreter {
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        let mut ex = Expander::new(catcodes);
        let p = Prims::new(&mut ex);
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
        if cs == p.relax || cs == p.immediate {
            return true;
        }
        if cs == self.ex.lexer().par_cs() {
            // A paragraph break with no paragraph builder: nothing observable.
            return true;
        }
        if cs == p.catcode {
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
        let Some(n) = self.scan_int() else { return };
        self.maybe_equals();
        let Some(v) = self.scan_int() else { return };
        if !(0..=255).contains(&n) {
            self.diag(DiagnosticKind::MissingNumber);
            return;
        }
        let Some(cat) = Catcode::from_u8(v as u8) else {
            self.diag(DiagnosticKind::InvalidCatcode(v));
            return;
        };
        let ch = n as u8;
        let old = self.ex.lexer().catcodes().get(ch);
        let global = self.ex.take_global();
        self.ex.eqtb_mut().assign_catcode(ch, old, global);
        self.ex.lexer_mut().catcodes_mut().set(ch, cat);
    }

    fn do_endlinechar(&mut self) {
        self.maybe_equals();
        let Some(v) = self.scan_int() else { return };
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
        self.scan_int().unwrap_or(0)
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
        let equal = match (a, b, rel) {
            (Some(a), Some(b), Some(Token::Char(op, _))) => match op {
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

    /// `scan_int` (`tex.web:8707`): a sign, decimal digits, a backtick
    /// character code, or an internal integer.  The `"` (hex) and `'` (octal)
    /// prefixes are not implemented yet.
    fn scan_int(&mut self) -> Option<i32> {
        let p = self.p;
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
                        Token::Char(b' ', Catcode::Space) => break,
                        _ => {
                            self.ex.push_back((t, sp));
                            break;
                        }
                    }
                }
                Some(sign * n)
            }
            Token::Cs(cs) if cs == p.catcode => {
                let v = self.scan_int()?;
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

// PORT STATUS: confidence=medium todos=0 spec=spec/interp.allium

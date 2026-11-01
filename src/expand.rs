//! The expansion loop.
//!
//! `get_x_token` (`tex.web:7704`) plus `scan_def` (`tex.web:12196`): read a
//! token, and if it is a macro, push its body and read again.  The loop stops at
//! the first token that cannot expand, which is what the interpreter executes.
//!
//! Assignments are *not* executed here — the driver calls `define`, `let_`,
//! `begin_group` when it sees the corresponding primitive.  That keeps the layer
//! boundary where `docs/01-architecture.md` puts it: the expander knows how to
//! scan a definition, the interpreter decides when one happens.

use crate::diag::{Diagnostic, DiagnosticKind};
use crate::eqtb::{Eqtb, Macro, MacroId, Meaning, Primitive, Undo};
use prelum_input::{Catcode, CatcodeTable, Cs, Lexer, Source, SourceSpan, Spanned, Token};

/// Which of the three definition commands was read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DefKind {
    /// `\\def`: local, body stored unexpanded.
    Def,
    /// `\\gdef`: global, body stored unexpanded.
    Gdef,
    /// `\\xdef`: global, body expanded as it is scanned.
    Xdef,
}

/// Tokens in, expanded tokens out.
pub struct Expander {
    lexer: Lexer,
    eqtb: Eqtb,
    diags: Vec<Diagnostic>,
    /// A pending `\\global`.
    global: bool,
    /// A pending `\\long`.
    long: bool,
    /// A pending `\\outer`.
    outer: bool,
    endcsname: Cs,
    /// Expansions performed since the last token was returned.  TeX has no such
    /// limit — it runs until memory is exhausted — but a self-reproducing macro
    /// must not hang the process.
    budget: u32,
}

/// How many expansions one token may cost before we give up.
const EXPANSION_BUDGET: u32 = 1_000_000;

impl Expander {
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        let mut lexer = Lexer::new(catcodes);
        let mut eqtb = Eqtb::new();
        for (name, primitive) in [
            (&b"expandafter"[..], Primitive::Expandafter),
            (&b"csname"[..], Primitive::Csname),
        ] {
            let cs = lexer.interner_mut().intern_multi(name);
            eqtb.set(cs, Meaning::Primitive(primitive), true);
        }
        // `\\relax` is always defined, and it is what `\\csname` gives an
        // undefined name (`tex.web:7866`).
        let relax = lexer.interner_mut().intern_multi(b"relax");
        eqtb.set(relax, Meaning::Relax, true);
        let endcsname = lexer.interner_mut().intern_multi(b"endcsname");
        Self {
            lexer,
            eqtb,
            diags: Vec::new(),
            global: false,
            long: false,
            outer: false,
            endcsname,
            budget: EXPANSION_BUDGET,
        }
    }

    pub fn push_source(&mut self, source: Box<dyn Source>) {
        self.lexer.push(source);
    }

    pub fn push_tokens(&mut self, list: Vec<Spanned>) {
        self.lexer.push_tokens(list);
    }

    #[must_use]
    pub fn lexer(&self) -> &Lexer {
        &self.lexer
    }

    pub fn lexer_mut(&mut self) -> &mut Lexer {
        &mut self.lexer
    }

    #[must_use]
    pub fn eqtb(&self) -> &Eqtb {
        &self.eqtb
    }

    pub fn eqtb_mut(&mut self) -> &mut Eqtb {
        &mut self.eqtb
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diags
    }

    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diags)
    }

    /// The control sequence `\\endcsname`, for comparing.
    #[must_use]
    pub fn endcsname_cs(&self) -> Cs {
        self.endcsname
    }

    /// The next token, unexpanded.
    pub fn next_token(&mut self) -> Option<Token> {
        self.lexer.next_token()
    }

    /// The next token after expansion: macro calls are performed, `\\csname` is
    /// resolved, and the first token that cannot expand is returned.
    pub fn next_expanded(&mut self) -> Option<Token> {
        loop {
            let token = self.lexer.next_token()?;
            let Token::Cs(cs) = token else {
                return Some(token);
            };
            match self.eqtb.get(cs) {
                Meaning::Macro(id) => self.call(id),
                Meaning::Primitive(Primitive::Expandafter) => self.expandafter(),
                Meaning::Primitive(Primitive::Csname) => self.csname(),
                _ => return Some(token),
            }
            if self.budget == 0 {
                let span = self.lexer.span();
                self.diags.push(Diagnostic {
                    kind: DiagnosticKind::ExpansionLimit,
                    span,
                });
                return None;
            }
            self.budget -= 1;
        }
    }

    /// The next token with its span.
    pub fn next_spanned(&mut self) -> Option<Spanned> {
        let token = self.lexer.next_token()?;
        Some((token, self.lexer.span()))
    }

    pub fn push_back(&mut self, token: Spanned) {
        self.lexer.push_tokens(vec![token]);
    }

    /// Push several tokens back, in the order given.
    ///
    /// `push_back` pushes one list per call, so calling it in a loop would
    /// reverse the tokens; this keeps them in one list.
    pub fn push_back_all(&mut self, tokens: Vec<Spanned>) {
        if !tokens.is_empty() {
            self.lexer.push_tokens(tokens);
        }
    }

    /// The next token, which must be a control sequence (`get_r_token`).
    pub fn scan_cs(&mut self) -> Option<Cs> {
        let (token, span) = self.next_nonspace()?;
        match token {
            Token::Cs(cs) => Some(cs),
            _ => {
                self.diag_at(DiagnosticKind::NotACommand, span);
                None
            }
        }
    }

    pub fn set_global(&mut self, on: bool) {
        self.global = on;
    }

    pub fn set_long(&mut self, on: bool) {
        self.long = on;
    }

    pub fn set_outer(&mut self, on: bool) {
        self.outer = on;
    }

    pub fn begin_group(&mut self) {
        self.eqtb.begin_group();
    }

    /// Close a group, returning the restorations the caller must apply (the
    /// catcode table and the endline character live in the tokenizer).
    pub fn end_group(&mut self) -> Option<Vec<Undo>> {
        self.eqtb.end_group()
    }

    /// Consume a pending `\\global`.
    pub fn take_global(&mut self) -> bool {
        std::mem::take(&mut self.global)
    }

    // ------------------------------------------------------------
    // Expansion
    // ------------------------------------------------------------

    fn call(&mut self, id: MacroId) {
        let param_text = self.eqtb.macro_(id).param_text.clone();
        let long = self.eqtb.macro_(id).long;
        let args = self.scan_arguments(&param_text, long);
        let body = self.eqtb.macro_(id).body.clone();
        let mut out = Vec::with_capacity(body.len());
        for (token, span) in body {
            match token {
                Token::Param(n) => {
                    if let Some(arg) = args.get(usize::from(n) - 1) {
                        out.extend(arg.iter().copied());
                    }
                }
                _ => out.push((token, span)),
            }
        }
        self.lexer.push_tokens(out);
    }

    /// `\\expandafter A B`: expand `B` once, then read `A`, then `B`'s
    /// expansion (`tex.web:7796`).
    fn expandafter(&mut self) {
        let Some(a) = self.next_spanned() else {
            let span = self.lexer.span();
            self.diags.push(Diagnostic {
                kind: DiagnosticKind::MissingToken,
                span,
            });
            return;
        };
        // Expanding B leaves the rest of its expansion on the input stack, so
        // pushing B's first token back and then A gives A, B, rest.
        let b = self.next_expanded().map(|t| (t, self.lexer.span()));
        if let Some(b) = b {
            self.push_back(b);
        }
        self.push_back(a);
    }

    /// `\\csname ... \\endcsname` (`tex.web:7856`): the name is hashed, and an
    /// undefined name is defined as `\\relax`.
    fn csname(&mut self) {
        let mut name = Vec::new();
        loop {
            let Some((token, span)) = self.next_spanned() else {
                self.diags.push(Diagnostic {
                    kind: DiagnosticKind::MissingEndCsname,
                    span: SourceSpan::SYNTHETIC,
                });
                break;
            };
            match token {
                Token::Cs(cs) if cs == self.endcsname => break,
                Token::Char(c, _) => name.push(c),
                other => self.diags.push(Diagnostic {
                    kind: DiagnosticKind::NotACharacter(other),
                    span,
                }),
            }
        }
        let cs = self.lexer.interner_mut().intern_multi(&name);
        if self.eqtb.get(cs) == Meaning::Undefined {
            self.eqtb.set(cs, Meaning::Relax, false);
        }
        let span = self.lexer.span();
        self.push_back((Token::Cs(cs), span));
    }

    // ------------------------------------------------------------
    // Arguments
    // ------------------------------------------------------------

    fn scan_arguments(&mut self, param_text: &[Token], long: bool) -> Vec<Vec<Spanned>> {
        let mut args = Vec::new();
        let mut i = 0;

        // Text before the first parameter is a delimiter that must match.
        let mut first_param = 0;
        while first_param < param_text.len() && !matches!(param_text[first_param], Token::Param(_))
        {
            first_param += 1;
        }
        if first_param > 0 {
            self.match_delimiter(&param_text[..first_param]);
            i = first_param;
        }

        while i < param_text.len() {
            if !matches!(param_text[i], Token::Param(_)) {
                i += 1;
                continue;
            }
            let mut end = i + 1;
            while end < param_text.len() && !matches!(param_text[end], Token::Param(_)) {
                end += 1;
            }
            let delim = &param_text[i + 1..end];
            let arg = if delim.is_empty() {
                self.scan_undelimited(long)
            } else {
                self.scan_delimited(delim, long)
            };
            args.push(arg);
            i = end;
        }
        args
    }

    fn next_nonspace(&mut self) -> Option<Spanned> {
        loop {
            let token = self.next_spanned()?;
            if token.0 == Token::Char(b' ', Catcode::Space) {
                continue;
            }
            return Some(token);
        }
    }

    /// One token, or one group with its braces stripped.
    fn scan_undelimited(&mut self, long: bool) -> Vec<Spanned> {
        let Some(token) = self.next_nonspace() else {
            self.diag(DiagnosticKind::MissingBrace);
            return Vec::new();
        };
        if matches!(token.0, Token::Char(_, Catcode::BeginGroup)) {
            return self.scan_group(long);
        }
        if self.is_par(token.0) && !long {
            self.diag_at(DiagnosticKind::ParagraphEnded, token.1);
            self.push_back(token);
            return Vec::new();
        }
        vec![token]
    }

    /// Everything up to the delimiter, at brace depth zero.
    fn scan_delimited(&mut self, delim: &[Token], long: bool) -> Vec<Spanned> {
        let Some(first) = self.next_nonspace() else {
            self.diag(DiagnosticKind::MissingBrace);
            return Vec::new();
        };
        if matches!(first.0, Token::Char(_, Catcode::BeginGroup)) {
            let arg = self.scan_group(long);
            self.match_delimiter(delim);
            return arg;
        }

        let mut arg = Vec::new();
        let mut depth = 0i32;
        let mut pending = Some(first);
        loop {
            let next = match pending.take() {
                Some(t) => Some(t),
                None => self.next_spanned(),
            };
            let Some((token, span)) = next else {
                self.diag(DiagnosticKind::DelimiterNotFound);
                return arg;
            };
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    depth += 1;
                    arg.push((token, span));
                }
                Token::Char(_, Catcode::EndGroup) => {
                    depth -= 1;
                    if depth < 0 {
                        self.diag_at(DiagnosticKind::ExtraBrace, span);
                    }
                    arg.push((token, span));
                }
                Token::Cs(cs) if cs == self.lexer.par_cs() && !long => {
                    self.diag_at(DiagnosticKind::ParagraphEnded, span);
                    self.push_back((token, span));
                    return arg;
                }
                _ if depth == 0 && token == delim[0] => {
                    let mut read = vec![(token, span)];
                    let mut matched = true;
                    for &d in &delim[1..] {
                        match self.next_spanned() {
                            Some(x) if x.0 == d => read.push(x),
                            Some(x) => {
                                read.push(x);
                                matched = false;
                                break;
                            }
                            None => {
                                matched = false;
                                break;
                            }
                        }
                    }
                    if matched {
                        return arg;
                    }
                    arg.extend(read);
                }
                _ => arg.push((token, span)),
            }
        }
    }

    /// A group, braces stripped.  `open` has already been consumed.
    fn scan_group(&mut self, long: bool) -> Vec<Spanned> {
        let mut inner = Vec::new();
        let mut depth = 1;
        while let Some((token, span)) = self.next_spanned() {
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    depth += 1;
                    inner.push((token, span));
                }
                Token::Char(_, Catcode::EndGroup) => {
                    depth -= 1;
                    if depth == 0 {
                        return inner;
                    }
                    inner.push((token, span));
                }
                Token::Cs(cs) if cs == self.lexer.par_cs() && !long => {
                    self.diag_at(DiagnosticKind::ParagraphEnded, span);
                    self.push_back((token, span));
                    return inner;
                }
                _ => inner.push((token, span)),
            }
        }
        self.diag(DiagnosticKind::MissingBrace);
        inner
    }

    fn match_delimiter(&mut self, delim: &[Token]) {
        for &expected in delim {
            match self.next_spanned() {
                Some((token, _)) if token == expected => {}
                Some((_, span)) => {
                    self.diag_at(DiagnosticKind::DelimiterNotFound, span);
                    return;
                }
                None => {
                    self.diag(DiagnosticKind::DelimiterNotFound);
                    return;
                }
            }
        }
    }

    fn is_par(&self, token: Token) -> bool {
        token == Token::Cs(self.lexer.par_cs())
    }

    // ------------------------------------------------------------
    // Assignments
    // ------------------------------------------------------------

    /// `\\def`, `\\gdef`, `\\xdef`: the primitive has already been read.
    pub fn define(&mut self, kind: DefKind) {
        let global = match kind {
            DefKind::Gdef | DefKind::Xdef => true,
            DefKind::Def => std::mem::take(&mut self.global),
        };
        let expand = kind == DefKind::Xdef;
        let long = std::mem::take(&mut self.long);
        let outer = std::mem::take(&mut self.outer);

        let Some((name, span)) = self.next_nonspace() else {
            self.diag(DiagnosticKind::NotACommand);
            return;
        };
        let Some(cs) = self.control_sequence_of(name) else {
            self.diag_at(DiagnosticKind::NotACommand, span);
            return;
        };

        let mut param_text = Vec::new();
        let mut next_parameter = 1u8;
        loop {
            let Some((token, span)) = self.next_spanned() else {
                self.diag(DiagnosticKind::MissingBrace);
                return;
            };
            match token {
                Token::Char(_, Catcode::BeginGroup) => break,
                Token::Char(_, Catcode::Parameter) => match self.next_spanned() {
                    Some((Token::Char(d, _), _)) if (b'1'..=b'9').contains(&d) => {
                        if d - b'0' != next_parameter {
                            self.diag_at(DiagnosticKind::IllegalParameter, span);
                        }
                        next_parameter = d - b'0' + 1;
                        param_text.push(Token::Param(d - b'0'));
                    }
                    _ => self.diag_at(DiagnosticKind::IllegalParameter, span),
                },
                other => param_text.push(other),
            }
        }

        let body = self.scan_body(expand);
        let id = self.eqtb.add_macro(Macro {
            param_text,
            body,
            long,
            outer,
        });
        self.eqtb.set(cs, Meaning::Macro(id), global);
    }

    /// Scan a macro body.  `expand` is true for `\\xdef`, whose body is
    /// expanded as it is stored.
    fn scan_body(&mut self, expand: bool) -> Vec<Spanned> {
        let mut body = Vec::new();
        let mut depth = 1;
        loop {
            let next = if expand {
                self.next_expanded().map(|t| (t, self.lexer.span()))
            } else {
                self.next_spanned()
            };
            let Some((token, span)) = next else { break };
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    depth += 1;
                    body.push((token, span));
                }
                Token::Char(_, Catcode::EndGroup) => {
                    depth -= 1;
                    if depth == 0 {
                        return body;
                    }
                    body.push((token, span));
                }
                Token::Char(_, Catcode::Parameter) => match self.next_spanned() {
                    // `##` is one literal `#` (`tex.web:12238`).
                    Some((Token::Char(c, Catcode::Parameter), _)) => {
                        body.push((Token::Char(c, Catcode::Parameter), span));
                    }
                    Some((Token::Char(d, _), _)) if (b'1'..=b'9').contains(&d) => {
                        body.push((Token::Param(d - b'0'), span));
                    }
                    other => {
                        self.diag_at(DiagnosticKind::IllegalParameter, span);
                        if let Some(x) = other {
                            body.push(x);
                        }
                    }
                },
                other => body.push((other, span)),
            }
        }
        self.diag(DiagnosticKind::MissingBrace);
        body
    }

    /// `\\let` (`tex.web:12435`).
    pub fn let_(&mut self) {
        let global = std::mem::take(&mut self.global);
        let Some((name, span)) = self.next_nonspace() else {
            self.diag(DiagnosticKind::NotACommand);
            return;
        };
        let Some(target) = self.control_sequence_of(name) else {
            self.diag_at(DiagnosticKind::NotACommand, span);
            return;
        };
        let mut source = self.next_nonspace();
        if matches!(source, Some((Token::Char(b'=', Catcode::Other), _))) {
            source = self.next_nonspace();
        }
        let Some((token, span)) = source else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let meaning = match token {
            Token::Cs(cs) => self.eqtb.get(cs),
            _ => {
                self.diag_at(DiagnosticKind::LetOfACharacter, span);
                Meaning::Undefined
            }
        };
        self.eqtb.set(target, meaning, global);
    }

    /// The control sequence a `\\def` or `\\let` names.
    fn control_sequence_of(&mut self, token: Token) -> Option<Cs> {
        match token {
            Token::Cs(cs) => Some(cs),
            Token::Char(c, Catcode::Letter | Catcode::Other | Catcode::Active) => {
                Some(self.lexer.interner_mut().intern_single(c))
            }
            _ => None,
        }
    }

    fn diag(&mut self, kind: DiagnosticKind) {
        let span = self.lexer.span();
        self.diag_at(kind, span);
    }

    fn diag_at(&mut self, kind: DiagnosticKind, span: SourceSpan) {
        self.diags.push(Diagnostic { kind, span });
    }
}

// PORT STATUS: confidence=medium todos=0 spec=spec/expand.allium

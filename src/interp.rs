//! The main loop.
//!
//! `main_control` (`tex.web:20034`): read an expanded token, and if it is a
//! primitive, execute it.  This is the top of L1 and it will grow upwards — the
//! mode stack, the paragraph builder and `\shipout` all attach here — but what
//! it does now is what trip.tex needs before it needs boxes: assignments,
//! definitions, conditionals, registers, fonts, and printing.
//!
//! Dispatch is by *meaning*, not by name: every primitive is a value in the
//! eqtb, so `\let\x=\count` gives `\x` the behaviour of `\count`, and
//! `\ifx\count\dimen` is false because the two meanings differ.
//!
//! A primitive that is not implemented **stops the run** rather than being
//! skipped.  Skipping would mean guessing its arity, and a wrong guess corrupts
//! the stream silently; stopping makes the frontier a fact instead of a guess.

use crate::diag::{Diagnostic, DiagnosticKind};
use crate::eqtb::{
    Code, DimenPar, Eqtb, Font, Glue, GluePar, IntPar, Interaction, MathSize, Meaning, Primitive,
    ToksPar, Undo,
};
use crate::expand::{
    add_glue, div_glue, mul_glue, mult_and_add, trap_zero_glue, x_over_n, DefKind, Expander, Value,
};
use crate::print;
use prelum_input::{Catcode, CatcodeTable, Cs, Source, SourceSpan, Spanned, Token};

/// Where `\font` finds a metric file.
///
/// The engine does no I/O of its own: the host supplies the bytes, so the same
/// core runs in a browser and in a test without a file system.
pub trait FontSource {
    /// The bytes of a TFM file, or `None` when there is no such file.
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>>;
}

/// The size a `\font` command asked for, before the design size is known.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SizeSpec {
    /// No `at` or `scaled`: the design size.
    Design,
    /// `at <dimen>`.
    At(i32),
    /// `scaled <n>`, a thousandth of the design size.
    Scaled(i32),
}

/// Which register command is running.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RegOp {
    Advance,
    Multiply,
    Divide,
}

impl RegOp {
    fn name(self) -> &'static str {
        match self {
            Self::Advance => "advance",
            Self::Multiply => "multiply",
            Self::Divide => "divide",
        }
    }
}

/// What kind of register a register command changes.  The kind decides the
/// scanner for the operand, so it is read from the register itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RegKind {
    Int,
    Dimen,
    Glue,
    Mu,
}

/// The place a register command writes: a numbered register or a named
/// parameter.  TeX's `do_register_command` accepts either, because both are
/// entries in the eqtb (tex.web:23108).
#[derive(Clone, Copy)]
enum Place {
    Count(u16),
    Dimen(u16),
    Skip(u16),
    MuSkip(u16),
    IntPar(IntPar),
    DimenPar(DimenPar),
    GluePar(GluePar),
}

impl Place {
    fn kind(self) -> RegKind {
        match self {
            Self::Count(_) | Self::IntPar(_) => RegKind::Int,
            Self::Dimen(_) | Self::DimenPar(_) => RegKind::Dimen,
            Self::Skip(_) | Self::GluePar(_) => RegKind::Glue,
            Self::MuSkip(_) => RegKind::Mu,
        }
    }

    // The accessor must agree with kind(); do_register_command picks the
    // accessor from kind(), so the other arms are an internal invariant.

    fn int(self, eqtb: &Eqtb) -> i32 {
        match self {
            Self::Count(i) => eqtb.count(i),
            Self::IntPar(p) => eqtb.int_par(p),
            _ => unreachable!("Place::kind chose the integer accessor"),
        }
    }

    fn set_int(self, eqtb: &mut Eqtb, v: i32, global: bool) {
        match self {
            Self::Count(i) => eqtb.set_count(i, v, global),
            Self::IntPar(p) => eqtb.set_int_par(p, v, global),
            _ => unreachable!("Place::kind chose the integer accessor"),
        }
    }

    fn dimen(self, eqtb: &Eqtb) -> i32 {
        match self {
            Self::Dimen(i) => eqtb.dimen(i),
            Self::DimenPar(p) => eqtb.dimen_par(p),
            _ => unreachable!("Place::kind chose the dimension accessor"),
        }
    }

    fn set_dimen(self, eqtb: &mut Eqtb, v: i32, global: bool) {
        match self {
            Self::Dimen(i) => eqtb.set_dimen(i, v, global),
            Self::DimenPar(p) => eqtb.set_dimen_par(p, v, global),
            _ => unreachable!("Place::kind chose the dimension accessor"),
        }
    }

    fn glue(self, eqtb: &Eqtb) -> Glue {
        match self {
            Self::Skip(i) => eqtb.skip(i),
            Self::MuSkip(i) => eqtb.mu_skip(i),
            Self::GluePar(p) => eqtb.glue_par(p),
            _ => unreachable!("Place::kind chose the glue accessor"),
        }
    }

    fn set_glue(self, eqtb: &mut Eqtb, g: Glue, global: bool) {
        match self {
            Self::Skip(i) => eqtb.set_skip(i, g, global),
            Self::MuSkip(i) => eqtb.set_mu_skip(i, g, global),
            Self::GluePar(p) => eqtb.set_glue_par(p, g, global),
            _ => unreachable!("Place::kind chose the glue accessor"),
        }
    }
}

/// One scalar register and its operand: `\advance` adds, `\multiply`
/// scales and `\divide` truncates (`tex.web:23160`).  `None` is
/// `arith_error`, which TeX reports as "Arithmetic overflow".
fn apply_arithmetic(op: RegOp, old: i32, v: i32) -> Option<i32> {
    match op {
        RegOp::Advance => Some(old.wrapping_add(v)),
        RegOp::Multiply => mult_and_add(v, old, 0),
        RegOp::Divide => x_over_n(old, v),
    }
}

/// Why the loop stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    EndOfInput,
    /// The first control sequence this engine does not implement.
    Unsupported(Cs),
}

/// Which font integer \hyphenchar and \skewchar write.
#[derive(Clone, Copy)]
enum FontInt {
    Hyphen,
    Skew,
}

/// The engine, as far as it exists.
pub struct Interpreter {
    ex: Expander,
    tokens: Vec<Token>,
    diags: Vec<Diagnostic>,
    /// What `\message` and `\show` have written, in order.  TeX writes to a
    /// terminal and a transcript file; one string is both, because the order is
    /// the only thing a test can check.
    transcript: String,
    stop: Option<Stop>,
    /// The one token saved by `\afterassignment` (tex.web:23464).  It is a
    /// single halfword, not a list, so a second `\afterassignment` replaces it.
    after_token: Option<Spanned>,
    /// Where `\font` reads metric files.
    font_source: Option<Box<dyn FontSource>>,
}

impl Interpreter {
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        let mut ex = Expander::new(catcodes);
        // \nullfont exists before any \font runs (tex.web:10784).
        let nullfont = ex.lexer_mut().interner_mut().intern_multi(b"nullfont");
        ex.eqtb_mut().set(nullfont, Meaning::Font(0), true);
        Self {
            ex,
            tokens: Vec::new(),
            diags: Vec::new(),
            transcript: String::new(),
            stop: None,
            after_token: None,
            font_source: None,
        }
    }

    pub fn push_source(&mut self, source: Box<dyn Source>) {
        self.ex.push_source(source);
    }

    /// Give `\font` a place to read metric files.
    pub fn set_font_source(&mut self, source: Box<dyn FontSource>) {
        self.font_source = Some(source);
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

    /// Everything `\message` and `\show` have written.
    #[must_use]
    pub fn transcript(&self) -> &str {
        &self.transcript
    }

    pub fn take_transcript(&mut self) -> String {
        std::mem::take(&mut self.transcript)
    }

    #[must_use]
    pub fn stop(&self) -> Option<Stop> {
        self.stop
    }

    /// Conditionals opened and not yet closed.
    #[must_use]
    pub fn conditional_depth(&self) -> usize {
        self.ex.conditional_depth()
    }

    /// Run until the input ends or an unimplemented control sequence appears.
    pub fn run(&mut self) -> Stop {
        loop {
            let Some(token) = self.ex.next_expanded() else {
                self.absorb();
                self.stop = Some(Stop::EndOfInput);
                return Stop::EndOfInput;
            };
            self.absorb();
            match token {
                Token::Cs(cs) => {
                    if !self.execute(cs) {
                        self.absorb();
                        self.stop = Some(Stop::Unsupported(cs));
                        return Stop::Unsupported(cs);
                    }
                    self.absorb();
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

    /// Execute one control sequence.  `false` means it has no meaning, and the
    /// run stops.
    ///
    /// The hook of `\afterassignment` sits at the end of the assignment cases
    /// of `main_control` (tex.web:23474), so it is taken here, after the
    /// assignment has been performed and not before.
    fn execute(&mut self, cs: Cs) -> bool {
        let assignment = self.is_assignment(cs);
        let ok = self.dispatch(cs);
        if assignment && ok {
            self.run_after_assignment();
        }
        ok
    }

    /// Whether this control sequence performs an assignment when executed.
    /// Prefix commands are not assignments: `\global` only sets a flag.
    fn is_assignment(&self, cs: Cs) -> bool {
        match self.ex.eqtb().get(cs) {
            Meaning::Font(_)
            | Meaning::Count(_)
            | Meaning::Dimen(_)
            | Meaning::Toks(_)
            | Meaning::Skip(_)
            | Meaning::MuSkip(_)
            | Meaning::ToksPar(_)
            | Meaning::IntPar(_)
            | Meaning::DimenPar(_)
            | Meaning::GluePar(_) => true,
            Meaning::Primitive(p) => matches!(
                p,
                Primitive::Catcode
                    | Primitive::Endlinechar
                    | Primitive::Def
                    | Primitive::Gdef
                    | Primitive::Edef
                    | Primitive::Xdef
                    | Primitive::Let
                    | Primitive::Count
                    | Primitive::Dimen
                    | Primitive::Countdef
                    | Primitive::Dimendef
                    | Primitive::Chardef
                    | Primitive::Mathchardef
                    | Primitive::Toks
                    | Primitive::Toksdef
                    | Primitive::Skip
                    | Primitive::Skipdef
                    | Primitive::Muskip
                    | Primitive::Muskipdef
                    | Primitive::Advance
                    | Primitive::Multiply
                    | Primitive::Divide
                    | Primitive::Fontdimen
                    | Primitive::Font
                    | Primitive::Textfont
                    | Primitive::Scriptfont
                    | Primitive::Scriptscriptfont
                    | Primitive::Errorstopmode
                    | Primitive::Scrollmode
                    | Primitive::Nonstopmode
                    | Primitive::Batchmode
                    | Primitive::Lccode
                    | Primitive::Uccode
                    | Primitive::Sfcode
                    | Primitive::Mathcode
                    | Primitive::Delcode
                    | Primitive::Hyphenchar
                    | Primitive::Skewchar
            ),
            _ => false,
        }
    }

    /// Put the token saved by `\afterassignment` back, if any (tex.web:23474).
    fn run_after_assignment(&mut self) {
        if let Some(token) = self.after_token.take() {
            self.ex.push_back(token);
        }
    }

    fn dispatch(&mut self, cs: Cs) -> bool {
        // A meaning set by \let, \countdef or \font takes precedence over a
        // primitive of the same name: \let\count=\relax has to silence it.
        match self.ex.eqtb().get(cs) {
            Meaning::Count(i) => {
                self.do_count_assign(i);
                true
            }
            Meaning::Dimen(i) => {
                self.do_dimen_assign(i);
                true
            }
            Meaning::Relax => true,
            // set_font (tex.web:22815): a font identifier selects the font.
            // Nothing is set in it yet, but the slot is an eqtb entry, so a
            // group restores it and \afterassignment fires.
            Meaning::Font(f) => {
                self.ex.eqtb_mut().set_cur_font(f);
                true
            }
            // A character made by \chardef or \mathchardef appends itself to
            // the current list, and there are no lists yet.
            Meaning::Char(_) | Meaning::MathChar(_) => true,
            // A token register used as a command is an assignment, never a
            // value: \the\toks0 is the way to read one.
            Meaning::Toks(i) => {
                self.do_toks_assign(i);
                true
            }
            // A glue register used as a command is an assignment too.
            Meaning::Skip(i) => {
                self.do_skip_assign(i);
                true
            }
            Meaning::MuSkip(i) => {
                self.do_mu_skip_assign(i);
                true
            }
            // A token parameter used as a command is an assignment.
            Meaning::ToksPar(p) => {
                self.do_toks_par_assign(p);
                true
            }
            // A named parameter is assigned in place, with its own scanner.
            Meaning::IntPar(p) => {
                self.do_int_par_assign(p);
                true
            }
            Meaning::DimenPar(p) => {
                self.do_dimen_par_assign(p);
                true
            }
            Meaning::GluePar(p) => {
                self.do_glue_par_assign(p);
                true
            }
            Meaning::Primitive(p) => self.primitive(p),
            // A macro arrives here only through `\noexpand`, which hands the
            // call to the main loop unexpanded (tex.web:7510).  Everything
            // else is performed by the expander.
            Meaning::Macro(id) => {
                self.ex.call_macro(id);
                true
            }
            Meaning::Undefined => false,
        }
    }

    fn primitive(&mut self, p: Primitive) -> bool {
        match p {
            Primitive::Count => self.do_count(),
            Primitive::Dimen => self.do_dimen(),
            Primitive::Countdef => self.do_countdef(),
            Primitive::Dimendef => self.do_dimendef(),
            Primitive::Chardef => self.do_chardef(),
            Primitive::Mathchardef => self.do_mathchardef(),
            Primitive::Toks => self.do_toks(),
            Primitive::Toksdef => self.do_toksdef(),
            Primitive::Skip => self.do_skip(),
            Primitive::Skipdef => self.do_skipdef(),
            Primitive::Muskip => self.do_muskip(),
            Primitive::Muskipdef => self.do_muskipdef(),
            Primitive::Advance => self.do_register_command(RegOp::Advance),
            Primitive::Multiply => self.do_register_command(RegOp::Multiply),
            Primitive::Divide => self.do_register_command(RegOp::Divide),
            Primitive::Fontdimen => self.do_fontdimen(),
            Primitive::Font => self.do_font(),
            Primitive::Textfont => self.do_math_font(MathSize::Text),
            Primitive::Scriptfont => self.do_math_font(MathSize::Script),
            Primitive::Scriptscriptfont => self.do_math_font(MathSize::ScriptScript),
            Primitive::Errorstopmode => self.do_interaction(Interaction::ErrorStop),
            Primitive::Scrollmode => self.do_interaction(Interaction::Scroll),
            Primitive::Nonstopmode => self.do_interaction(Interaction::Nonstop),
            Primitive::Batchmode => self.do_interaction(Interaction::Batch),
            Primitive::Lccode => self.do_code(Code::Lower),
            Primitive::Uccode => self.do_code(Code::Upper),
            Primitive::Sfcode => self.do_code(Code::SpaceFactor),
            Primitive::Mathcode => self.do_code(Code::Math),
            Primitive::Delcode => self.do_code(Code::Delimiter),
            Primitive::Hyphenchar => self.do_font_int(FontInt::Hyphen),
            Primitive::Skewchar => self.do_font_int(FontInt::Skew),
            Primitive::Catcode => self.do_catcode(),
            Primitive::Endlinechar => self.do_endlinechar(),
            Primitive::Def => self.ex.define(DefKind::Def),
            Primitive::Gdef => self.ex.define(DefKind::Gdef),
            Primitive::Edef => self.ex.define(DefKind::Edef),
            Primitive::Xdef => self.ex.define(DefKind::Xdef),
            Primitive::Let => self.ex.let_(),
            Primitive::Global => self.ex.set_global(true),
            Primitive::Long => self.ex.set_long(true),
            Primitive::Outer => self.ex.set_outer(true),
            Primitive::Begingroup => self.ex.begin_group(),
            Primitive::Aftergroup => self.ex.after_group(),
            Primitive::Afterassignment => self.do_afterassignment(),
            Primitive::Endgroup => match self.ex.end_group() {
                Some(u) => self.apply(u),
                None => self.diag(DiagnosticKind::UnbalancedConditional),
            },
            Primitive::Message => self.do_message(),
            Primitive::Show => self.do_show(),
            Primitive::Showthe => self.do_showthe(),
            Primitive::Uppercase => self.ex.shift_case(true),
            Primitive::Lowercase => self.ex.shift_case(false),
            // The page quantities are reads here; assigning one is page
            // builder state, so using one as a command stops the run.
            Primitive::Pagegoal
            | Primitive::Pagetotal
            | Primitive::Pagestretch
            | Primitive::Pagefilstretch
            | Primitive::Pagefillstretch
            | Primitive::Pagefilllstretch
            | Primitive::Pageshrink
            | Primitive::Pagedepth => return false,
            // A paragraph break with no paragraph builder: nothing observable.
            Primitive::Par => {}
            // A `last_item` used as a command is not an assignment.
            Primitive::Inputlineno => {
                self.diag(DiagnosticKind::CantUseInVerticalMode {
                    name: "inputlineno",
                });
            }
            // \immediate modifies \write and \special; there is nothing to do
            // until those exist.
            Primitive::Immediate => {}
            // The expandable primitives are consumed by `next_expanded`, and a
            // \let alias of one is expandable too, so these cannot arrive.
            Primitive::Expandafter
            | Primitive::Noexpand
            | Primitive::Csname
            | Primitive::The
            | Primitive::Number
            | Primitive::String
            | Primitive::Meaning
            | Primitive::Romannumeral
            | Primitive::If
            | Primitive::Ifcat
            | Primitive::Ifx
            | Primitive::Ifnum
            | Primitive::Ifdim
            | Primitive::Ifodd
            | Primitive::Ifcase
            | Primitive::Or
            | Primitive::Iftrue
            | Primitive::Iffalse
            | Primitive::Else
            | Primitive::Fi => {}
        }
        true
    }

    /// Scanning lives in the expander, so its diagnostics are its own.  One log
    /// is easier to test than two, and TeX has one, so they are merged here
    /// after every step.
    fn absorb(&mut self) {
        let diags = self.ex.take_diagnostics();
        self.diags.extend(diags);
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
        let n = self.ex.scan_int();
        self.maybe_equals();
        let v = self.ex.scan_int();
        let ch = self.ex.char_code(n);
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
        let v = self.ex.scan_int();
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

    /// The primitive `\afterassignment`: save one token, read unexpanded, for
    /// the next assignment to put back (tex.web:23470).
    fn do_afterassignment(&mut self) {
        self.after_token = self.ex.next_spanned();
    }

    fn maybe_equals(&mut self) {
        if let Some((token, span)) = self.ex.next_nonspace() {
            if token != Token::Char(b'=', Catcode::Other) {
                self.ex.push_back((token, span));
            }
        }
    }

    // ------------------------------------------------------------
    // Registers
    // ------------------------------------------------------------

    /// The primitive \count<n>.
    fn do_count(&mut self) {
        let i = self.ex.scan_register();
        self.do_count_assign(i);
    }

    /// Assign one integer register.  Aliases made by \countdef land here too.
    fn do_count_assign(&mut self, i: u16) {
        self.maybe_equals();
        let v = self.ex.scan_int();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_count(i, v, global);
    }

    /// The primitive \dimen<n>.
    fn do_dimen(&mut self) {
        let i = self.ex.scan_register();
        self.do_dimen_assign(i);
    }

    /// Assign one dimension register.
    fn do_dimen_assign(&mut self, i: u16) {
        self.maybe_equals();
        let v = self.ex.scan_dimen();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_dimen(i, v, global);
    }

    /// \countdef\cs<n>: give \cs the meaning of \count<n>.
    fn do_countdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let i = self.ex.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Count(i), global);
    }

    /// \dimendef\cs<n>.
    fn do_dimendef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let i = self.ex.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Dimen(i), global);
    }

    /// \chardef\cs<number> (\char_def_code\, tex.web:22911): give \cs the
    /// character as its meaning.  A number outside 0..=255 is reported by
    /// scan_char_num and becomes 0, as in TeX.
    fn do_chardef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let n = self.ex.scan_int();
        let ch = self.ex.char_code(n);
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Char(ch), global);
    }

    /// \mathchardef\cs<number> (\math_char_def_code\, tex.web:22911): the
    /// number is fifteen bits — class, family and character — and a value
    /// outside that range is a bad mathchar, not a bad character code.
    fn do_mathchardef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let n = self.ex.scan_int();
        let value = if (0..=0x7FFF).contains(&n) {
            n as u16
        } else {
            self.diag(DiagnosticKind::BadMathChar(n));
            0
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::MathChar(value), global);
    }

    /// The primitive `\skip<n>`.
    fn do_skip(&mut self) {
        let i = self.ex.scan_register();
        self.do_skip_assign(i);
    }

    /// Assign one glue register.
    fn do_skip_assign(&mut self, i: u16) {
        self.maybe_equals();
        let g = self.ex.scan_glue();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_skip(i, g, global);
    }

    /// Assign one integer parameter.  The scanner is scan_int, so the `=` is
    /// optional and any integer constant is accepted (`tex.web:23253`).
    fn do_int_par_assign(&mut self, p: IntPar) {
        self.maybe_equals();
        let v = self.ex.scan_int();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_int_par(p, v, global);
    }

    /// Assign one dimension parameter.
    fn do_dimen_par_assign(&mut self, p: DimenPar) {
        self.maybe_equals();
        let v = self.ex.scan_dimen();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_dimen_par(p, v, global);
    }

    /// Assign one glue parameter.  The three mu glue parameters are scanned
    /// with the mu unit (`assign_mu_glue`, tex.web:4164).
    fn do_glue_par_assign(&mut self, p: GluePar) {
        self.maybe_equals();
        let g = if p.is_mu() {
            self.ex.scan_glue_mu()
        } else {
            self.ex.scan_glue()
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_glue_par(p, g, global);
    }

    /// The primitive `\muskip<n>`.
    fn do_muskip(&mut self) {
        let i = self.ex.scan_register();
        self.do_mu_skip_assign(i);
    }

    /// Assign one muglue register.
    fn do_mu_skip_assign(&mut self, i: u16) {
        self.maybe_equals();
        let g = self.ex.scan_glue_mu();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_mu_skip(i, g, global);
    }

    /// `\muskipdef\cs<n>`: give `\cs` the meaning of `\muskip<n>`.
    fn do_muskipdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let i = self.ex.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::MuSkip(i), global);
    }

    /// The three register commands, which share one scanner
    /// (`do_register_command`, `tex.web:23076`).
    fn do_register_command(&mut self, op: RegOp) {
        let Some(place) = self.register_reference(op) else {
            return;
        };
        // "by" is optional: `\advance\count0 5` is `\advance\count0 by 5`.
        self.ex.scan_keyword(b"by");
        let global = self.ex.take_global();
        match place.kind() {
            RegKind::Int => {
                let v = self.ex.scan_int();
                let old = place.int(self.ex.eqtb());
                match apply_arithmetic(op, old, v) {
                    Some(n) => place.set_int(self.ex.eqtb_mut(), n, global),
                    None => self.diag(DiagnosticKind::ArithmeticOverflow),
                }
            }
            RegKind::Dimen => {
                // \advance takes a dimension; \multiply and \divide take an
                // integer, whatever the register holds (`tex.web:23160`).
                let v = match op {
                    RegOp::Advance => self.ex.scan_dimen(),
                    RegOp::Multiply | RegOp::Divide => self.ex.scan_int(),
                };
                let old = place.dimen(self.ex.eqtb());
                match apply_arithmetic(op, old, v) {
                    Some(n) => place.set_dimen(self.ex.eqtb_mut(), n, global),
                    None => self.diag(DiagnosticKind::ArithmeticOverflow),
                }
            }
            RegKind::Glue | RegKind::Mu => {
                let old = place.glue(self.ex.eqtb());
                let new = match op {
                    RegOp::Advance => {
                        let operand = if place.kind() == RegKind::Mu {
                            self.ex.scan_glue_mu()
                        } else {
                            self.ex.scan_glue()
                        };
                        Some(trap_zero_glue(add_glue(operand, old)))
                    }
                    RegOp::Multiply => {
                        let n = self.ex.scan_int();
                        mul_glue(old, n)
                    }
                    RegOp::Divide => {
                        let n = self.ex.scan_int();
                        div_glue(old, n)
                    }
                };
                match new {
                    Some(g) => place.set_glue(self.ex.eqtb_mut(), g, global),
                    None => self.diag(DiagnosticKind::ArithmeticOverflow),
                }
            }
        }
    }

    /// The register a register command changes: a control sequence whose
    /// meaning is a register, or one of the three primitives followed by a
    /// register number.  Anything else is "You can't use ... after
    /// `\advance`" (`tex.web:23114`) and nothing changes.
    fn register_reference(&mut self, op: RegOp) -> Option<Place> {
        let (token, span) = self.ex.next_expanded_nonspace()?;
        let place = if let Token::Cs(cs) = token {
            match self.ex.eqtb().get(cs) {
                Meaning::Count(i) => Place::Count(i),
                Meaning::Dimen(i) => Place::Dimen(i),
                Meaning::Skip(i) => Place::Skip(i),
                Meaning::MuSkip(i) => Place::MuSkip(i),
                Meaning::IntPar(p) => Place::IntPar(p),
                Meaning::DimenPar(p) => Place::DimenPar(p),
                Meaning::GluePar(p) => Place::GluePar(p),
                Meaning::Primitive(Primitive::Count) => Place::Count(self.ex.scan_register()),
                Meaning::Primitive(Primitive::Dimen) => Place::Dimen(self.ex.scan_register()),
                Meaning::Primitive(Primitive::Skip) => Place::Skip(self.ex.scan_register()),
                Meaning::Primitive(Primitive::Muskip) => Place::MuSkip(self.ex.scan_register()),
                _ => {
                    self.cant_use_after(token, span, op);
                    return None;
                }
            }
        } else {
            self.cant_use_after(token, span, op);
            return None;
        };
        Some(place)
    }

    fn cant_use_after(&mut self, token: Token, span: SourceSpan, op: RegOp) {
        // A control word prints with a space after it, which the quote
        // would otherwise pick up.
        let what = print::describe_token(self.ex.lexer(), self.ex.eqtb(), token)
            .trim_end()
            .to_string();
        self.diag_at(
            DiagnosticKind::CantUseAfter {
                what,
                command: op.name(),
            },
            span,
        );
    }

    /// `\skipdef\cs<n>`: give `\cs` the meaning of `\skip<n>`.
    fn do_skipdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let i = self.ex.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Skip(i), global);
    }

    /// The primitive \toks<n>: assign a token register.
    fn do_toks(&mut self) {
        let i = self.ex.scan_register();
        self.do_toks_assign(i);
    }

    /// Assign one token register (the \toks_register case of
    /// @<Assignments@>, tex.web:22945).
    fn do_toks_assign(&mut self, i: u16) {
        self.maybe_equals();
        let Some(value) = self.scan_token_list() else {
            return;
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_toks(i, value, global);
    }

    /// Assign one token parameter (\everypar, \output, ...).  The list is
    /// stored unexpanded, and \output's list is enclosed in braces because
    /// the output routine is called with the page box as its argument
    /// (tex.web:22959).
    fn do_toks_par_assign(&mut self, p: ToksPar) {
        self.maybe_equals();
        let Some(mut value) = self.scan_token_list() else {
            return;
        };
        if p == ToksPar::Output && !value.is_empty() {
            let span = value[0].1;
            value.insert(0, (Token::Char(b'{', Catcode::BeginGroup), span));
            value.push((Token::Char(b'}', Catcode::EndGroup), span));
        }
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_toks_par(p, value, global);
    }

    /// The right-hand side of a token-list assignment: a braced list, or a
    /// token parameter or token register whose list is copied
    /// (@<If the right-hand side is a token parameter...@>, tex.web:22970).
    fn scan_token_list(&mut self) -> Option<Vec<Spanned>> {
        // @<Get the next non-blank non-relax non-call token@> (tex.web:22950):
        // spaces and \relax are skipped, and nothing is expanded.
        let (token, span) = loop {
            let Some((t, sp)) = self.ex.next_nonspace() else {
                self.diag(DiagnosticKind::MissingLeftBrace);
                return None;
            };
            if let Token::Cs(cs) = t {
                if self.ex.eqtb().get(cs) == Meaning::Relax {
                    continue;
                }
            }
            break (t, sp);
        };
        let value = match token {
            Token::Char(_, Catcode::BeginGroup) => {
                self.ex.push_back((token, span));
                self.ex.scan_tokens(false)
            }
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Toks(j) => self.ex.eqtb().toks(j).to_vec(),
                Meaning::ToksPar(p) => self.ex.eqtb().toks_par(p).to_vec(),
                Meaning::Primitive(Primitive::Toks) => {
                    let j = self.ex.scan_register();
                    self.ex.eqtb().toks(j).to_vec()
                }
                _ => {
                    self.ex.push_back((token, span));
                    self.ex.scan_tokens(false)
                }
            },
            _ => {
                self.ex.push_back((token, span));
                self.ex.scan_tokens(false)
            }
        };
        Some(value)
    }

    /// \toksdef\cs<n>: give \cs the meaning of \toks<n>.
    fn do_toksdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        self.maybe_equals();
        let i = self.ex.scan_register();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Toks(i), global);
    }

    /// \lccode, \uccode, \sfcode, \mathcode and \delcode (\def_code\,
    /// tex.web:23044).  Each table has its own range; an illegal value is
    /// reported and 0 is stored instead.
    fn do_code(&mut self, kind: Code) {
        let n = self.ex.scan_int();
        let ch = self.ex.char_code(n);
        self.maybe_equals();
        let v = self.ex.scan_int();
        let legal = if kind.allows_negative() {
            v <= kind.max()
        } else {
            (0..=kind.max()).contains(&v)
        };
        let value = if legal {
            v
        } else {
            self.diag(DiagnosticKind::InvalidCode {
                value: v,
                max: kind.max(),
                nonnegative: !kind.allows_negative(),
            });
            0
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_code(kind, ch, value, global);
    }

    // ------------------------------------------------------------
    // Fonts
    // ------------------------------------------------------------

    /// The font primitive (new_font, tex.web:23347): load a metric file and
    /// give a control sequence its identifier.
    ///
    /// The identifier is defined as the null font first, so a load that fails
    /// leaves a usable font behind instead of an undefined control sequence
    /// (tex.web:23367).  "at" replaces the design size; "scaled n" multiplies
    /// it by n/1000.
    fn do_font(&mut self) {
        let global = self.ex.take_global();
        let Some(target) = self.ex.scan_definition_target() else {
            return;
        };
        self.maybe_equals();
        let name = self.ex.scan_file_name();
        if name.is_empty() {
            self.diag(DiagnosticKind::MissingFileName);
            self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
            return;
        }
        let spec = if self.ex.scan_keyword(b"at") {
            SizeSpec::At(self.ex.scan_dimen())
        } else if self.ex.scan_keyword(b"scaled") {
            SizeSpec::Scaled(self.ex.scan_int())
        } else {
            SizeSpec::Design
        };
        let shown = String::from_utf8_lossy(&name).into_owned();
        let Some(bytes) = self.font_source.as_mut().and_then(|s| s.read(&name)) else {
            self.diag(DiagnosticKind::FontNotLoadable {
                name: shown,
                found: false,
            });
            self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
            return;
        };
        let Ok(tfm) = prelum_font_tfm::Tfm::parse(&bytes) else {
            self.diag(DiagnosticKind::FontNotLoadable {
                name: shown,
                found: true,
            });
            self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
            return;
        };
        let design = tfm.design_size();
        let at = match spec {
            SizeSpec::Design => design,
            SizeSpec::At(v) if v > 0 && v < 1_000_000_000 => v,
            SizeSpec::At(_) => {
                self.diag(DiagnosticKind::ImproperAtSize);
                10 * 65_536
            }
            SizeSpec::Scaled(n) if n > 0 && n <= 32_768 => {
                ((i64::from(design) * i64::from(n)) / 1000) as i32
            }
            SizeSpec::Scaled(_) => {
                self.diag(DiagnosticKind::IllegalMagnification);
                design
            }
        };
        let metrics = if at == design { tfm } else { tfm.at(at) };
        let font = Font {
            id: Some(target),
            name: name.into_boxed_slice(),
            params: metrics.params(),
            hyphen_char: self.ex.eqtb().int_par(IntPar::DefaultHyphenchar),
            skew_char: self.ex.eqtb().int_par(IntPar::DefaultSkewchar),
            size: at,
            metrics: Some(metrics),
        };
        let id = self.ex.eqtb_mut().add_font(font);
        self.ex.eqtb_mut().set(target, Meaning::Font(id), global);
    }

    /// \fontdimen<n><font>=<dimen> (tex.web:11249).
    ///
    /// The number and the font are scanned, and the parameter list may grow,
    /// *before* the dimension is scanned: a bad value does not undo the growth.
    fn do_fontdimen(&mut self) {
        let slot = self.ex.find_font_dimen();
        self.maybe_equals();
        let d = self.ex.scan_dimen();
        if let Some((f, i)) = slot {
            self.ex.eqtb_mut().font_mut(f).params[i] = d;
        }
    }

    /// \textfont, \scriptfont and \scriptscriptfont (\def_family\,
    /// tex.web:23069): a math family holds a font identifier.
    ///
    /// The family is a four-bit number, so an out-of-range one is reported and
    /// becomes zero.  The font operand is a font identifier; when it is not,
    /// the null font is assigned rather than leaving the slot alone.
    fn do_math_font(&mut self, size: MathSize) {
        let global = self.ex.take_global();
        let family = self.ex.scan_math_family();
        self.maybe_equals();
        let f = self.ex.scan_font_ident();
        self.ex.eqtb_mut().set_math_font(size, family, f, global);
    }

    /// \hyphenchar and \skewchar (\assign_font_int\, tex.web:23326): a
    /// per-font integer.  Like the parameters, a group does not restore it.
    fn do_font_int(&mut self, which: FontInt) {
        let f = self.ex.scan_font_ident();
        self.maybe_equals();
        let v = self.ex.scan_int();
        let font = self.ex.eqtb_mut().font_mut(f);
        match which {
            FontInt::Hyphen => font.hyphen_char = v,
            FontInt::Skew => font.skew_char = v,
        }
    }

    /// \errorstopmode, \scrollmode, \nonstopmode and \batchmode
    /// (\new_interaction\, tex.web:23452): print a line break, then set the
    /// mode.  The engine never stops at the terminal, so the mode is a value
    /// it records rather than one that changes the run.
    fn do_interaction(&mut self, mode: Interaction) {
        self.transcript.push('\n');
        self.ex.eqtb_mut().set_interaction(mode);
    }

    // ------------------------------------------------------------
    // Printing
    // ------------------------------------------------------------

    /// \message<token list> (\issue_message\, tex.web:23542).  The argument is
    /// scanned *with* expansion, so \message{\the\count0} prints the number.
    fn do_message(&mut self) {
        let tokens = self.ex.scan_tokens(true);
        let text = print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &tokens);
        // @<Print string |s| on the terminal@> (tex.web:23556): a space first,
        // unless the terminal is at the start of a line.
        if !self.transcript.is_empty() && !self.transcript.ends_with('\n') {
            self.transcript.push(' ');
        }
        self.transcript.push_str(&text);
    }

    /// \show<token> (\show_whatever\, tex.web:23664): the meaning of a token.
    fn do_show(&mut self) {
        let Some((token, _)) = self.ex.next_nonspace() else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let mut line = String::from("> ");
        if let Token::Cs(cs) = token {
            line.push_str(&print::sprint_cs(self.ex.lexer(), self.ex.eqtb(), cs));
            line.push('=');
            line.push_str(&print::meaning(self.ex.lexer(), self.ex.eqtb(), cs));
        } else {
            line.push_str(&print::describe_token(
                self.ex.lexer(),
                self.ex.eqtb(),
                token,
            ));
        }
        line.push('.');
        self.write_line(&line);
    }

    /// \showthe<internal quantity>: the printed form of a value, shown rather
    /// than inserted.
    fn do_showthe(&mut self) {
        let text = match self.ex.the_toks() {
            Some(Value::Int(v)) => print::print_int(v),
            Some(Value::Dimen(v)) => {
                let mut s = print::print_scaled(v);
                s.push_str("pt");
                s
            }
            Some(Value::Ident(cs)) => print::print_cs(self.ex.lexer(), self.ex.eqtb(), cs),
            Some(Value::Tokens(list)) => print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &list),
            Some(Value::Glue(g)) => print::print_glue(&g),
            Some(Value::MuGlue(g)) => print::print_mu_glue(&g),
            None => String::new(),
        };
        self.write_line(&format!("> {text}."));
    }

    /// `print_nl` plus `print_ln` (tex.web:1464): a diagnostic starts on a
    /// fresh line and ends with one.
    fn write_line(&mut self, line: &str) {
        if !self.transcript.is_empty() && !self.transcript.ends_with('\n') {
            self.transcript.push('\n');
        }
        self.transcript.push_str(line);
        self.transcript.push('\n');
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

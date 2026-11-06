//! Math mode: the adapter from the interpreter's tokens to `prelum-math`.
//!
//! TeX builds an mlist in `scan_math` (tex.web:21884) and turns it into an
//! hlist in `mlist_to_hlist` (tex.web:14256).  The second half lives in
//! `prelum-math`; this file is the first half: it reads tokens, makes
//! `prelum_math::Item`s, and lays the list out when the closing `$` comes.
//!
//! The font table and the math parameters come from the eqtb, so a
//! document's `\textfont3`, `\thickmuskip`, `\scriptspace` and the rest are
//! what the formula sees.  That is the whole adapter: `prelum-math` itself
//! never reads a token or an eqtb entry.
//!
//! Not modelled yet: `\vcenter` and the environments, whose `\begin` is a
//! format-level macro expanding to an `\halign`.

use prelum_box::{Glue, GlueSetting, HList, Node, Order, Sign, Target, MAX_DIMEN};
use prelum_font_tfm::Tfm;
use prelum_input::{Catcode, Cs, SourceSpan, Token};
use prelum_math::{
    mlist_to_hlist, Atom, Bar, Class, Delimiter, Fraction, Item, LeftRight, Limits, MathChar,
    MathFonts, Nucleus, Parameters, Radical, Script, Size, Style,
};

use crate::diag::DiagnosticKind;
use crate::eqtb::{Code, DimenPar, Eqtb, GluePar, IntPar, MathSize, Meaning, Primitive};

use super::{box_glue, infinite_glue, Interpreter, Mode};

/// A formula being read.
pub(super) struct MathState {
    /// `$$` rather than `$`.
    pub(super) display: bool,
    /// The atoms read so far.
    pub(super) items: Vec<Item>,
    /// The numerator taken by `\over`, `\atop` or `\above`, if one came.
    pub(super) numerator: Option<Vec<Item>>,
    /// Its bar.
    bar: Option<Bar>,
    /// The body of a display formula, set aside when `\eqno` or `\leqno`
    /// starts the number (tex.web:21745).
    body: Option<Vec<Item>>,
    /// Whether the number goes on the left (`\leqno`).
    number_left: bool,
    /// The delimiter pair a `\overwithdelims` and its relatives put around
    /// the fraction (tex.web:22260).
    delims: (Delimiter, Delimiter),
}

impl MathState {
    fn new(display: bool) -> MathState {
        MathState {
            display,
            items: Vec::new(),
            numerator: None,
            bar: None,
            body: None,
            number_left: false,
            delims: (Delimiter::NULL, Delimiter::NULL),
        }
    }
}

/// The three `\textfont`/`\scriptfont`/`\scriptscriptfont` tables as
/// [`MathFonts`].
struct EqtbFonts<'a>(&'a Eqtb);

impl MathFonts for EqtbFonts<'_> {
    fn font(&self, size: Size, family: u8) -> Option<(u16, &Tfm)> {
        let id = self.0.math_font(math_size(size), family);
        self.0.font(id).metrics.as_ref().map(|tfms| (id, tfms))
    }

    fn skew_char(&self, size: Size, family: u8) -> i32 {
        let id = self.0.math_font(math_size(size), family);
        self.0.font(id).skew_char
    }
}

const fn math_size(size: Size) -> MathSize {
    match size {
        Size::Text => MathSize::Text,
        Size::Script => MathSize::Script,
        Size::ScriptScript => MathSize::ScriptScript,
    }
}

/// The parameters a formula reads from the eqtb (tex.web:13815).
fn parameters(eqtb: &Eqtb) -> Parameters {
    Parameters {
        thin: box_glue(eqtb.glue_par(GluePar::ThinMuSkip)),
        med: box_glue(eqtb.glue_par(GluePar::MedMuSkip)),
        thick: box_glue(eqtb.glue_par(GluePar::ThickMuSkip)),
        script_space: eqtb.dimen_par(DimenPar::ScriptSpace),
        null_delimiter_space: eqtb.dimen_par(DimenPar::NullDelimiterSpace),
        delimiter_factor: eqtb.int_par(IntPar::DelimiterFactor),
        delimiter_shortfall: eqtb.dimen_par(DimenPar::DelimiterShortfall),
    }
}

/// The class a packed math code names (`set_math_char`, tex.web:13537).
fn class_of(code: u16) -> Class {
    match (code >> 12) & 0x0F {
        1 => Class::Op,
        2 => Class::Bin,
        3 => Class::Rel,
        4 => Class::Open,
        5 => Class::Close,
        6 => Class::Punct,
        // 0 is ordinary and 7 is the variable class of a letter.
        _ => Class::Ord,
    }
}

/// The two variants a 27-bit delimiter code packs
/// (tex.web:22052).
fn delimiter_of(code: u32) -> Delimiter {
    Delimiter::new(
        MathChar::new(((code >> 20) & 0x0F) as u8, (code >> 12) & 0xFF),
        MathChar::new(((code >> 8) & 0x0F) as u8, code & 0xFF),
    )
}

/// Close one math list: a bar that took the list turns the atoms on both
/// sides into a fraction (tex.web:22210).
fn finish_math(
    items: Vec<Item>,
    numerator: Option<Vec<Item>>,
    bar: Option<Bar>,
    delims: (Delimiter, Delimiter),
) -> Vec<Item> {
    match (numerator, bar) {
        (Some(numerator), Some(bar)) => vec![Item::Atom(Atom::new(
            Class::Inner,
            Nucleus::Fraction(Box::new(Fraction {
                numerator,
                denominator: items,
                bar,
                left: delims.0,
                right: delims.1,
            })),
        ))],
        _ => items,
    }
}

impl Interpreter {
    /// The `$` that opens or closes a formula.
    pub(super) fn math_shift(&mut self) {
        if self.math().is_some() {
            self.close_math();
            return;
        }
        // A `$` in vertical mode starts a paragraph and is read again there
        // (tex.web:21105): `back_input; new_graf(true)`.
        if !self.mode().is_horizontal() {
            self.new_graf(true);
        }
        // TeX looks at the token after `$` with `get_token`, so an expanded
        // `$` does not start a display formula.  The second `$` is consumed
        // here: it belongs to this formula's opening, not to its body.
        //
        // Only a paragraph has display math: in an `\hbox` the mode is
        // restricted and `$$` is two empty inline formulas, as in TeX
        // (tex.web:21715 tests `mode>0`).
        let display = self.mode() == Mode::Horizontal && self.take_display_shift();
        if display {
            self.start_display();
        }
        self.push_math_level(MathState::new(display));
    }

    /// `Go into display math mode` (tex.web:21760): the paragraph so far is
    /// cut into lines and the display gets a line of its own.
    ///
    /// The display counts as three lines, so its width and indent are those
    /// `\parshape` or `\hangindent` give line `\prevgraf+2` (tex.web:21836).
    fn start_display(&mut self) {
        let last_line = if self.list().is_empty() {
            // `\noindent$$` or a display that opens a paragraph: there is
            // nothing to break, and TeX drops the empty level.
            let _ = self.pop_level();
            None
        } else {
            self.break_paragraph()
        };
        // `\predisplaysize` (tex.web:21781): the natural width the last line
        // of the paragraph reaches, plus two ems, or `\maxdimen` when that
        // line was stretched or shrunk.  The short display skips are chosen
        // from it in `finish_display`.
        let size = last_line.map_or(-MAX_DIMEN, |index| {
            let quad = self.current_quad();
            match &self.list()[index] {
                Node::HList(line) => natural_width(line, quad),
                _ => -MAX_DIMEN,
            }
        });
        // The display is three lines long, so `\parshape` and `\hangindent`
        // are asked for line `\prevgraf+2` (tex.web:21836).
        let hsize = self.ex.eqtb().dimen_par(DimenPar::HSize);
        let prev_graf = self.ex.eqtb().int_par(IntPar::PrevGraf);
        let shape_lines = self.ex.eqtb().par_shape().to_vec();
        let shape = prelum_par::Shape {
            lines: &shape_lines,
            hang_after: self.ex.eqtb().int_par(IntPar::HangAfter),
            hang_indent: self.ex.eqtb().dimen_par(DimenPar::HangIndent),
        };
        let (indent, width) = shape.at(prev_graf + 2, hsize);
        let eqtb = self.ex.eqtb_mut();
        eqtb.set_dimen_par(DimenPar::DisplayWidth, width, false);
        eqtb.set_dimen_par(DimenPar::DisplayIndent, indent, false);
        eqtb.set_dimen_par(DimenPar::PreDisplaySize, size, false);
    }

    /// `\quad` of the current text font: fontdimen 6, which is the em a
    /// `\predisplaysize` adds two of (tex.web:21782).
    fn current_quad(&self) -> i32 {
        let eqtb = self.ex.eqtb();
        eqtb.font(eqtb.cur_font())
            .params
            .get(5)
            .copied()
            .unwrap_or(0)
    }

    /// Whether the token after the opening `$` is another `$`, consuming it.
    fn take_display_shift(&mut self) -> bool {
        let Some(token) = self.ex.next_token() else {
            return false;
        };
        if matches!(token, Token::Char(_, Catcode::MathShift)) {
            return true;
        }
        self.ex.push_back((token, SourceSpan::SYNTHETIC));
        false
    }

    /// `\bgroup` and `\egroup` are the braces by another name: they are
    /// control sequences whose meaning is a character token, and the math
    /// scanner has to see the brace (tex.web:21884 reads `cur_cmd`).
    fn as_brace(&self, token: Token) -> Token {
        match &token {
            Token::Cs(cs) => match self.ex.eqtb().get(*cs) {
                Meaning::CharToken { ch, cat } => Token::Char(ch, cat),
                _ => token,
            },
            _ => token,
        }
    }

    /// One token of a formula.
    pub(super) fn math_token(&mut self, token: Token) {
        let token = self.as_brace(token);
        match &token {
            Token::Char(_, Catcode::BeginGroup) => {
                let inner = self.read_math_group();
                self.math_push(Item::Atom(Atom::new(Class::Ord, Nucleus::List(inner))));
            }
            Token::Char(_, Catcode::Superscript) => self.math_script(true),
            Token::Char(_, Catcode::Subscript) => self.math_script(false),
            // A space in a formula is ignored; `\ ` is the way to ask for one.
            Token::Char(b' ', Catcode::Space) => {}
            // `\egroup` arrives as a character token through the dispatcher;
            // the reader that opened the `\bgroup` is the one to stop.
            Token::Char(_, Catcode::EndGroup) => self.math_closed = true,
            Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                let code = self.ex.eqtb().code(Code::Math, *ch);
                if code >= 0x8000 {
                    // A math code that large says "use the character's active
                    // meaning" (tex.web:21910), which is how plain.tex turns
                    // `'` into a prime.  The token goes back in as an active
                    // character and the expander takes it from there.
                    self.ex
                        .push_back((Token::Char(*ch, Catcode::Active), SourceSpan::SYNTHETIC));
                    return;
                }
                let item = self.math_item(code as u16);
                self.math_push(item);
            }
            Token::Cs(cs) => self.math_control_sequence(*cs),
            _ => {}
        }
    }

    /// A control sequence: a math primitive first, then a character.
    fn math_control_sequence(&mut self, cs: Cs) {
        if self.math_primitive(cs) {
            return;
        }
        if let Some(item) = self.math_command(cs) {
            self.math_push(item);
            return;
        }
        // A name with no meaning is TeX's "Undefined control sequence".  The
        // main loop stops the run for one; a name read by the group scanner
        // cannot stop it, so it is reported and skipped rather than dropped
        // without a word.  A command with a meaning of its own (a box, an
        // assignment) is not run here: the group scanner reads the tokens
        // itself, and running one would take the tokens it wants.
        if matches!(self.ex.eqtb().get(cs), Meaning::Undefined) {
            self.diag(DiagnosticKind::UndefinedControlSequence);
        }
    }

    /// The primitives that append to an mlist rather than to a list of
    /// nodes: `\hskip`, the four horizontal shorthands, `\kern` and
    /// `\penalty` all have an `mmode` case in `main_control`
    /// (tex.web:20530).
    pub(super) fn math_list_primitive(&mut self, cs: Cs) -> bool {
        let Meaning::Primitive(p) = self.ex.eqtb().get(cs) else {
            return false;
        };
        match p {
            Primitive::Hskip => {
                let glue = self.ex.scan_glue();
                self.math_push_glue(box_glue(glue));
            }
            Primitive::Hfil | Primitive::Hfill | Primitive::Hss | Primitive::Hfilneg => {
                let (_, glue) = infinite_glue(p);
                self.math_push_glue(glue);
            }
            Primitive::Kern => {
                let width = self.ex.scan_dimen();
                self.math_push(Item::Kern(width));
            }
            Primitive::Penalty => {
                let value = self.ex.scan_int();
                self.math_push(Item::Penalty(value));
            }
            _ => return false,
        }
        true
    }

    /// Append glue to the mlist, keeping the `\leaders` that asked for it.
    fn math_push_glue(&mut self, glue: prelum_box::Glue) {
        match self.leader_or_glue(glue) {
            Node::Glue(glue) => self.math_push(Item::Glue(glue)),
            Node::Leaders(leaders) => self.math_push(Item::Leaders(leaders)),
            other => self.math_push(Item::Atom(Atom::new(Class::Ord, Nucleus::Node(other)))),
        }
    }

    /// A math primitive: one of the four style commands, or a fraction bar.
    ///
    /// Returns true when the command was handled here.  A bar takes the list
    /// so far as the numerator; the atoms that follow are the denominator
    /// and `finish_math` joins them when the list closes.
    pub(super) fn math_primitive(&mut self, cs: Cs) -> bool {
        match self.ex.eqtb().get(cs) {
            Meaning::Primitive(Primitive::DisplayStyle) => {
                self.math_push(Item::Style(Style::Display));
                true
            }
            Meaning::Primitive(Primitive::TextStyle) => {
                self.math_push(Item::Style(Style::Text));
                true
            }
            Meaning::Primitive(Primitive::ScriptStyle) => {
                self.math_push(Item::Style(Style::Script));
                true
            }
            Meaning::Primitive(Primitive::ScriptScriptStyle) => {
                self.math_push(Item::Style(Style::ScriptScript));
                true
            }
            Meaning::Primitive(Primitive::Over) => {
                self.math_bar(Bar::Default, NULL_DELIMS);
                true
            }
            Meaning::Primitive(Primitive::Atop) => {
                self.math_bar(Bar::None, NULL_DELIMS);
                true
            }
            Meaning::Primitive(Primitive::Above) => {
                let thickness = self.ex.scan_dimen();
                self.math_bar(Bar::Thickness(thickness), NULL_DELIMS);
                true
            }
            // The three delimited bars scan their pair first, then the
            // thickness of `\abovewithdelims` (tex.web:22272).
            Meaning::Primitive(Primitive::OverWithDelims) => {
                let delims = self.two_delimiters();
                self.math_bar(Bar::Default, delims);
                true
            }
            Meaning::Primitive(Primitive::AtopWithDelims) => {
                let delims = self.two_delimiters();
                self.math_bar(Bar::None, delims);
                true
            }
            Meaning::Primitive(Primitive::AboveWithDelims) => {
                let delims = self.two_delimiters();
                let thickness = self.ex.scan_dimen();
                self.math_bar(Bar::Thickness(thickness), delims);
                true
            }
            Meaning::Primitive(Primitive::Mathchar) => {
                // `\mathchar<15-bit code>`: class, family and character in
                // one number (tex.web:13537).
                let code = self.ex.scan_int() as u16;
                let item = self.math_item(code);
                self.math_push(item);
                true
            }
            // `\mkern` and `\mskip` (tex.web:20565) read math units, which
            // only a formula converts to scaled points.
            Meaning::Primitive(Primitive::Mkern) => {
                let mu = self.ex.scan_mu_dimen();
                self.math_push(Item::MuKern(mu));
                true
            }
            Meaning::Primitive(Primitive::Mskip) => {
                let glue = self.ex.scan_glue_mu();
                self.math_push(Item::MuGlue(box_glue(glue)));
                true
            }
            // `\nonscript` (tex.web:5714): the glue after it is dropped when
            // the list is set at script size.
            Meaning::Primitive(Primitive::Nonscript) => {
                self.math_push(Item::NonScript);
                true
            }
            Meaning::Primitive(Primitive::Left) => {
                self.math_left();
                true
            }
            Meaning::Primitive(Primitive::Limits) => {
                self.math_limits(Limits::Always);
                true
            }
            Meaning::Primitive(Primitive::NoLimits) => {
                self.math_limits(Limits::Never);
                true
            }
            Meaning::Primitive(Primitive::DisplayLimits) => {
                self.math_limits(Limits::Normal);
                true
            }
            Meaning::Primitive(Primitive::EqNo) => {
                self.math_eqno(false);
                true
            }
            Meaning::Primitive(Primitive::LeqNo) => {
                self.math_eqno(true);
                true
            }
            Meaning::Primitive(Primitive::MathOrd) => {
                self.math_comp(Class::Ord);
                true
            }
            Meaning::Primitive(Primitive::MathOp) => {
                self.math_comp(Class::Op);
                true
            }
            Meaning::Primitive(Primitive::MathBin) => {
                self.math_comp(Class::Bin);
                true
            }
            Meaning::Primitive(Primitive::MathRel) => {
                self.math_comp(Class::Rel);
                true
            }
            Meaning::Primitive(Primitive::MathOpen) => {
                self.math_comp(Class::Open);
                true
            }
            Meaning::Primitive(Primitive::MathClose) => {
                self.math_comp(Class::Close);
                true
            }
            Meaning::Primitive(Primitive::MathPunct) => {
                self.math_comp(Class::Punct);
                true
            }
            Meaning::Primitive(Primitive::MathInner) => {
                self.math_comp(Class::Inner);
                true
            }
            Meaning::Primitive(Primitive::Overline) => {
                self.math_rule(true);
                true
            }
            Meaning::Primitive(Primitive::Underline) => {
                self.math_rule(false);
                true
            }
            Meaning::Primitive(Primitive::Mathaccent) => {
                let code = self.ex.scan_int() as u16;
                let accent = MathChar::new(((code >> 8) & 0x0F) as u8, u32::from(code & 0xFF));
                let body = self.read_math_nucleus();
                self.math_push(Item::Atom(Atom::new(
                    Class::Ord,
                    Nucleus::Accent { accent, body },
                )));
                true
            }
            Meaning::Primitive(Primitive::Mathchoice) => {
                let display = self.read_math_braced();
                let text = self.read_math_braced();
                let script = self.read_math_braced();
                let script_script = self.read_math_braced();
                self.math_push(Item::Choice {
                    display,
                    text,
                    script,
                    script_script,
                });
                true
            }
            Meaning::Primitive(Primitive::Radical) => {
                // The 27-bit delimiter names the sign; `prelum-math` uses the
                // square root's, which is what `\sqrt` expands to.
                let _ = self.ex.scan_int();
                let body = self.read_math_nucleus();
                self.math_push(Item::Atom(Atom::new(
                    Class::Ord,
                    Nucleus::Radical(Radical::new(body)),
                )));
                true
            }
            // A `\right` is consumed by the `\left` that opened the list.
            Meaning::Primitive(Primitive::Right) => true,
            // `\delimiter` is only read by `\left`, `\right` and `\radical`.
            Meaning::Primitive(Primitive::Delimiter) => {
                let _ = self.ex.scan_int();
                true
            }
            _ => false,
        }
    }

    /// `\eqno` and `\leqno` (tex.web:21745): the list so far is the body of
    /// the display and what follows is the equation number, up to the `$$`
    /// that closes it.
    fn math_eqno(&mut self, left: bool) {
        let misplaced = {
            let Some(state) = self.math_mut() else {
                return;
            };
            // Only a display formula at its own level has a line to number
            // (tex.web:21730); a second one would take the first away.
            if !state.display || state.body.is_some() {
                true
            } else {
                state.body = Some(finish_math(
                    std::mem::take(&mut state.items),
                    state.numerator.take(),
                    state.bar.take(),
                    state.delims,
                ));
                state.number_left = left;
                false
            }
        };
        if misplaced {
            self.diag(DiagnosticKind::MisplacedEqNo);
        }
    }

    /// `\limits` and `\nolimits`: where the operator at the tail puts its
    /// scripts.  A command with no operator in front of it does nothing.
    fn math_limits(&mut self, limits: Limits) {
        let Some(state) = self.math_mut() else {
            return;
        };
        if let Some(Item::Atom(atom)) = state.items.last_mut() {
            atom.limits = limits;
        }
    }

    /// `\mathord` and its seven relatives (tex.web:21968): one field becomes
    /// the nucleus of an atom of the class the command names.
    fn math_comp(&mut self, class: Class) {
        let items = self.read_math_nucleus();
        // A single character goes into the nucleus as it stands, so the box
        // model sees the same atom `a` would have made.
        let nucleus = match items.as_slice() {
            [Item::Atom(atom)] if matches!(atom.nucleus, Nucleus::Char(_)) => atom.nucleus.clone(),
            _ => Nucleus::List(items),
        };
        self.math_push(Item::Atom(Atom::new(class, nucleus)));
    }

    /// `\overline` and `\underline` (tex.web:21968): one field, with a rule
    /// above or below it.
    fn math_rule(&mut self, over: bool) {
        let body = self.read_math_nucleus();
        let nucleus = if over {
            Nucleus::Over(body)
        } else {
            Nucleus::Under(body)
        };
        self.math_push(Item::Atom(Atom::new(Class::Ord, nucleus)));
    }

    /// The nucleus of `\radical`: a braced group, one character, or one
    /// command that is a character.
    fn read_math_nucleus(&mut self) -> Vec<Item> {
        loop {
            let Some(token) = self.ex.next_expanded() else {
                return Vec::new();
            };
            let token = self.as_brace(token);
            match token {
                Token::Char(_, Catcode::BeginGroup) => return self.read_math_group(),
                Token::Char(_, Catcode::EndGroup) | Token::Char(_, Catcode::MathShift) => {
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    return Vec::new();
                }
                Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                    let code = self.ex.eqtb().code(Code::Math, ch) as u16;
                    return vec![self.math_item(code)];
                }
                Token::Cs(cs) => {
                    if self.math_primitive(cs) {
                        continue;
                    }
                    if let Some(item) = self.math_command(cs) {
                        return vec![item];
                    }
                    return Vec::new();
                }
                _ => {}
            }
        }
    }

    /// `\left`: read a delimiter, the body up to `\right`, and that
    /// delimiter, then make one inner atom of the pair (tex.web:22369).
    fn math_left(&mut self) {
        let left = self.scan_math_delimiter();
        self.push_math_level(MathState::new(false));
        while let Some(token) = self.ex.next_expanded() {
            let token = self.as_brace(token);
            if self.align_intercept(&token) {
                continue;
            }
            if let Token::Cs(cs) = token {
                if matches!(self.ex.eqtb().get(cs), Meaning::Primitive(Primitive::Right)) {
                    break;
                }
                // A box inside the pair is read by the interpreter's own
                // loop: it takes the math list off `self.math` while its body
                // is read, so this scanner must not read those tokens.
                if self.opens_a_box(cs) {
                    let depth = self.levels.len();
                    if self.execute(cs) {
                        self.run_until_level(depth);
                    }
                    continue;
                }
                self.math_control_sequence(cs);
            } else {
                self.math_token(token);
            }
        }
        let state = self.pop_math_level().expect("a state was set");
        let right = self.scan_math_delimiter();
        let body = finish_math(state.items, state.numerator, state.bar, state.delims);
        self.math_push(Item::Atom(Atom::new(
            Class::Inner,
            Nucleus::LeftRight(Box::new(LeftRight { left, right, body })),
        )));
    }

    /// Whether a control sequence opens a box group of its own.
    fn opens_a_box(&self, cs: Cs) -> bool {
        matches!(
            self.ex.eqtb().get(cs),
            Meaning::Primitive(
                Primitive::Hbox | Primitive::Vbox | Primitive::Vtop | Primitive::Vcenter
            )
        )
    }

    /// `scan_delimiter` (tex.web:22040): a character with a `\delcode`, or
    /// `\delimiter<27-bit code>`.  A character without one is the null
    /// delimiter, as TeX's error recovery does.
    fn scan_math_delimiter(&mut self) -> Delimiter {
        let Some(token) = self.ex.next_expanded() else {
            return Delimiter::NULL;
        };
        match token {
            Token::Char(ch, _) => {
                let code = self.ex.eqtb().code(Code::Delimiter, ch);
                if code < 0 {
                    Delimiter::NULL
                } else {
                    delimiter_of(code as u32)
                }
            }
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Primitive(Primitive::Delimiter) => delimiter_of(self.ex.scan_int() as u32),
                _ => Delimiter::NULL,
            },
            _ => Delimiter::NULL,
        }
    }

    /// `\over` and its two relatives: the list so far becomes the
    /// numerator.  A second bar in one list is TeX's "Ambiguous" case; the
    /// first one wins and the rest stays in the denominator.
    fn math_bar(&mut self, bar: Bar, delims: (Delimiter, Delimiter)) {
        let Some(state) = self.math_mut() else {
            return;
        };
        if state.numerator.is_some() {
            return;
        }
        state.numerator = Some(std::mem::take(&mut state.items));
        state.bar = Some(bar);
        state.delims = delims;
    }

    /// The two delimiters a `\overwithdelims` and its relatives name
    /// (tex.web:22272).
    fn two_delimiters(&mut self) -> (Delimiter, Delimiter) {
        let left = self.scan_math_delimiter();
        let right = self.scan_math_delimiter();
        (left, right)
    }

    /// A control sequence inside a formula: a `\mathchardef` character, or
    /// a `\chardef` one read through its `\mathcode`.
    pub(super) fn math_command(&mut self, cs: Cs) -> Option<Item> {
        match self.ex.eqtb().get(cs) {
            Meaning::MathChar(code) => Some(self.math_item(code)),
            Meaning::Char(ch) => {
                let code = self.ex.eqtb().code(Code::Math, ch) as u16;
                Some(self.math_item(code))
            }
            _ => None,
        }
    }

    /// The atom a packed math code makes.
    fn math_item(&mut self, code: u16) -> Item {
        // A "variable" class takes the family `\fam` names, which is what
        // `\rm`, `\bf` and their relatives set; any other class keeps the
        // family its math code carries (tex.web:13500).
        let family = if (code >> 12) & 0x0F == 7 {
            match self.ex.eqtb().int_par(IntPar::Fam) {
                0..=15 => self.ex.eqtb().int_par(IntPar::Fam) as u8,
                _ => ((code >> 8) & 0x0F) as u8,
            }
        } else {
            ((code >> 8) & 0x0F) as u8
        };
        let ch = u32::from(code & 0xFF);
        Item::Atom(Atom::new(
            class_of(code),
            Nucleus::Char(MathChar::new(family, ch)),
        ))
    }

    pub(super) fn math_push(&mut self, item: Item) {
        if let Some(state) = self.math_mut() {
            state.items.push(item);
        }
    }

    /// `^` or `_`: read one field and attach it to the atom at the tail.
    fn math_script(&mut self, superscript: bool) {
        let field = self.read_math_field();
        let Some(state) = self.math_mut() else {
            return;
        };
        if !matches!(state.items.last(), Some(Item::Atom(_))) {
            state
                .items
                .push(Item::Atom(Atom::new(Class::Ord, Nucleus::Empty)));
        }
        if let Some(Item::Atom(atom)) = state.items.last_mut() {
            let slot = if superscript {
                &mut atom.sup
            } else {
                &mut atom.sub
            };
            if slot.is_none() {
                *slot = Some(field);
            }
        }
    }

    /// One script field: a braced group, a character, or a command that is
    /// a character (`scan_math`, tex.web:21884).
    fn read_math_field(&mut self) -> Script {
        loop {
            let Some(token) = self.ex.next_expanded() else {
                return Script::List(Vec::new());
            };
            let token = self.as_brace(token);
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    let items = self.read_math_group();
                    if let [Item::Atom(atom)] = items.as_slice() {
                        if atom.sub.is_none() && atom.sup.is_none() {
                            if let Nucleus::Char(ch) = atom.nucleus {
                                return Script::Char(ch);
                            }
                        }
                    }
                    return Script::List(items);
                }
                Token::Char(_, Catcode::EndGroup) | Token::Char(_, Catcode::MathShift) => {
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    return Script::List(Vec::new());
                }
                Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                    let code = self.ex.eqtb().code(Code::Math, ch) as u16;
                    let item = self.math_item(code);
                    return Self::as_char(item);
                }
                Token::Cs(cs) => {
                    if self.math_primitive(cs) {
                        // A style command or a bar in a one-token field; the
                        // bar has no list to take, so it does nothing.
                        continue;
                    }
                    if let Some(item) = self.math_command(cs) {
                        return Self::as_char(item);
                    }
                    return Script::List(Vec::new());
                }
                _ => {}
            }
        }
    }

    /// A field that is one character keeps the character, so that
    /// `make_scripts` can test `is_char_node`.
    fn as_char(item: Item) -> Script {
        if let Item::Atom(atom) = &item {
            if atom.sub.is_none() && atom.sup.is_none() {
                if let Nucleus::Char(ch) = atom.nucleus {
                    return Script::Char(ch);
                }
            }
        }
        Script::List(vec![item])
    }

    /// One braced field of `\mathchoice`: the `{` is consumed here, then
    /// the list runs to its `}`.
    fn read_math_braced(&mut self) -> Vec<Item> {
        let Some(token) = self.ex.next_expanded() else {
            return Vec::new();
        };
        if !matches!(token, Token::Char(_, Catcode::BeginGroup)) {
            self.ex.push_back((token, SourceSpan::SYNTHETIC));
            return Vec::new();
        }
        self.read_math_group()
    }

    /// The items up to the `}` that closes the group just read.
    fn read_math_group(&mut self) -> Vec<Item> {
        self.push_math_level(MathState::new(false));
        while let Some(token) = self.ex.next_expanded() {
            let token = self.as_brace(token);
            // A cell's template ends with a marker only the alignment knows,
            // and `&`/`\cr` belong to the alignment too.
            if self.align_intercept(&token) {
                continue;
            }
            match &token {
                Token::Char(_, Catcode::EndGroup) => break,
                Token::Cs(cs) if self.opens_a_box(*cs) => {
                    // A box is read by the interpreter's own loop: it takes
                    // the math list while its body is read, so this scanner
                    // must not read those tokens.
                    let cs = *cs;
                    let depth = self.levels.len();
                    if self.execute(cs) {
                        self.run_until_level(depth);
                    }
                }
                _ => self.math_token(token),
            }
            if self.math_closed {
                self.math_closed = false;
                break;
            }
        }
        let state = self.pop_math_level().expect("a state was set");
        finish_math(state.items, state.numerator, state.bar, state.delims)
    }

    /// The formula of the innermost level, when that level is a formula.
    /// A box or an alignment inside one pushes a level of its own, and what
    /// is under it stays where it is.
    pub(super) fn math(&self) -> Option<&MathState> {
        self.levels.last().and_then(|level| level.math.as_ref())
    }

    /// The same, to append an atom to.
    fn math_mut(&mut self) -> Option<&mut MathState> {
        self.levels.last_mut().and_then(|level| level.math.as_mut())
    }

    /// `push_math` (tex.web:21923): a subformula is a level of the nest, so
    /// the enclosing formula needs no saving.
    fn push_math_level(&mut self, state: MathState) {
        self.push_level(Mode::Math, self.ex.lexer().line() as i32);
        if let Some(level) = self.levels.last_mut() {
            level.math = Some(state);
        }
    }

    /// `pop_nest` for a formula: the mlist the level was building.
    pub(super) fn pop_math_level(&mut self) -> Option<MathState> {
        let level = self.pop_level();
        level.and_then(|level| level.math)
    }

    /// The `$$` that closes a display (tex.web:22473): the second `$` is
    /// required, and a token that is not one goes back into the input.
    pub(super) fn close_display_shift(&mut self) {
        match self.ex.next_token() {
            Some(Token::Char(_, Catcode::MathShift)) => match self.ex.next_token() {
                Some(Token::Char(_, Catcode::MathShift)) => {}
                Some(token) => {
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    self.diag(DiagnosticKind::DisplayMathNotClosed);
                }
                None => self.diag(DiagnosticKind::DisplayMathNotClosed),
            },
            Some(token) => {
                self.ex.push_back((token, SourceSpan::SYNTHETIC));
                self.diag(DiagnosticKind::DisplayMathNotClosed);
            }
            None => self.diag(DiagnosticKind::DisplayMathNotClosed),
        }
    }

    /// The closing `$`: lay the list out and put the box in the current list.
    fn close_math(&mut self) {
        let Some(state) = self.pop_math_level() else {
            return;
        };
        let MathState {
            display,
            items,
            numerator,
            bar,
            body,
            number_left,
            delims,
        } = state;
        if display {
            self.close_display_shift();
        }
        // With a number, the list read after `\eqno` is the number and the
        // list set aside is the body; without one the list is the formula.
        let (formula, number) = match body {
            Some(body) => (
                body,
                Some((number_left, finish_math(items, numerator, bar, delims))),
            ),
            None => (finish_math(items, numerator, bar, delims), None),
        };
        let style = if display { Style::Display } else { Style::Text };
        let boxed = {
            let eqtb = self.ex.eqtb();
            let fonts = EqtbFonts(eqtb);
            let params = parameters(eqtb);
            mlist_to_hlist(&formula, style, &fonts, &params)
        };
        if !display {
            // `Finish math in text` (tex.web:22461): `\mathsurround` is glue
            // before and after the formula, which is how a document spaces
            // its formulas away from the text.  At plain.tex's zero it adds
            // nothing, so no nodes are made for it.
            let surround = self.ex.eqtb().dimen_par(DimenPar::MathSurround);
            if surround != 0 {
                self.push_node(Node::glue(Glue::new(surround, 0, 0).named(b"mathsurround")));
            }
            self.push_node(Node::HList(boxed));
            if surround != 0 {
                self.push_node(Node::glue(Glue::new(surround, 0, 0).named(b"mathsurround")));
            }
            return;
        }
        let number = number.map(|(left, items)| {
            let eqtb = self.ex.eqtb();
            let fonts = EqtbFonts(eqtb);
            let params = parameters(eqtb);
            (left, mlist_to_hlist(&items, Style::Text, &fonts, &params))
        });
        self.finish_display(boxed, number);
    }

    /// `Finish displayed math` (tex.web:22504): the formula is set on a line
    /// of its own, between the display skips and the pre/post penalties, with
    /// the equation number beside it or on a line of its own.
    ///
    /// The short skips are not chosen: that needs `\predisplaysize`, which
    /// this interpreter sets to "no line above" instead of measuring the line
    /// the display interrupted.
    fn finish_display(&mut self, body: HList, number: Option<(bool, HList)>) {
        let width = self.ex.eqtb().dimen_par(DimenPar::DisplayWidth);
        let indent = self.ex.eqtb().dimen_par(DimenPar::DisplayIndent);
        let quad = EqtbFonts(self.ex.eqtb())
            .font(Size::Text, 2)
            .and_then(|(_, tfm)| tfm.param(6))
            .unwrap_or(0);
        let pre = self.ex.eqtb().int_par(IntPar::PreDisplayPenalty);
        let post = self.ex.eqtb().int_par(IntPar::PostDisplayPenalty);

        let mut body = body;
        let mut number = number;
        let mut e = number.as_ref().map_or(0, |(_, boxed)| boxed.dims.width);
        let q = if number.is_some() { e + quad } else { 0 };
        // Squeeze the formula before giving up the number, which goes on a
        // line of its own when it cannot share this one (tex.web:22541).
        if body.dims.width + q > width {
            let shrink = total_shrink(&body.list);
            if e != 0 && (body.dims.width - shrink + q <= width || has_infinite_shrink(&body.list))
            {
                body = HList::packed(std::mem::take(&mut body.list), Target::To(width - q));
            } else {
                e = 0;
                if body.dims.width > width {
                    body = HList::packed(std::mem::take(&mut body.list), Target::To(width));
                }
            }
        }
        let w = body.dims.width;
        // The display is centered; when the number would come within twice
        // its width of the formula, the formula moves left of it, unless it
        // starts with glue the user set to place it precisely (tex.web:22565).
        let mut d = (width - w + 1) / 2;
        if e > 0 && d < 2 * e {
            d = (width - w - e + 1) / 2;
            if matches!(body.list.first(), Some(Node::Glue(_))) {
                d = 0;
            }
        }
        let left = number.as_ref().is_some_and(|(left, _)| *left);
        // The short skips are for a display that has room above it: when the
        // paragraph's last line reaches past the display's left edge, or the
        // number itself is on the left, the full skips are used
        // (tex.web:22580).
        let pre_size = self.ex.eqtb().dimen_par(DimenPar::PreDisplaySize);
        let (above, below_par) = if d + indent <= pre_size || left {
            (GluePar::AboveDisplaySkip, GluePar::BelowDisplaySkip)
        } else {
            (
                GluePar::AboveDisplayShortSkip,
                GluePar::BelowDisplayShortSkip,
            )
        };

        self.push_node(Node::Penalty(pre));
        if left && e == 0 {
            // `\leqno` with no room: the number takes the line above.
            if let Some((_, boxed)) = number.take() {
                self.push_shifted(boxed, indent);
            }
            self.push_node(Node::Penalty(INF_PENALTY));
        } else {
            self.push_display_glue(above);
        }

        let mut line = if e > 0 {
            let (left, boxed) = number.take().expect("the number was measured");
            let mut list = Vec::new();
            if left {
                list.push(Node::HList(boxed));
                list.push(Node::Kern(width - w - e));
                list.push(Node::HList(body));
            } else {
                list.push(Node::HList(body));
                list.push(Node::Kern(width - w - e - d));
                list.push(Node::HList(boxed));
            }
            HList::packed(list, Target::Natural)
        } else {
            body
        };
        line.shift = indent + if left && e > 0 { 0 } else { d };
        self.push_node(Node::HList(line));

        let mut below = true;
        if let Some((_, boxed)) = number.take() {
            // `\eqno` with no room: the number takes the line below, and no
            // glue follows it (tex.web:22604).
            self.push_node(Node::Penalty(INF_PENALTY));
            let x = indent + width - boxed.dims.width;
            self.push_shifted(boxed, x);
            below = false;
        }
        self.push_node(Node::Penalty(post));
        if below {
            self.push_display_glue(below_par);
        }
        self.resume_after_display();
    }

    /// Append a box to the current vertical list, moved right by `shift`.
    fn push_shifted(&mut self, mut boxed: HList, shift: i32) {
        boxed.shift = shift;
        self.push_node(Node::HList(boxed));
    }

    /// Append one of the four display skips, named so `\showbox` prints the
    /// parameter it came from.
    pub(super) fn push_display_glue(&mut self, par: GluePar) {
        let glue = box_glue(self.ex.eqtb().glue_par(par)).named(par.name());
        self.push_node(Node::glue(glue));
    }

    /// `resume_after_display` (tex.web:22527): text after a display starts a
    /// new paragraph with no indent and no `\everypar`, one optional space
    /// after the `$$` ignored.
    pub(super) fn resume_after_display(&mut self) {
        self.push_level(Mode::Horizontal, self.ex.lexer().line() as i32);
        let token = self.ex.next_token();
        match token {
            Some(Token::Char(b' ', Catcode::Space)) => {}
            Some(token) => self.ex.push_back((token, SourceSpan::SYNTHETIC)),
            None => {}
        }
    }
}

/// The pair a bar without delimiters carries.
const NULL_DELIMS: (Delimiter, Delimiter) = (Delimiter::NULL, Delimiter::NULL);

/// `inf_penalty` (tex.web:3258): the penalty that forbids a break between a
/// display and the number that could not share its line.
const INF_PENALTY: i32 = 10_000;

/// The shrink available in a list, which decides whether a display can be
/// squeezed beside its equation number (tex.web:22541).
fn total_shrink(nodes: &[Node]) -> i32 {
    nodes
        .iter()
        .map(|node| match node {
            Node::Glue(glue) if glue.shrink_order == Order::Normal => glue.shrink,
            _ => 0,
        })
        .sum()
}

/// Whether a list holds glue of infinite shrink order, which lets a display
/// shrink by any amount.
fn has_infinite_shrink(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Glue(glue) => glue.shrink_order != Order::Normal,
        _ => false,
    })
}

/// `\predisplaysize` for one line (tex.web:21781): the width its last visible
/// box or character reaches, plus two ems, or `\maxdimen` when glue the box
/// stretched or shrank comes before that, because then the line has no
/// natural width to speak of.
fn natural_width(line: &HList, quad: i32) -> i32 {
    let mut v = line.shift + 2 * quad;
    let mut w = -MAX_DIMEN;
    for node in &line.list {
        let (width, visible) = match node {
            Node::Glyph(glyph) => (glyph.dims.width, true),
            Node::Ligature(ligature) => (ligature.dims.width, true),
            Node::HList(boxed) => (boxed.dims.width, true),
            Node::VList(boxed) => (boxed.dims.width, true),
            Node::Rule(rule) => (rule.dims.width, true),
            Node::Leaders(leaders) => (leaders.glue.width, true),
            Node::Kern(width) => (*width, false),
            Node::Glue(glue) => {
                if stretches(glue, line.setting) {
                    v = MAX_DIMEN;
                }
                (glue.width, false)
            }
            // A whatsit has a width but is not something to look at; the
            // rest of the nodes take no room in a line at all.
            Node::Special(_) | Node::Write(_) | Node::SavePos => (0, false),
            _ => (0, false),
        };
        if v < MAX_DIMEN {
            v += width;
        }
        if visible {
            if v < MAX_DIMEN {
                w = v;
            } else {
                return MAX_DIMEN;
            }
        }
    }
    w
}

/// Whether `glue` is the glue the box actually stretched or shrank, which is
/// what makes a line's natural width meaningless (`Let |d| be the natural
/// width of this glue`, tex.web:21821).
fn stretches(glue: &Glue, setting: GlueSetting) -> bool {
    match setting.sign {
        Sign::Stretching => glue.stretch_order == setting.order && glue.stretch != 0,
        Sign::Shrinking => glue.shrink_order == setting.order && glue.shrink != 0,
        Sign::Normal => false,
    }
}

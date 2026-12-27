//! Math mode: the `mmode` cases of `main_control`.
//!
//! TeX builds an mlist in `scan_math` (tex.web:21884) and turns it into an
//! hlist in `mlist_to_hlist` (tex.web:14256).  The second half lives in
//! `prelum-math`; this file is the first half.  A formula is a *level* of the
//! interpreter's nest (`Mode::Math`, `Level::math`), not a reader of its own:
//! `$` pushes one (tex.web:21923), a braced subformula pushes another, and the
//! closing `}` is an ordinary group close whose group code says what to do
//! with the list (`fin_mlist`, tex.web:22210; `handle_right_brace`,
//! tex.web:20716).  The design and its evidence are in
//! `docs/notes/math-architecture.md`.
//!
//! The font table and the math parameters come from the eqtb, so a
//! document's `\textfont3`, `\thickmuskip`, `\scriptspace` and the rest are
//! what the formula sees.  `prelum-math` itself never reads a token or an
//! eqtb entry.

use std::cell::RefCell;

use prelum_box::{DirKind, HList, MathNode, Node, Order, Target, MAX_DIMEN};
use prelum_font::Metrics;
use prelum_input::{Catcode, Cs, Personality, SourceSpan, Token};
use prelum_math::{
    mlist_to_hlist_with, Atom, Bar, Class, Delimiter, Fraction, Item, LeftRight, Limits, Lost,
    MathChar, MathFonts, Nucleus, Parameters, Radical, Script, Size, Style,
};

/// The null delimiter `.`, which `off_save` (tex.web:20687)
/// inserts as the right half of a `\left` group that a `$` ended.
fn null_delimiter() -> Delimiter {
    Delimiter::new(MathChar::new(0, 0), MathChar::new(0, 0))
}

use crate::diag::DiagnosticKind;
use crate::eqtb::{
    Code, DimenPar, Eqtb, GluePar, IntPar, MathSize, Meaning, Primitive, ACTIVE_MATH_CHAR,
};

use super::{
    box_glue, eqtb_glue, infinite_glue, tail_measure as node_tail_measure, Group, GroupInfo,
    GroupShow, Interpreter, MathShiftKind, Mode,
};

/// A formula being built: the `cur_list` of a math level.
pub(super) struct MathState {
    /// `$$` rather than `$`.
    pub(super) display: bool,
    /// LuaTeX's current style while this level is scanned, for `\mathstyle`.
    pub(super) style: Style,
    /// The atoms read so far.
    pub(super) items: Vec<Item>,
    /// The numerator taken by `\over`, `\atop` or `\above`, if one came.
    pub(super) numerator: Option<Vec<Item>>,
    /// Its bar.
    pub(super) bar: Option<Bar>,
    /// This level is the equation number of a display, opened by
    /// `\eqno`/`\leqno` (tex.web:21745).
    pub(super) eqno: bool,
    /// Whether the number goes on the left (`\leqno`).
    number_left: bool,
    /// The delimiter pair a `\overwithdelims` and its relatives put around
    /// the fraction (tex.web:22260).
    pub(super) delims: (Delimiter, Delimiter),
    /// The opening delimiter of the `\left` group this level belongs to, if
    /// any.  TeX keeps the `left_noad` in the list itself; this engine keeps
    /// it beside the list, and `\showlists` needs it back for the incomplete
    /// fraction's numerator.
    pub(super) left: Option<Delimiter>,
    /// What `\lastkern`, `\lastskip`, `\lastpenalty` and `\lastnodetype`
    /// read from the tail of this mlist: the same tuple `tail_measure` gives
    /// for a list of nodes.  A noad reports type 15 ("math mode node",
    /// etex.ch:1276).
    pub(super) tail: (i32, crate::eqtb::Glue, i32, i32),
}

/// The tail quantities for one mlist item (etex.ch:1276): noads and style
/// nodes report 15, nodes keep their normal type, and a char node is gone
/// (there are no char items without a nucleus).
fn math_tail_measure(item: Option<&Item>) -> (i32, crate::eqtb::Glue, i32, i32) {
    let zero = crate::eqtb::Glue::default();
    match item {
        None => (0, zero, 0, -1),
        Some(Item::Kern(w)) | Some(Item::ExplicitKern(w)) | Some(Item::MuKern(w)) => {
            (*w, zero, 0, 12)
        }
        Some(Item::Penalty(p)) => (0, zero, *p, 13),
        Some(Item::Glue(g)) | Some(Item::MuGlue(g)) => (0, eqtb_glue(g), 0, 11),
        Some(Item::Leaders(l)) => (0, eqtb_glue(&l.glue), 0, 11),
        Some(Item::NonScript) => (0, zero, 0, 11),
        Some(Item::Node(n)) => node_tail_measure(Some(n)),
        Some(_) => (0, zero, 0, 15),
    }
}

impl MathState {
    fn at_style(style: Style) -> MathState {
        let mut state = MathState::new(false);
        state.style = style;
        state
    }

    fn new(display: bool) -> MathState {
        MathState {
            display,
            style: if display {
                Style::Display
            } else {
                Style::Text
            },
            items: Vec::new(),
            numerator: None,
            bar: None,
            eqno: false,
            number_left: false,
            delims: (Delimiter::NULL, Delimiter::NULL),
            left: None,
            tail: math_tail_measure(None),
        }
    }
}

/// Where the list a math group builds goes when its group closes.
///
/// This is TeX's group code plus the `saved(0)` pointer the code carries
/// (`math_group`, tex.web:22331): the field the group was opened to fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum MathDest {
    /// The `$...$` level itself: the list is the formula.
    Formula,
    /// The nucleus of the atom at `atom` in the enclosing level.
    Nucleus { atom: usize },
    /// The body inside that atom's nucleus: a radical's argument, an
    /// accent's base, an over- or underline.
    Body { atom: usize },
    /// The superscript (`sup`) or subscript of the atom at `atom`.
    Script { atom: usize, sup: bool },
    /// A `\left...\right` body.  `\right` reads the closing delimiter and
    /// finishes the group itself.
    Left { left: Delimiter },
}

/// The three `\textfont`/`\scriptfont`/`\scriptscriptfont` tables as
/// [`MathFonts`].
struct EqtbFonts<'a> {
    eqtb: &'a Eqtb,
    /// The fields `fetch` complained about, in the order the conversion met
    /// them.  The eqtb is borrowed for the whole conversion, so they are
    /// reported once the box is made.
    lost: RefCell<Vec<Lost>>,
}

impl<'a> EqtbFonts<'a> {
    fn new(eqtb: &'a Eqtb) -> EqtbFonts<'a> {
        EqtbFonts {
            eqtb,
            lost: RefCell::new(Vec::new()),
        }
    }

    /// Take what the conversion found, leaving it empty.
    fn take_lost(&self) -> Vec<Lost> {
        std::mem::take(&mut self.lost.borrow_mut())
    }
}

impl MathFonts for EqtbFonts<'_> {
    fn font(&self, size: Size, family: u8) -> Option<(u16, &dyn Metrics)> {
        let id = self.eqtb.math_font(math_size(size), family);
        self.eqtb.font(id).metrics.as_ref().map(|m| (id, m.metrics()))
    }

    fn skew_char(&self, size: Size, family: u8) -> i32 {
        let id = self.eqtb.math_font(math_size(size), family);
        self.eqtb.font(id).skew_char
    }

    /// `\fontdimen` writes the font definition, so the axis height (fontdimen
    /// 22 of the symbol font) is read from there, not from the metric file
    /// (tex.web:13834, 13968).  A native OpenType math font maps the TFM
    /// parameter index through its MATH table (`mathsy_param`/`mathex_param`).
    fn param(&self, size: Size, family: u8, index: usize) -> Option<i32> {
        let id = self.eqtb.math_font(math_size(size), family);
        self.eqtb.font(id).params.get(index).copied()
    }

    fn mathsy_param(&self, size: Size, family: u8, index: usize) -> Option<i32> {
        let id = self.eqtb.math_font(math_size(size), family);
        let font = self.eqtb.font(id);
        match font.metrics.as_ref()? {
            crate::FontMetrics::Tfm(_) => font.params.get(index).copied(),
            metrics => metrics.metrics().mathsy_param(index),
        }
    }

    fn mathex_param(&self, size: Size, family: u8, index: usize) -> Option<i32> {
        let id = self.eqtb.math_font(math_size(size), family);
        let font = self.eqtb.font(id);
        match font.metrics.as_ref()? {
            crate::FontMetrics::Tfm(_) => font.params.get(index).copied(),
            metrics => metrics.metrics().mathex_param(index),
        }
    }

    fn lost(&self, lost: Lost) {
        self.lost.borrow_mut().push(lost);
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
        rel_penalty: eqtb.int_par(IntPar::RelPenalty),
        bin_op_penalty: eqtb.int_par(IntPar::BinOpPenalty),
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

/// The class a wide math code names: bits 21..23 (xetex.h:80).
///
/// Class 7 is the *variable* class of a letter or digit, which TeX sets as
/// an ordinary noad in the current family (tex.web:13540); it is not the
/// inner class of `\mathinner`.
fn class_of_wide(code: u32) -> Class {
    match (code >> 21) & 0x07 {
        1 => Class::Op,
        2 => Class::Bin,
        3 => Class::Rel,
        4 => Class::Open,
        5 => Class::Close,
        6 => Class::Punct,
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

/// A wide delimiter code as a Delimiter: family in bits 21..28 and the
/// scalar in 0..20, with the same character used at both sizes
/// (xetex.web:27954).
fn delimiter_of_wide(code: u32) -> Delimiter {
    let family = ((code >> 21) & 0xFF) as u8;
    let scalar = code & 0x1F_FFFF;
    let ch = MathChar::new(family, scalar);
    Delimiter::new(ch, ch)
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
                align: prelum_math::FractionAlign::Center,
            })),
        ))],
        _ => items,
    }
}

/// A field that is one character keeps the character, so that
/// `make_scripts` can test `is_char_node`.
fn script_of(list: Vec<Item>) -> Script {
    if let [Item::Atom(atom)] = list.as_slice() {
        if atom.sub.is_none() && atom.sup.is_none() {
            if let Nucleus::Char(ch) = atom.nucleus {
                return Script::Char(ch);
            }
        }
    }
    Script::List(list)
}

impl Interpreter {
    // ------------------------------------------------------------
    // The levels
    // ------------------------------------------------------------

    /// The formula of the innermost level, when that level is a formula.
    /// A box or an alignment inside one pushes a level of its own, and what
    /// is under it stays where it is.
    pub(super) fn math(&self) -> Option<&MathState> {
        self.levels.last().and_then(|level| level.math.as_ref())
    }

    /// The same, to append an atom to.
    /// `flush_math` (tex.web:15364): the formula being built is thrown away,
    /// which is what an improper `\halign` in a display does.
    pub(super) fn flush_math(&mut self) {
        let measure = {
            let Some(state) = self.math_mut() else {
                return;
            };
            state.items.clear();
            state.numerator = None;
            state.bar = None;
            state.tail = math_tail_measure(None);
            state.tail
        };
        self.remember(measure);
    }

    fn math_mut(&mut self) -> Option<&mut MathState> {
        self.levels.last_mut().and_then(|level| level.math.as_mut())
    }

    /// The items of the innermost formula, for a field to be written into.
    fn math_items_mut(&mut self) -> Option<&mut Vec<Item>> {
        self.math_mut().map(|state| &mut state.items)
    }

    /// `push_math` (tex.web:21923): a formula is a level of the nest, so the
    /// enclosing one needs no saving.
    fn push_math_level(&mut self, state: MathState) {
        let display = state.display;
        let style = state.style;
        // `push_nest` starts every level at `prev_graf:=0` (tex.web:4379),
        // but the reference engine reports the enclosing line count inside a
        // formula: after a two-line paragraph `$$\message{[\the\prevgraf]}$$`
        // prints 2, an inline `$...$` in that paragraph prints 2 as well, and
        // a `{...}` or `\left...\right` inside the display prints 2; only a
        // `\vcenter` resets it, because that is a box level.
        let prev_graf = self.ex.eqtb().int_par(IntPar::PrevGraf);
        self.push_level(Mode::Math, self.ex.lexer().line() as i32);
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::PrevGraf, prev_graf, true);
        if let Some(level) = self.levels.last_mut() {
            level.math = Some(state);
        }
        // `\tracingcommands` prints `display math mode` or `math mode`
        // from the sign of TeX's `mode`, which `Mode::Math` merges.
        self.ex.set_display_math(display);
        self.ex.set_math_style(Some(style.code()));
    }

    /// `pop_nest` for a formula: the mlist the level was building.
    pub(super) fn pop_math_level(&mut self) -> Option<MathState> {
        self.pop_level().and_then(|level| level.math)
    }

    /// `fin_mlist` (tex.web:22210): finish the innermost formula's list,
    /// fraction bar and all, and pop its level.
    pub(super) fn finish_math_level(&mut self) -> Vec<Item> {
        match self.pop_math_level() {
            Some(state) => finish_math(state.items, state.numerator, state.bar, state.delims),
            None => Vec::new(),
        }
    }

    /// Push a math group whose list goes to `dest` when it closes.  The group
    /// is both an eqtb group and a level, as in TeX (tex.web:22331).
    fn open_math_group(&mut self, dest: MathDest) {
        let style = self.math().map_or(Style::Text, |state| state.style);
        self.ex.begin_group();
        self.push_group(Group::Math { dest });
        self.push_math_level(MathState::at_style(style));
    }

    /// Open the `$`/`$$` formula level, recording whether it is display or
    /// inline for `\showgroups` (etex.ch:3578).
    fn open_formula_group(&mut self, display: bool) {
        self.ex.begin_group();
        let line = self.ex.lexer().line();
        let kind = if display {
            MathShiftKind::Display
        } else {
            MathShiftKind::Inline
        };
        self.push_group_with(
            Group::Math {
                dest: MathDest::Formula,
            },
            GroupInfo {
                code: 15,
                line,
                show: GroupShow::MathShift(kind),
            },
        );
        self.push_math_level(MathState::new(display));
    }

    /// Open a `\left` or `\middle` body.  Both are `math_left_group` in
    /// e-TeX; `middle` only changes what `\showgroups` prints.
    fn open_math_left_group(&mut self, left: Delimiter, middle: bool) {
        let style = self.math().map_or(Style::Text, |state| state.style);
        self.ex.begin_group();
        let line = self.ex.lexer().line();
        self.push_group_with(
            Group::Math {
                dest: MathDest::Left { left },
            },
            GroupInfo {
                code: 16,
                line,
                show: GroupShow::MathLeft { middle },
            },
        );
        self.push_math_level(MathState::at_style(style));
        if let Some(state) = self.math_mut() {
            state.left = Some(left);
        }
    }

    /// Open one branch of a `\mathchoice`: a `math_choice_group` whose
    /// saved branch counter is `which` (etex.ch:22160).
    fn open_choice_group(&mut self, which: u8, choices: [Vec<Item>; 4], line: u32) {
        let style = self.math().map_or(Style::Text, |state| state.style);
        self.ex.begin_group();
        self.push_group_with(
            Group::MathChoice { which, choices },
            GroupInfo {
                code: 13,
                line,
                show: GroupShow::MathChoice { which },
            },
        );
        self.push_math_level(MathState::at_style(style));
    }

    /// Append an atom to the formula the main loop is reading.
    pub(super) fn math_push(&mut self, item: Item) {
        let measure = {
            let Some(state) = self.math_mut() else {
                return;
            };
            state.items.push(item);
            state.tail = math_tail_measure(state.items.last());
            state.tail
        };
        self.remember(measure);
    }

    /// Append a noad with the given nucleus and return its index, which is
    /// what a field pushed for it is addressed by.
    fn push_placeholder(&mut self, nucleus: Nucleus) -> usize {
        let (at, measure) = {
            let Some(state) = self.math_mut() else {
                return 0;
            };
            state
                .items
                .push(Item::Atom(Atom::new(Class::Ord, nucleus)));
            state.tail = math_tail_measure(state.items.last());
            (state.items.len() - 1, state.tail)
        };
        self.remember(measure);
        at
    }

    // ------------------------------------------------------------
    // `$`
    // ------------------------------------------------------------

    /// The `$` that opens or closes a formula.
    pub(super) fn math_shift(&mut self) {
        if self.math().is_some() {
            // Only the `$` level is closed by `$`.  Inside a subformula TeX
            // ends the group it is in and reads the `$` again (`off_save`,
            // tex.web:20960), which turns `$a{$}$` into `$a{}$`.
            if matches!(
                self.groups.last(),
                Some(Group::Math {
                    dest: MathDest::Formula
                })
            ) {
                let eqno = self
                    .levels
                    .last()
                    .and_then(|level| level.math.as_ref())
                    .is_some_and(|state| state.eqno);
                if eqno {
                    self.close_eqno_math();
                } else {
                    self.close_math();
                }
            } else if self.groups.is_empty() {
                // `off_save` at the bottom level: there is no group left to
                // insert a match for, so TeX drops the token instead
                // (tex.web:20661).  Pushing it back would read it again with
                // the same state and never get anywhere.
                self.diag(DiagnosticKind::ExtraMathShift);
            } else {
                // `off_save` (tex.web:20659): the token cannot be used here.
                self.off_save(Token::Char('$', Catcode::MathShift), SourceSpan::SYNTHETIC);
            }
            return;
        }
        // A `$` in vertical mode starts a paragraph and is read again there
        // (tex.web:21105): `back_input; new_graf(true)`.  The token has to go
        // back *before* the paragraph starts, so that `\everypar` runs in
        // text mode and not inside the formula.
        if !self.mode().is_horizontal() {
            self.ex
                .push_back((Token::Char('$', Catcode::MathShift), SourceSpan::SYNTHETIC));
            self.new_graf(true);
            return;
        }
        // TeX looks at the token after `$` with `get_token`, so an expanded
        // `$` does not start a display formula.  The second `$` is consumed
        // here: it belongs to this formula's opening, not to its body.
        //
        // Only a paragraph has display math: in an `\hbox` the mode is
        // restricted and `$$` is two empty inline formulas, as in TeX
        // (tex.web:21715 tests `mode>0`).
        let display = self.mode() == Mode::Horizontal && self.take_display_shift();
        let display_params = if display {
            Some(self.start_display())
        } else {
            None
        };
        self.open_formula_group(display);
        if let Some(state) = self.math_mut() {
            state.display = display;
        }
        self.ex.set_display_math(display);
        // `push_math` then writes four values in this order (tex.web:21770):
        // `\fam`, `\predisplaysize`, `\displaywidth`, `\displayindent`.
        // The order is what `\tracingrestores` prints, reversed.
        // `\fam` starts at -1, so a letter keeps the family its math code
        // names; `\everymath`/`\everydisplay` is read inside the formula,
        // which is where LaTeX puts `\check@mathfonts`.
        self.ex.eqtb_mut().set_int_par(IntPar::Fam, -1, false);
        if let Some((indent, width, size)) = display_params {
            let eqtb = self.ex.eqtb_mut();
            eqtb.set_dimen_par(DimenPar::PreDisplaySize, size, false);
            eqtb.set_dimen_par(DimenPar::DisplayWidth, width, false);
            eqtb.set_dimen_par(DimenPar::DisplayIndent, indent, false);
        }
        let (every, kind) = if display {
            (
                crate::eqtb::ToksPar::EveryDisplay,
                crate::expand::TokenListKind::EveryDisplay,
            )
        } else {
            (
                crate::eqtb::ToksPar::EveryMath,
                crate::expand::TokenListKind::EveryMath,
            )
        };
        let tokens = self.ex.eqtb().toks_par(every).to_vec();
        if !tokens.is_empty() {
            self.ex.push_tokens_as(tokens, kind);
        }
    }

    /// `Go into display math mode` (tex.web:21760): the paragraph so far is
    /// cut into lines and the display gets a line of its own.
    ///
    /// The display counts as three lines, so its width and indent are those
    /// `\parshape` or `\hangindent` give line `\prevgraf+2` (tex.web:21836).
    /// Returns the `\displayindent`, `\displaywidth` and `\predisplaysize`
    /// the display runs with.  They are set *inside* the display's group --
    /// `push_math` opens `math_shift_group` and then writes them
    /// (tex.web:21770) -- so the caller sets them once the group exists and
    /// a `{restoring \displaywidth=...}` line comes out where tex prints
    /// one.
    fn start_display(&mut self) -> (i32, i32, i32) {
        // `\predisplaysize` (tex.web:21781): the natural width the last line
        // of the paragraph reaches, plus two ems, or `\maxdimen` when that
        // line was stretched or shrunk.  The short display skips are chosen
        // from it in `finish_display`.  The paragraph breaker measures the
        // final packed line before it becomes a page contribution.
        let size = if self.list().is_empty() {
            // `\noindent$$` or a display that opens a paragraph: there is
            // nothing to break, and TeX drops the empty level.
            let _ = self.pop_level();
            -MAX_DIMEN
        } else {
            self.break_paragraph(true).unwrap_or(-MAX_DIMEN)
        };
        // e-TeX's `\predisplaydirection` (etex.ch:3847, 3852): the paragraph
        // line before the display leaves the LR stack open in a direction, or
        // empty for ordinary left-to-right text.  The sign is the side the
        // display line starts from.
        let pre_dir = if self.ex.eqtb().int_par(IntPar::TeXXeTstate) > 0 {
            match self.lr_stack.last() {
                None => 0,
                Some(DirKind::BeginR | DirKind::EndR) => -1,
                Some(_) => 1,
            }
        } else {
            0
        };
        self.ex.set_predisplay_direction(pre_dir);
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
        (indent, width, size)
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

    // ------------------------------------------------------------
    // One token
    // ------------------------------------------------------------

    /// One token of a formula, with the level of the nest that is current.
    pub(super) fn math_token(&mut self, token: Token) {
        match &token {
            // `mmode+left_brace`: a noad is appended and the group scans into
            // its nucleus (tex.web:21868).
            Token::Char(_, Catcode::BeginGroup) => {
                let atom = self.push_placeholder(Nucleus::Empty);
                self.open_math_group(MathDest::Nucleus { atom });
            }
            // `handle_right_brace` (tex.web:20716): the innermost group's
            // code says whether this ends a subformula, a `\left` or the
            // formula itself.
            Token::Char(_, Catcode::EndGroup) => self.end_group(),
            Token::Char(_, Catcode::MathShift) => self.math_shift(),
            Token::Char(_, Catcode::Superscript) => self.math_scripts(true),
            Token::Char(_, Catcode::Subscript) => self.math_scripts(false),
            // A space in a formula is ignored; `\ ` is the way to ask for
            // one.
            Token::Char(' ', Catcode::Space) => {}
            Token::Char(ch, Catcode::Letter | Catcode::Other) => self.set_math_char(*ch),
            // A tab mark outside one of an alignment's cells is misplaced
            // (tex.web:21600).
            Token::Char(_, Catcode::AlignTab) => self.diag(DiagnosticKind::MisplacedAlignmentTab),
            _ => {}
        }
    }

    /// `set_math_char` (tex.web:21930): a character of the formula, with the
    /// class, family and glyph its math code names.
    pub(super) fn set_math_char(&mut self, ch: char) {
        let xetex = self.personality() == Personality::XeTeX;
        let code = self.math_code_of(ch);
        let active = if xetex {
            code == ACTIVE_MATH_CHAR
        } else {
            code >= 0x8000
        };
        if active {
            // An active math code says "use the character's active meaning"
            // (tex.web:21910, xetex.web:26538).  A character with no
            // meaning -- the space of plain.tex's table -- is skipped.
            let cs = self
                .ex
                .lexer_mut()
                .interner_mut()
                .intern_active(u32::from(ch));
            if !matches!(self.ex.eqtb().get(cs), Meaning::Relax | Meaning::Undefined) {
                self.ex
                    .push_back((Token::Char(ch, Catcode::Active), SourceSpan::SYNTHETIC));
            }
            return;
        }
        let item = self.math_item(code);
        self.math_push(item);
    }

    /// The math code of a scalar in the encoding the personality uses: the
    /// dense 256-entry table under pdftex, and XeTeX's scalar-keyed table
    /// under xetex (xetex.web:5748).
    fn math_code_of(&self, ch: char) -> u32 {
        if self.personality() == Personality::XeTeX {
            self.ex.eqtb().wide_math_code(u32::from(ch))
        } else {
            self.ex
                .eqtb()
                .code(Code::Math, u8::try_from(ch).unwrap_or(0)) as u32
        }
    }

    /// `sub_sup` (tex.web:22176): `^` or `_` attaches a field to the atom at
    /// the tail, or to a dummy atom when the tail cannot take one.
    fn math_scripts(&mut self, superscript: bool) {
        let Some(state) = self.math_mut() else {
            return;
        };
        let usable = match state.items.last() {
            Some(Item::Atom(atom)) => {
                if superscript {
                    atom.sup.is_none()
                } else {
                    atom.sub.is_none()
                }
            }
            _ => false,
        };
        if !usable {
            // `x^1^2` becomes `x^1{}^2` (tex.web:22197).
            state
                .items
                .push(Item::Atom(Atom::new(Class::Ord, Nucleus::Empty)));
        }
        let atom = state.items.len() - 1;
        self.scan_math_field(MathDest::Script {
            atom,
            sup: superscript,
        });
    }

    /// `scan_math` (tex.web:21884): one field — a braced group, one
    /// character, or one command that is a character.  A braced field pushes
    /// a level and returns; the rest fill `dest` here.
    fn scan_math_field(&mut self, dest: MathDest) {
        loop {
            let Some(token) = self.ex.next_expanded() else {
                return;
            };
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    self.open_math_group(dest);
                    return;
                }
                Token::Char(_, Catcode::EndGroup | Catcode::MathShift) => {
                    // A field with no braces is empty; the token belongs to
                    // whatever encloses the field.
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    return;
                }
                Token::Char(' ', Catcode::Space) => {}
                Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                    let code = self.math_code_of(ch);
                    let xetex = self.personality() == Personality::XeTeX;
                    let active = if xetex {
                        code == ACTIVE_MATH_CHAR
                    } else {
                        code >= 0x8000
                    };
                    if active {
                        let cs = self
                            .ex
                            .lexer_mut()
                            .interner_mut()
                            .intern_active(u32::from(ch));
                        if !matches!(self.ex.eqtb().get(cs), Meaning::Relax | Meaning::Undefined) {
                            self.ex.push_back((
                                Token::Char(ch, Catcode::Active),
                                SourceSpan::SYNTHETIC,
                            ));
                        }
                        continue;
                    }
                    let item = self.math_item(code);
                    self.place_math_item(dest, item);
                    return;
                }
                Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                    // `\relax` and a brace by another name are read through,
                    // as TeX's non-blank non-relax scan does (tex.web:21884).
                    Meaning::Relax => {}
                    Meaning::CharToken { ch, cat } => {
                        self.ex
                            .push_back((Token::Char(ch, cat), SourceSpan::SYNTHETIC));
                    }
                    Meaning::MathChar(code) | Meaning::UMathChar(code) => {
                        let item = self.math_item(code);
                        self.place_math_item(dest, item);
                        return;
                    }
                    Meaning::Char(ch) => {
                        let code = self.math_code_of(ch);
                        let item = self.math_item(code);
                        self.place_math_item(dest, item);
                        return;
                    }
                    // `char_num` (tex.web:21893): `\char<8-bit>` is read
                    // again as `char_given`, which is the same field a plain
                    // character sets -- including the active-character test.
                    Meaning::Primitive(Primitive::Char) => {
                        let value = self.ex.scan_int();
                        let ch = self.ex.char_code(value);
                        self.ex
                            .push_back((Token::Char(ch, Catcode::Other), SourceSpan::SYNTHETIC));
                    }
                    // `\mathchar` in a field sets the field's character
                    // (`math_char_num` in `scan_math`).
                    Meaning::Primitive(Primitive::Mathchar) => {
                        let code = self.ex.scan_int() as u32;
                        let item = self.math_item(code);
                        self.place_math_item(dest, item);
                        return;
                    }
                    // `\Umathchar` and `\Umathcharnum` are the extended
                    // spellings of `math_char_num` in `scan_math`
                    // (xetex.web:26538).
                    Meaning::Primitive(Primitive::XeTeXmathChar) => {
                        let class = self.scan_math_class();
                        let family = self.scan_math_fam();
                        let scalar = self.scan_usv();
                        let item =
                            self.math_item((class << 21) | (family << 24) | scalar);
                        self.place_math_item(dest, item);
                        return;
                    }
                    Meaning::Primitive(Primitive::XeTeXmathCharNum) => {
                        let code = self.scan_math_code_number();
                        let item = self.math_item(code);
                        self.place_math_item(dest, item);
                        return;
                    }
                    Meaning::Primitive(Primitive::Delimiter) => {
                        // `delim_num` (tex.web:21901) keeps
                        // `cur_val div @'10000` -- octal 10000, three hex
                        // digits -- so the math char is the small family and
                        // the small character, 0x268 for `\langle`'s
                        // "426830A.  Dividing by 0x10000 dropped a digit and
                        // read the family as 4, which is unset.
                        let code = self.ex.scan_int();
                        let item = self.math_item((code / 0x1000) as u32);
                        self.place_math_item(dest, item);
                        return;
                    }
                    Meaning::Primitive(Primitive::XeTeXdelimiter) => {
                        // \Udelimiter takes class, family and scalar and is
                        // an ordinary math character in a formula
                        // (xetex.web:26624).
                        let class = self.scan_math_class();
                        let family = self.scan_math_fam();
                        let scalar = self.scan_usv();
                        let code = (class << 21) | (family << 24) | scalar;
                        let item = self.math_item(code);
                        self.place_math_item(dest, item);
                        return;
                    }
                    Meaning::Undefined => {
                        let name = self.control_sequence_name(cs);
                        self.diag(DiagnosticKind::UndefinedControlSequence { name });
                    }
                    // `scan_math`'s `othercases` (tex.web:21915): anything
                    // that is not a math character is a braced subformula --
                    // `back_input; scan_left_brace` -- so `\mathord
                    // \radical"161` is `\mathord {\radical"161}` with a
                    // `Missing { inserted` said about the brace.  A field of
                    // one character is the common case and never gets here.
                    _ => {
                        self.ex.push_back((token, SourceSpan::SYNTHETIC));
                        if self.scan_left_brace() {
                            self.open_math_group(dest);
                        }
                        return;
                    }
                },
                _ => {}
            }
        }
    }

    /// Fill a field from one item, the way `scan_math` sets `math_type`,
    /// `character` and `fam` on the noad it was given.
    fn place_math_item(&mut self, dest: MathDest, item: Item) {
        let (atom, nucleus) = match (&dest, &item) {
            (MathDest::Nucleus { atom }, Item::Atom(source)) => (*atom, source.nucleus.clone()),
            _ => {
                self.place_math_field(dest, vec![item]);
                return;
            }
        };
        if let Some(Item::Atom(target)) =
            self.math_items_mut().and_then(|items| items.get_mut(atom))
        {
            target.nucleus = nucleus;
        }
    }

    /// Fill a field from a finished braced group.
    pub(super) fn place_math_field(&mut self, dest: MathDest, list: Vec<Item>) {
        match dest {
            MathDest::Nucleus { atom } => {
                // Braces around a single ordinary atom disappear
                // (tex.web:22331).  TeX asks for `type(p)=ord_noad`, and a
                // `\vcenter` is a `vcenter_noad`: port models it as an Ord
                // atom with a VCenter nucleus, so it must not be flattened.
                // Keeping the sub_mlist is what produces the hbox around an
                // array nested in `$...{...}$`.
                let nucleus = match list.as_slice() {
                    [Item::Atom(source)]
                        if source.class == Class::Ord
                            && source.sub.is_none()
                            && source.sup.is_none()
                            && !matches!(source.nucleus, Nucleus::VCenter(_)) =>
                    {
                        source.nucleus.clone()
                    }
                    _ => Nucleus::List(list),
                };
                if let Some(Item::Atom(target)) =
                    self.math_items_mut().and_then(|items| items.get_mut(atom))
                {
                    target.nucleus = nucleus;
                }
            }
            MathDest::Body { atom } => {
                if let Some(Item::Atom(target)) =
                    self.math_items_mut().and_then(|items| items.get_mut(atom))
                {
                    match &mut target.nucleus {
                        Nucleus::Over(body) | Nucleus::Under(body) => *body = list,
                        Nucleus::Radical(radical) => radical.body = list,
                        Nucleus::Accent { body, .. } => *body = list,
                        _ => target.nucleus = Nucleus::List(list),
                    }
                }
            }
            MathDest::Script { atom, sup } => {
                let script = script_of(list);
                if let Some(Item::Atom(target)) =
                    self.math_items_mut().and_then(|items| items.get_mut(atom))
                {
                    let slot = if sup {
                        &mut target.sup
                    } else {
                        &mut target.sub
                    };
                    if slot.is_none() {
                        *slot = Some(script);
                    }
                }
            }
            // `\right` finishes a `\left` group itself; this is the path a
            // `$` takes when it closes one that never got its `\right`
            // (TeX's `off_save`), and the pair loses its right delimiter.
            MathDest::Left { left } => self.math_push(Item::Atom(Atom::new(
                Class::Inner,
                Nucleus::LeftRight(Box::new(LeftRight {
                    left,
                    right: Delimiter::NULL,
                    body: list,
                })),
            ))),
            MathDest::Formula => {}
        }
    }

    /// Close one `\mathchoice` branch: the next branch starts, or the four
    /// lists become one `\mathchoice` atom (tex.web:22160).
    pub(super) fn place_choice(&mut self, which: u8, mut choices: [Vec<Item>; 4], list: Vec<Item>) {
        choices[usize::from(which)] = list;
        let next = which + 1;
        if next < 4 {
            // `build_choices`: the next branch's group is opened before its
            // brace is read, on the line the previous one closed on
            // (tex.web:22171).
            let line = self.ex.lexer().line();
            if self.scan_left_brace() {
                self.open_choice_group(next, choices, line);
            }
            return;
        }
        let [display, text, script, script_script] = choices;
        self.math_push(Item::Choice {
            display,
            text,
            script,
            script_script,
        });
    }

    // ------------------------------------------------------------
    // Primitives
    // ------------------------------------------------------------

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
                self.math_push(Item::ExplicitKern(width));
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

    /// A style command: append its style item and remember it as the current
    /// style for `\mathstyle`.
    fn style_command(&mut self, style: Style) {
        if let Some(state) = self.math_mut() {
            state.style = style;
        }
        self.ex.set_math_style(Some(style.code()));
        self.math_push(Item::Style(style));
    }

    /// A math primitive: the style commands, the bars, the delimiters, the
    /// commands that take a field and the ones that start a group.
    ///
    /// Returns true when the command was handled here.
    pub(super) fn math_primitive(&mut self, cs: Cs) -> bool {
        match self.ex.eqtb().get(cs) {
            Meaning::Primitive(Primitive::DisplayStyle) => {
                self.style_command(Style::Display);
                true
            }
            Meaning::Primitive(Primitive::TextStyle) => {
                self.style_command(Style::Text);
                true
            }
            Meaning::Primitive(Primitive::ScriptStyle) => {
                self.style_command(Style::Script);
                true
            }
            Meaning::Primitive(Primitive::ScriptScriptStyle) => {
                self.style_command(Style::ScriptScript);
                true
            }
            Meaning::Primitive(Primitive::CrampedDisplayStyle) => {
                self.style_command(Style::DisplayCramped);
                true
            }
            Meaning::Primitive(Primitive::CrampedTextStyle) => {
                self.style_command(Style::TextCramped);
                true
            }
            Meaning::Primitive(Primitive::CrampedScriptStyle) => {
                self.style_command(Style::ScriptCramped);
                true
            }
            Meaning::Primitive(Primitive::CrampedScriptScriptStyle) => {
                self.style_command(Style::ScriptScriptCramped);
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
                let code = self.ex.scan_int() as u32;
                let item = self.math_item(code);
                self.math_push(item);
                true
            }
            // `\Umathchar` (class, family, scalar) and `\Umathcharnum`
            // (one packed 32-bit code) append a character noad in a formula
            // (xetex.web:26606).
            Meaning::Primitive(Primitive::XeTeXmathChar) => {
                let class = self.scan_math_class();
                let family = self.scan_math_fam();
                let scalar = self.scan_usv();
                let item = self.math_item((class << 21) | (family << 24) | scalar);
                self.math_push(item);
                true
            }
            Meaning::Primitive(Primitive::XeTeXmathCharNum) => {
                let code = self.scan_math_code_number();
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
                let left = self.scan_math_delimiter();
                self.open_math_left_group(left, false);
                true
            }
            // `\right` scans its delimiter and finishes the `\left` group
            // (tex.web:22395).
            Meaning::Primitive(Primitive::Right) => {
                let left = match self.groups.last() {
                    Some(Group::Math {
                        dest: MathDest::Left { left },
                    }) => Some(*left),
                    _ => None,
                };
                match left {
                    Some(left) => {
                        let right = self.scan_math_delimiter();
                        self.finish_left(left, right);
                    }
                    // `<Try to recover from a mismatched \right>`
                    // (tex.web:22386): the delimiter is scanned into nothing --
                    // which is where its own complaint comes from -- and then
                    // the command itself is complained about.
                    None => {
                        let _ = self.scan_math_delimiter();
                        self.diag(crate::diag::DiagnosticKind::ExtraRight);
                    }
                }
                true
            }
            // e-TeX's `\middle` (etex.ch:3769): another delimiter in the
            // `\left` group that is open, sized with the pair by
            // mlist_to_hlist.
            Meaning::Primitive(Primitive::Middle) => {
                let delimiter = self.scan_math_delimiter();
                let left = match self.groups.last() {
                    Some(Group::Math {
                        dest: MathDest::Left { left },
                    }) => Some(*left),
                    _ => None,
                };
                match left {
                    Some(left) => {
                        // `math_left_right` (etex.ch:2612): the segment so
                        // far ends with the middle noad, the old
                        // `math_left_group` is unsaved, and a new one starts
                        // holding everything read so far.
                        let mut list = self.finish_math_level();
                        list.push(Item::Middle(delimiter));
                        self.pop_group();
                        self.close_group();
                        self.open_math_left_group(left, true);
                        let measure = {
                            let Some(state) = self.math_mut() else {
                                return true;
                            };
                            state.items.extend(list);
                            state.tail = math_tail_measure(state.items.last());
                            state.tail
                        };
                        self.remember(measure);
                    }
                    None => {
                        // "Extra \middle": there is no pair to sit in
                        // (etex.ch:2637).
                        self.diag(crate::diag::DiagnosticKind::ExtraMiddle);
                    }
                }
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
            Meaning::Primitive(Primitive::Mathaccent | Primitive::Accent) => {
                // `mmode+accent` is `math_ac`: TeX complains that
                // `\mathaccent` was meant and carries on as if it had been
                // written (tex.web:22085).
                if matches!(
                    self.ex.eqtb().get(cs),
                    Meaning::Primitive(Primitive::Accent)
                ) {
                    self.diag(crate::diag::DiagnosticKind::AccentInMath);
                }
                let code = self.ex.scan_int() as u16;
                let accent = MathChar::new(((code >> 8) & 0x0F) as u8, u32::from(code & 0xFF));
                let atom = self.push_placeholder(Nucleus::Accent {
                    accent,
                    body: Vec::new(),
                    bottom: false,
                    fixed: false,
                });
                self.scan_math_field(MathDest::Body { atom });
                true
            }
            // `\Umathaccent` (and its `\XeTeXmathaccent` spelling): optional
            // `fixed`/`bottom` keywords, then class, family and scalar
            // (`math_ac`, xetex.web:26803).
            Meaning::Primitive(Primitive::XeTeXmathAccent) => {
                let mut fixed = self.ex.scan_keyword(b"fixed");
                let mut bottom = false;
                if !fixed && self.ex.scan_keyword(b"bottom") {
                    bottom = true;
                    fixed = self.ex.scan_keyword(b"fixed");
                }
                let _class = self.scan_math_class();
                let family = self.scan_math_fam() as u8;
                let scalar = self.scan_usv();
                let accent = MathChar::new(family, scalar);
                let atom = self.push_placeholder(Nucleus::Accent {
                    accent,
                    body: Vec::new(),
                    bottom,
                    fixed,
                });
                self.scan_math_field(MathDest::Body { atom });
                true
            }
            Meaning::Primitive(Primitive::Mathchoice) => {
                // Each branch is a `math_choice_group` of its own; the brace
                // belongs to the branch's group (tex.web:22151).
                let line = self.ex.lexer().line();
                if self.scan_left_brace() {
                    self.open_choice_group(0, std::array::from_fn(|_| Vec::new()), line);
                }
                true
            }
            Meaning::Primitive(Primitive::Radical) => {
                // The 27-bit delimiter names the sign; `\sqrt` expands to the
                // square root's code, which is also the default.
                let code = self.ex.scan_int() as u32;
                let sign = delimiter_of(code);
                let atom =
                    self.push_placeholder(Nucleus::Radical(Radical::with_sign(Vec::new(), sign)));
                self.scan_math_field(MathDest::Body { atom });
                true
            }
            // `\Uradical <family> <scalar>`: one extended delimiter code
            // with the sign's family and Unicode scalar (`scan_delimiter`,
            // xetex.web:26736).
            Meaning::Primitive(Primitive::XeTeXradical) => {
                let family = self.scan_math_fam() as u8;
                let scalar = self.scan_usv();
                let sign = Delimiter::new(MathChar::new(family, scalar), MathChar::new(0, 0));
                let atom =
                    self.push_placeholder(Nucleus::Radical(Radical::with_sign(Vec::new(), sign)));
                self.scan_math_field(MathDest::Body { atom });
                true
            }
            // `mmode+delim_num` (tex.web:21941): as a formula's character,
            // `\delimiter` is its *small* variant.  `\left`, `\right`
            // and `\radical` read the whole 27-bit code themselves and
            // never come through here.
            Meaning::Primitive(Primitive::Delimiter) => {
                let code = self.ex.scan_int();
                let item = self.math_item((code / 0x1000) as u32);
                self.math_push(item);
                true
            }
            Meaning::Primitive(Primitive::XeTeXdelimiter) => {
                let class = self.scan_math_class();
                let family = self.scan_math_fam();
                let scalar = self.scan_usv();
                let item = self.math_item((class << 21) | (family << 24) | scalar);
                self.math_push(item);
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
            let Some(state) = self.math() else {
                // Outside a formula the command exists in no mode at all:
                // TeX's `mmode+eq_no` case is the only one that handles it, so
                // anywhere else `you_cant` names the mode (tex.web:21730).
                let command = if left { "leqno" } else { "eqno" };
                self.diag(DiagnosticKind::CantUseInMode {
                    command,
                    mode: self.mode(),
                });
                return;
            };
            // Only a display formula at its own level has a line to number
            // (tex.web:21730); the number itself is an ordinary math level,
            // so a second `\eqno` is misplaced too.
            !state.display || state.eqno
        };
        if misplaced {
            self.diag(DiagnosticKind::MisplacedEqNo);
            return;
        }
        // `start_eq_no` stores the left flag on the save stack and enters
        // ordinary math mode in a nested `math_shift_group`
        // (tex.web:21745, 21720): `push_math`, fam = -1, then the
        // `\everymath` list.
        let line = self.ex.lexer().line();
        self.ex.begin_group();
        self.push_group_with(
            Group::Math {
                dest: MathDest::Formula,
            },
            GroupInfo {
                code: 15,
                line,
                show: GroupShow::MathShift(MathShiftKind::Inline),
            },
        );
        self.push_math_level(MathState::new(false));
        if let Some(state) = self.math_mut() {
            state.eqno = true;
            state.number_left = left;
        }
        self.remember(math_tail_measure(None));
        self.ex.eqtb_mut().set_int_par(IntPar::Fam, -1, false);
        self.ex.set_display_math(false);
        let tokens = self
            .ex
            .eqtb()
            .toks_par(crate::eqtb::ToksPar::EveryMath)
            .to_vec();
        if !tokens.is_empty() {
            self.ex.push_tokens_as(
                tokens,
                crate::expand::TokenListKind::EveryMath,
            );
        }
    }

    /// `\limits` and `\nolimits`: where the operator at the tail puts its
    /// scripts.  A command with no operator in front of it does nothing.
    fn math_limits(&mut self, limits: Limits) {
        // `math_limit_switch` (tex.web:22024): the last noad must be an
        // operator, or the command is ignored with a complaint.
        let mut switched = false;
        if let Some(state) = self.math_mut() {
            if let Some(Item::Atom(atom)) = state.items.last_mut() {
                if atom.class == Class::Op {
                    atom.limits = limits;
                    switched = true;
                }
            }
        }
        if !switched {
            self.diag(crate::diag::DiagnosticKind::LimitSwitch);
        }
    }

    /// `\mathord` and its seven relatives (tex.web:21968): one field becomes
    /// the nucleus of an atom of the class the command names.
    fn math_comp(&mut self, class: Class) {
        let Some(state) = self.math_mut() else {
            return;
        };
        state
            .items
            .push(Item::Atom(Atom::new(class, Nucleus::Empty)));
        let atom = state.items.len() - 1;
        self.scan_math_field(MathDest::Nucleus { atom });
    }

    /// `\overline` and `\underline` (tex.web:21968): one field, with a rule
    /// above or below it.
    fn math_rule(&mut self, over: bool) {
        let nucleus = if over {
            Nucleus::Over(Vec::new())
        } else {
            Nucleus::Under(Vec::new())
        };
        let atom = self.push_placeholder(nucleus);
        self.scan_math_field(MathDest::Body { atom });
    }

    /// `scan_delimiter` (tex.web:22040): a character with a `\delcode`, or
    /// `\delimiter<27-bit code>`.  A character without one is the null
    /// delimiter, as TeX's error recovery does.
    fn scan_math_delimiter(&mut self) -> Delimiter {
        // `@<Get the next non-blank non-relax...@>` (tex.web:22064): blanks
        // and `\relax` are not delimiters, they are looked past.
        let token = loop {
            match self.ex.next_expanded() {
                None => return Delimiter::NULL,
                Some(Token::Cs(cs)) if matches!(self.ex.eqtb().get(cs), Meaning::Relax) => {
                    continue;
                }
                Some(Token::Char(' ', _)) => continue,
                Some(token) => break token,
            }
        };
        match token {
            Token::Char(ch, _) => {
                let xetex = self.personality() == Personality::XeTeX;
                let code = if xetex {
                    self.ex.eqtb().wide_del_code(u32::from(ch))
                } else {
                    self.ex
                        .eqtb()
                        .code(Code::Delimiter, u8::try_from(ch).unwrap_or(0)) as u32
                };
                let none = if xetex {
                    code == u32::MAX
                } else {
                    (code as i32) < 0
                };
                if none {
                    // A character that is not a delimiter: complain and read
                    // it again, where it becomes an ordinary atom.
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    self.diag(crate::diag::DiagnosticKind::MissingDelimiter);
                    Delimiter::NULL
                } else if xetex && code >= 0x4000_0000 {
                    delimiter_of_wide(code)
                } else {
                    delimiter_of(code)
                }
            }
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Primitive(Primitive::Delimiter) => delimiter_of(self.ex.scan_int() as u32),
                Meaning::Primitive(Primitive::XeTeXdelimiter) => {
                    let _class = self.scan_math_class();
                    let family = self.scan_math_fam();
                    let scalar = self.scan_usv();
                    delimiter_of_wide((family << 21) | scalar)
                }
                _ => {
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    self.diag(crate::diag::DiagnosticKind::MissingDelimiter);
                    Delimiter::NULL
                }
            },
            _ => {
                self.ex.push_back((token, SourceSpan::SYNTHETIC));
                self.diag(crate::diag::DiagnosticKind::MissingDelimiter);
                Delimiter::NULL
            }
        }
    }
    /// `\over` and its two relatives: the list so far becomes the
    /// numerator.  A second bar in one list is TeX's "Ambiguous" case; the
    /// first one wins and the rest stays in the denominator.
    fn math_bar(&mut self, bar: Bar, delims: (Delimiter, Delimiter)) {
        // `<Ignore the fraction operation and complain about this ambiguous
        // case>` (tex.web:22283): the second operator's delimiters and
        // thickness have already been scanned, and the first one stays.
        if self.math_mut().is_some_and(|state| state.numerator.is_some()) {
            self.diag(crate::diag::DiagnosticKind::AmbiguousFraction);
            return;
        }
        let measure = {
            let Some(state) = self.math_mut() else {
                return;
            };
            state.numerator = Some(std::mem::take(&mut state.items));
            state.bar = Some(bar);
            state.delims = delims;
            state.tail = math_tail_measure(None);
            state.tail
        };
        self.remember(measure);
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
            Meaning::MathChar(code) | Meaning::UMathChar(code) => Some(self.math_item(code)),
            Meaning::Char(ch) => {
                let code = self.math_code_of(ch);
                Some(self.math_item(code))
            }
            _ => None,
        }
    }

    /// The atom a packed math code makes.
    fn math_item(&mut self, code: u32) -> Item {
        // TeX's own fifteen-bit code and XeTeX's 32-bit one both arrive here.
        // A value at most 0x7FFF is the narrow form; a larger one carries
        // class in bits 21..23, family in 24..31 and the scalar in 0..20
        // (xetex.h:79-85).  The two encodings agree on the small values, so
        // the test is exact rather than a guess.
        let (class, mut family, ch) = if code <= 0x7FFF {
            let narrow = code as u16;
            (
                class_of(narrow),
                ((narrow >> 8) & 0x0F) as u8,
                u32::from(narrow & 0xFF),
            )
        } else {
            (
                class_of_wide(code),
                ((code >> 24) & 0xFF) as u8,
                code & 0x1F_FFFF,
            )
        };
        // A variable-class character takes the family \fam names (the class
        // is 7 in both encodings), which is what \rm, \bf and their
        // relatives set; any other class keeps the family its code carries
        // (tex.web:13500).
        let var = if code <= 0x7FFF {
            (code >> 12) & 0x0F == 7
        } else {
            (code >> 21) & 0x07 == 7
        };
        if var {
            let fam = self.ex.eqtb().int_par(IntPar::Fam);
            let top = if self.personality().is_unicode() { 255 } else { 15 };
            if (0..=top).contains(&fam) {
                family = fam as u8;
            }
        }
        // A native math font's code is a scalar, and its metrics are keyed by
        // glyph id (docs/08 F13), so the cmap runs here.  All three sizes use
        // the same face, so the id is valid at script sizes too.
        let ch = self.math_glyph(family, ch);
        Item::Atom(Atom::new(class, Nucleus::Char(MathChar::new(family, ch))))
    }

    /// The glyph id a math scalar names, when the family's font is an
    /// OpenType font.  A TFM's code is already a slot, so it is unchanged.
    fn math_glyph(&self, family: u8, scalar: u32) -> u32 {
        let id = self.ex.eqtb().math_font(MathSize::Text, family);
        let Some(font) = self
            .ex
            .eqtb()
            .font(id)
            .metrics
            .as_ref()
            .and_then(|m| m.open_type())
        else {
            return scalar;
        };
        char::from_u32(scalar)
            .and_then(|c| font.glyph(c))
            .map_or(scalar, u32::from)
    }

    // ------------------------------------------------------------
    // Finishing
    // ------------------------------------------------------------

    /// `Check that another $ follows` (tex.web:22477): the display's
    /// closing `$` was already read as the token that called this, so one
    /// more is the pair; anything else is TeX's "Display math should end
    /// with $$", and it goes back into the input.
    pub(super) fn close_display_shift(&mut self) {
        let _ = self.expect_math_shift();
    }

    /// The two `$` that end a display alignment (tex.web:22622): there the
    /// alignment's closing brace was the last token read, so both are still
    /// in the input.
    pub(super) fn close_display_pair(&mut self) {
        // `<Finish an alignment in a display>` checks `cur_cmd` -- the token
        // that stopped `do_assignments` -- and pontificates when it is not a
        // math shift (tex.web:22624); the check that follows reads the second
        // `$` of the pair.
        if self.expect_math_shift_or(DiagnosticKind::MissingDoubleDollar) {
            let _ = self.expect_math_shift();
        }
    }

    /// Read one `$` and say whether it was there.  A token that is not one
    /// goes back into the input.
    fn expect_math_shift(&mut self) -> bool {
        self.expect_math_shift_or(DiagnosticKind::DisplayMathNotClosed)
    }

    /// The same, naming the complaint: an alignment's end of display is
    /// "Missing $$ inserted", a formula's is "Display math should end with
    /// $$" (tex.web:22476, 22637).
    ///
    /// The token is read with `get_x_token` (tex.web:22477), so an
    /// `\expandafter` before it is carried out first: trip.tex's
    /// `$\expandafter$\csname!\endcsname` ends a display with a pair whose
    /// second `$` only arrives after the `\csname` has been resolved.
    fn expect_math_shift_or(&mut self, kind: DiagnosticKind) -> bool {
        match self.ex.next_expanded() {
            Some(Token::Char(_, Catcode::MathShift)) => true,
            Some(token) => {
                self.ex.push_back((token, SourceSpan::SYNTHETIC));
                self.diag(kind);
                false
            }
            None => {
                self.diag(kind);
                false
            }
        }
    }

    /// `off_save` (tex.web:20659): a token that cannot be used in the group
    /// that is open.  TeX puts it back, inserts the token that closes the
    /// group, and says which one it inserted: `\endgroup` for a
    /// `\begingroup`, `\right.` for a `\left` body, `$` for the formula
    /// level and `}` for anything else.  At the bottom level there is
    /// nothing to insert, and the token is dropped with "Extra ...".
    pub(super) fn off_save(&mut self, token: Token, span: SourceSpan) {
        if self.groups.is_empty() {
            let what = crate::print::describe_token(self.ex.lexer(), self.ex.eqtb(), token);
            self.diag(DiagnosticKind::ExtraToken { what });
            return;
        }
        self.ex.push_back((token, span));
        match self.groups.last() {
            Some(Group::Math {
                dest: MathDest::Left { left },
            }) => {
                let left = *left;
                self.diag(DiagnosticKind::MissingRightInserted);
                self.finish_left(left, null_delimiter());
            }
            Some(Group::Math {
                dest: MathDest::Formula,
            }) => {
                self.diag(DiagnosticKind::MissingMathShiftInserted);
                self.close_math();
            }
            Some(Group::SemiSimple) => {
                self.diag(DiagnosticKind::MissingEndgroupInserted);
                self.pop_group();
                self.close_group();
            }
            _ => {
                let brace = Token::Char('}', Catcode::EndGroup);
                self.ex.push_tokens_as(
                    vec![(brace, SourceSpan::SYNTHETIC)],
                    crate::expand::TokenListKind::Inserted,
                );
                self.diag(DiagnosticKind::MissingRightBrace);
            }
        }
    }

    /// End a `\left` group and put the pair in the list.  `\right` does
    /// this after it reads the delimiter; `off_save` does it with a null
    /// delimiter when a `$` ends the body instead.
    fn finish_left(&mut self, left: Delimiter, right: Delimiter) {
        self.pop_group();
        self.close_group();
        let body = match self.pop_math_level() {
            Some(state) => match (state.numerator, state.bar) {
                (Some(numerator), Some(bar)) => {
                    // e-TeX's `Compleat the incompleat noad` uses `delim_ptr`,
                    // the most recent left or middle noad, to find where the
                    // numerator begins (etex.ch:2584): everything before and
                    // including the last `\middle` stays in the left/right
                    // body, and only what follows becomes the fraction's
                    // numerator.
                    let split = numerator
                        .iter()
                        .rposition(|item| matches!(item, Item::Middle(_)));
                    let (mut body, numerator) = match split {
                        Some(at) => (numerator[..=at].to_vec(), numerator[at + 1..].to_vec()),
                        None => (Vec::new(), numerator),
                    };
                    body.extend(finish_math(
                        state.items,
                        Some(numerator),
                        Some(bar),
                        state.delims,
                    ));
                    body
                }
                (numerator, bar) => finish_math(state.items, numerator, bar, state.delims),
            },
            None => Vec::new(),
        };
        self.math_push(Item::Atom(Atom::new(
            Class::Inner,
            Nucleus::LeftRight(Box::new(LeftRight { left, right, body })),
        )));
    }

    /// `mlist_to_hlist` with the eqtb's fonts, and `fetch`'s complaints.
    ///
    /// `fetch` says a family has no font where it meets the atom
    /// (tex.web:14235).  The conversion borrows the eqtb, so the complaints
    /// are collected and reported as soon as the box is made -- which is
    /// still before the caller does anything with it.
    fn make_hlist(&mut self, items: &[Item], style: Style, penalties: bool) -> HList {
        let (boxed, lost) = {
            let eqtb = self.ex.eqtb();
            let fonts = EqtbFonts::new(eqtb);
            let params = parameters(eqtb);
            let boxed = mlist_to_hlist_with(items, style, &fonts, &params, penalties);
            (boxed, fonts.take_lost())
        };
        for lost in lost {
            match lost {
                Lost::Family(field) => self.diag(DiagnosticKind::UndefinedFamily {
                    size: field.size,
                    family: field.family,
                    ch: field.ch,
                }),
                Lost::Char(field) => {
                    // `char_warning` names the font the character was looked
                    // for in (tex.web:11303).
                    let id = {
                        let eqtb = self.ex.eqtb();
                        eqtb.math_font(math_size(field.size), field.family)
                    };
                    if self.ex.eqtb().int_par(IntPar::TracingLostChars) > 0 {
                        let font = {
                            let eqtb = self.ex.eqtb();
                            String::from_utf8_lossy(&eqtb.font(id).name).into_owned()
                        };
                        let suffix = self.missing_character_suffix(id, u32::from(field.ch));
                        self.diag(DiagnosticKind::MissingCharacter {
                            ch: u32::from(field.ch),
                            font,
                            suffix,
                        });
                    }
                }
            }
        }
        boxed
    }

    /// Whether a math font the formula needs is not there.
    ///
    /// `\textfont`, `\scriptfont` and `\scriptscriptfont` 2 must have
    /// `total_mathsy_params` (22) `\fontdimen` values and family 3 must
    /// have `total_mathex_params` (13); anything less and TeX cannot set the
    /// formula at all (tex.web:22435, 22445).  The null font has seven zero
    /// parameters, so an untouched family always fails.
    fn math_fonts_missing(&self) -> Option<bool> {
        /// `total_mathsy_params` (tex.web:13833).
        const SYMBOLS: usize = 22;
        /// `total_mathex_params` (tex.web:13847).
        const EXTENSIONS: usize = 13;
        let eqtb = self.ex.eqtb();
        let short = |family: u8, needed: usize| {
            [MathSize::Text, MathSize::Script, MathSize::ScriptScript]
                .into_iter()
                .any(|size| eqtb.font(eqtb.math_font(size, family)).params.len() < needed)
        };
        if short(2, SYMBOLS) {
            return Some(false);
        }
        if short(3, EXTENSIONS) {
            return Some(true);
        }
        None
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
            delims,
            ..
        } = state;
        // `@<Check that the necessary fonts for math symbols are present; if
        // not, flush the current math lists and set danger:=true@>`
        // (tex.web:22413) comes before the second `$` of a display is looked
        // for, so a formula with no fonts is reported first.
        let missing = self.math_fonts_missing();
        if let Some(extension) = missing {
            self.diag(DiagnosticKind::MathFormulaDeleted { extension });
        }
        if display {
            self.close_display_shift();
        }
        let formula = finish_math(items, numerator, bar, delims);
        let style = if display { Style::Display } else { Style::Text };
        // `flush_math`: the list is gone, so `mlist_to_hlist` sets nothing
        // and the formula comes out as an empty box.
        let formula: &[Item] = if missing.is_some() { &[] } else { &formula };
        // The number's group is off the nest, so the body is converted in
        // display math again (`unsave` returns to -mmode, tex.web:22418).
        self.ex.set_display_math(display);
        // Only a paragraph gets the penalties: `mlist_penalties` is
        // `mode>0` in `Finish math in text` (tex.web:22463), so a formula in
        // an \hbox has none.
        let penalties = self.mode() == Mode::Horizontal;
        let boxed = self.make_hlist(formula, style, penalties);
        if !display {
            // `Finish math in text` (tex.web:22461): `\mathon`, the
            // formula's nodes, `\mathoff`.  The hlist is spliced rather than
            // boxed -- the DVI shows its glyphs at the line's own level, and
            // the line breaker sees its glue and penalties -- and the two
            // boundaries carry `\mathsurround`'s width.  They are also what
            // turns automatic breaking off inside the formula
            // (`auto_breaking`, tex.web:17084): no glue is a legal breakpoint
            // between them, only the formula's own penalties are.
            let surround = self.ex.eqtb().dimen_par(DimenPar::MathSurround);
            self.push_node(Node::Math(MathNode {
                before: true,
                width: surround,
            }));
            for node in boxed.list {
                self.push_node(node);
            }
            self.push_node(Node::Math(MathNode {
                before: false,
                width: surround,
            }));
            // `space_factor:=1000`: the space after a formula is an ordinary
            // one, whatever the character before the formula was.
            self.set_space_factor(1000);
            // The formula's group is unsaved after the box is made, so that
            // `\mathsurround` inside it counts (tex.web:22470).
            self.end_formula_group();
            return;
        }
        self.finish_display(boxed, None);
    }

    /// `after_math` for the `$$` that closes an equation number
    /// (tex.web:22404): the number's own math level and group come off
    /// first, then the display's body level, and the display is set with
    /// the packed number beside it.
    fn close_eqno_math(&mut self) {
        let Some(number_state) = self.pop_math_level() else {
            return;
        };
        let MathState {
            number_left,
            items,
            numerator,
            bar,
            delims,
            ..
        } = number_state;
        let missing = self.math_fonts_missing();
        if let Some(extension) = missing {
            self.diag(DiagnosticKind::MathFormulaDeleted { extension });
        }
        self.close_display_shift();
        let number = finish_math(items, numerator, bar, delims);
        let number: &[Item] = if missing.is_some() { &[] } else { &number };
        let number = self.make_hlist(number, Style::Text, false);
        // `unsave` the number's `math_shift_group` (tex.web:22418).
        self.end_formula_group();
        // Back in the display's math level.
        self.ex.set_display_math(true);
        if missing.is_some() {
            // `after_math` checks the fonts again once the number is off the
            // nest (tex.web:22422): a display with `\eqno` reports the
            // deletion twice.
            if let Some(extension) = missing {
                self.diag(DiagnosticKind::MathFormulaDeleted { extension });
            }
        }
        let Some(display_state) = self.pop_math_level() else {
            return;
        };
        let MathState {
            display,
            items,
            numerator,
            bar,
            delims,
            ..
        } = display_state;
        let formula = finish_math(items, numerator, bar, delims);
        let style = if display { Style::Display } else { Style::Text };
        let formula: &[Item] = if missing.is_some() { &[] } else { &formula };
        let penalties = self.mode() == Mode::Horizontal;
        let boxed = self.make_hlist(formula, style, penalties);
        self.finish_display(boxed, Some((number_left, number)));
    }

    /// Pop the `$` group and restore its eqtb entries.  `resume_after_display`
    /// does this for a display (tex.web:22528); an inline formula does it
    /// once the box is in place.
    fn end_formula_group(&mut self) {
        if matches!(
            self.groups.last(),
            Some(Group::Math {
                dest: MathDest::Formula
            })
        ) {
            self.pop_group();
            self.close_group();
        }
    }

    /// `Finish displayed math` (tex.web:22504): the formula is set on a line
    /// of its own, between the display skips and the pre/post penalties, with
    /// the equation number beside it or on a line of its own.
    fn finish_display(&mut self, body: HList, number: Option<(bool, HList)>) {
        let width = self.ex.eqtb().dimen_par(DimenPar::DisplayWidth);
        let indent = self.ex.eqtb().dimen_par(DimenPar::DisplayIndent);
        let quad = EqtbFonts::new(self.ex.eqtb())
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
                self.report_pack(width - q, &body, 0);
            } else {
                e = 0;
                if body.dims.width > width {
                    body = HList::packed(std::mem::take(&mut body.list), Target::To(width));
                    // `b:=hpack(p,z,exactly)` with `pack_begin_line` at zero
                    // prints "detected at line" (tex.web:13091-13099, 22551).
                    self.report_pack(width, &body, 0);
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

        // TeX appends the display with `tail_append`; the page is built only
        // after `resume_after_display`, so a break may not fire in between.
        let hold = self.levels.len() == 1 && !self.hold_page;
        if hold {
            self.hold_page = true;
        }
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

        // e-TeX marks the formula box and the equation-number box as
        // `dlist` (etex.ch:2666,2693); a combined line around them is not
        // itself a display box.
        body.list.insert(0, Node::Tag(crate::show::DISPLAY_TAG));
        if let Some((_, boxed)) = number.as_mut() {
            boxed.list.insert(0, Node::Tag(crate::show::DISPLAY_TAG));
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
        let pre_dir = self.ex.predisplay_direction();
        // e-TeX marks every display formula's hlist as `dlist`
        // (etex.ch:2663,2693), independently of TeX-XeT; show_box then
        // prints `, display`.  The marker also keeps a display from being
        // mirrored when the direction on the surrounding vertical list
        // changes.
        if pre_dir != 0 {
            let inner_width = line.dims.width;
            let (d_kern, e_kern) = if pre_dir > 0 {
                (d, width - d - inner_width)
            } else {
                (width - d - inner_width, d)
            };
            line.shift = 0;
            let list = vec![
                Node::Dir(DirKind::BeginM),
                Node::Kern(d_kern),
                Node::HList(line),
                Node::Kern(e_kern),
                Node::Dir(DirKind::EndM),
            ];
            let mut outer = HList::packed(list, Target::Natural);
            outer.shift = indent;
            self.append_to_vlist(Node::HList(outer));
        } else {
            line.shift = indent + if left && e > 0 { 0 } else { d };
            // The display is a box on a vertical list like any other, so the
            // interline glue in front of it is `append_to_vlist`'s (tex.web:22592).
            // With a tall formula the baseline skip is less than
            // `\lineskiplimit`, and `\lineskip` is used instead; the box's
            // depth then decides the glue before the line that follows.
            self.append_to_vlist(Node::HList(line));
        }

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
        if hold {
            self.hold_page = false;
        }
        self.resume_after_display();
    }

    /// Append a box to the current vertical list, moved right by `shift`.
    ///
    /// An equation number set on a line of its own is a box like the display
    /// itself, so it takes the interline glue too (tex.web:22584).
    fn push_shifted(&mut self, mut boxed: HList, shift: i32) {
        boxed.shift = shift;
        self.append_to_vlist(Node::HList(boxed));
    }

    /// Append one of the four display skips, named so `\showbox` prints the
    /// parameter it came from.
    pub(super) fn push_display_glue(&mut self, par: GluePar) {
        let glue = box_glue(self.ex.eqtb().glue_par(par)).named(par.name());
        self.push_node(Node::glue(glue));
    }

    /// `resume_after_display` (tex.web:22527): the `$` group is unsaved,
    /// then text after a display starts a new paragraph with no indent and
    /// no `\everypar`, one optional space after the `$$` ignored.
    pub(super) fn resume_after_display(&mut self) {
        self.end_formula_group();
        // The display counts as three lines of the paragraph
        // (`prev_graf:=prev_graf+3`, tex.web:22529), and the text that
        // follows reads the raised count: after a two-line paragraph
        // `$$...$$\message{[\the\prevgraf]}` prints 5.  `push_level` starts
        // the new level at zero (tex.web:4379), so the value goes back after
        // the push.
        let prev_graf = self
            .ex
            .eqtb()
            .int_par(IntPar::PrevGraf)
            .saturating_add(3);
        self.push_level(Mode::Horizontal, self.ex.lexer().line() as i32);
        // TeX writes `prev_graf` on the enclosing (parent) level before
        // `push_nest` (tex.web:22529); the new level starts with it copied
        // here so the parent keeps the raised count and `\the\prevgraf`
        // reads it back.
        if let Some(level) = self.levels.last_mut() {
            level.saved_prev_graf = prev_graf;
        }
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::PrevGraf, prev_graf, true);
        let token = self.ex.next_token();
        match token {
            Some(Token::Char(' ', Catcode::Space)) => {}
            Some(token) => self.ex.push_back((token, SourceSpan::SYNTHETIC)),
            None => {}
        }
        // `if nest_ptr=1 then build_page` (tex.web:22535): the top-level
        // level has the paragraph shell just pushed, so the display's
        // contributions move onto the page now.
        if self.levels.len() == 2 {
            self.build_page();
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

#[cfg(test)]
mod wide_class_tests {
    use super::class_of_wide;
    use prelum_math::Class;

    #[test]
    fn a_variable_wide_code_is_an_ordinary_noad() {
        // Class 7 of a wide math code is the variable class of a letter or
        // digit; TeX sets it as an ordinary noad in the current family
        // (tex.web:13540), not as the inner class.
        assert_eq!(class_of_wide((7 << 21) | (1 << 24) | 0x32), Class::Ord);
        assert_eq!(class_of_wide((2 << 21) | (2 << 24)), Class::Bin);
    }
}

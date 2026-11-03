//! The equivalence table.
//!
//! TeX keeps one dense array of meanings indexed by a control-sequence id, plus
//! a *save stack*: every local assignment pushes the old value, and leaving a
//! group pops back to the group's boundary.  That is the whole of `\begingroup`
//! and `\endgroup`, and it is why groups cost nothing when nothing is assigned.
//!
//! Spec §7.3: slots are dense and numeric, never a name-keyed map, because the
//! hot path must not hash.

use prelum_box::{Node, MAX_DIMEN};
use prelum_input::{Catcode, Cs, Spanned, Token};

/// What a control sequence means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Meaning {
    /// Not defined.  `\csname` turns this into `Relax`; `\let` copies it.
    Undefined,
    /// `\relax`: a control sequence that does nothing.
    Relax,
    /// A user macro.
    Macro(MacroId),
    /// A primitive the expander itself must act on.
    Primitive(Primitive),
    /// An integer register with a fixed index: `\countdef\countz` makes
    /// `\countz` mean `\count0` for good.
    Count(u16),
    /// A dimension register with a fixed index.
    Dimen(u16),
    /// A font identifier: the meaning `\font` gives its name, and the one
    /// `\nullfont` has from the start.
    Font(u16),
    /// `\chardef\a=65`: a character.  Used as a command it appends that
    /// character in horizontal mode.
    Char(u8),
    /// `\let\x=a`: a character *token*, with the catcode it had.  It behaves
    /// as the token would, so `\let\x={` makes `\x` open a group.
    CharToken { ch: u8, cat: Catcode },
    /// `\mathchardef\a="2A`: a math character, class, family and character
    /// packed into fifteen bits.
    MathChar(u16),
    /// `\toksdef\t=3`: a token register with a fixed index.  The list itself
    /// lives in the register file, not in the meaning, so two aliases of one
    /// register see the same list.
    Toks(u16),
    /// `skipdef`\c=3: a glue register with a fixed index.
    Skip(u16),
    /// `muskipdef`\c=3: a muglue register with a fixed index.  Its numbers are
    /// in mu, so it is a different kind of register from `Skip`.
    MuSkip(u16),
    /// A named integer parameter, `\tolerance`.  The meaning carries the slot,
    /// so `\let\x=\tolerance` copies the parameter, not its value.
    IntPar(IntPar),
    /// A named dimension parameter, `\parindent`.
    DimenPar(DimenPar),
    /// A named glue parameter, `\parskip`.
    GluePar(GluePar),
    /// A named token parameter, `\everypar`.  The list lives in the
    /// parameter table, not in the meaning, so two aliases see one list.
    ToksPar(ToksPar),
}

/// A primitive.
///
/// TeX enters every primitive into the eqtb when it starts (`primitive`,
/// `tex.web:12480`), so `\let`, `\ifx` and `\show` all see one meaning per
/// name.  This enum is that meaning: `\let\x=\count` copies a value, not a
/// name, and `\ifx\count\dimen` is false because the two values differ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Primitive {
    // Expansion: acted on by `Expander::next_expanded`.
    Expandafter,
    Noexpand,
    Csname,
    The,
    Number,
    String,
    Meaning,
    Romannumeral,
    // Assignments and definitions.
    Catcode,
    Endlinechar,
    Def,
    Gdef,
    Edef,
    Xdef,
    Let,
    Global,
    Long,
    Outer,
    Begingroup,
    Endgroup,
    Aftergroup,
    Afterassignment,
    Count,
    Dimen,
    Countdef,
    Dimendef,
    Chardef,
    Mathchardef,
    Toks,
    Toksdef,
    Skip,
    Skipdef,
    Muskip,
    Muskipdef,
    Advance,
    Multiply,
    Divide,
    Fontdimen,
    Font,
    Textfont,
    Scriptfont,
    Scriptscriptfont,
    Errorstopmode,
    Scrollmode,
    Nonstopmode,
    Batchmode,
    Lccode,
    Uccode,
    Sfcode,
    Mathcode,
    Delcode,
    Hyphenchar,
    Skewchar,
    // Lists and boxes.
    Hbox,
    Vbox,
    Vtop,
    /// `\vsplit<n> to <dimen>` (tex.web:19047).
    Vsplit,
    /// `\leaders`, `\cleaders` and `\xleaders` (tex.web:20902).
    Leaders,
    Cleaders,
    Xleaders,
    /// `\mark{...}` (tex.web:21245).
    Mark,
    /// `\\vadjust{...}`: vertical material for the page, written
    /// in a line (tex.web:21191).
    Vadjust,
    /// `\\discretionary{pre}{post}{no}`: where a line may break
    /// (tex.web:21388).
    Discretionary,
    /// `\\unkern`: the tail kern is removed (remove_item, tex.web:21256).
    Unkern,
    /// `\\lastkern`: the width of the tail kern (tex.web:8431).
    Lastkern,
    /// `\\ ` (the control space, tex.web:5657): a normal inter-word space.
    ExSpace,
    /// `\\special{...}`: a whatsit for the output driver
    /// (tex.web:13500).
    Special,
    // Alignments.
    Halign,
    /// `\setlanguage`: sets `\language` (tex.web:18257).
    Setlanguage,
    Valign,
    Cr,
    Crcr,
    Span,
    Omit,
    Noalign,
    /// The end of a `v` template; frozen in TeX, a primitive here because the
    /// eqtb is name-based (tex.web:15436).
    EndTemplate,
    /// The end of a `u` template, which sets `align_state` to zero.
    EndUTemplate,
    Setbox,
    Shipout,
    /// The end of an output routine, inserted after `\output`'s tokens.
    EndOutput,
    Box,
    Copy,
    // Box shifts: the next box is moved when it joins the list
    // (tex.web:21035).
    Moveleft,
    Moveright,
    Raise,
    Lower,
    // Unboxing: the box's list joins the current list (unpackage,
    // tex.web:21333).
    Unhbox,
    Unhcopy,
    Unvbox,
    Unvcopy,
    Wd,
    Ht,
    Dp,
    Hrule,
    Vrule,
    Hskip,
    Vskip,
    // The infinite shorthands (append_glue, tex.web:20596): a fixed glue, not
    // a scanned one.
    Hfil,
    Hfill,
    Hss,
    Hfilneg,
    Vfil,
    Vfill,
    Vss,
    Vfilneg,
    Kern,
    Penalty,
    Patterns,
    Hyphenation,
    Char,
    /// `\noboundary`: the next character takes no left boundary ligature
    /// (tex.web:20047).
    Noboundary,
    Immediate,
    /// `\write`: the expanded tokens go to a stream (tex.web:24847).
    Write,
    /// `\insert`: vertical material for a page class (tex.web:21191).
    Insert,
    /// `\openout`: a stream number becomes a file (tex.web:24930).
    Openout,
    /// `\closeout`: the file is written and the stream is free again
    /// (tex.web:24956).
    Closeout,
    /// `\input`: read a file and run it (tex.web:10260).
    Input,
    /// `\end`: finish the run (tex.web:20490).
    End,
    // Case shifting: a token list rewritten in place and put back.
    Uppercase,
    Lowercase,
    // An internal quantity that is not a parameter: `last_item` in
    // scan_something_internal (tex.web:8431).  It is read by \the and
    // \number, and cannot be assigned.
    Inputlineno,
    // The eight page quantities (set_page_dimen, tex.web:19240).  There is no
    // page builder, so the page is empty and they have its initial values.
    Pagegoal,
    Pagetotal,
    Pagestretch,
    Pagefilstretch,
    Pagefillstretch,
    Pagefilllstretch,
    Pageshrink,
    Pagedepth,
    // A paragraph break.  The tokenizer owns the control sequence; the meaning
    // exists so that \show and \ifx see it.
    Par,
    // \indent and \noindent (start_par, tex.web:21096).
    Indent,
    Noindent,
    // Conditionals.
    If,
    Ifcat,
    Ifx,
    Ifnum,
    Ifdim,
    Ifvoid,
    Ifhbox,
    Ifvbox,
    Ifodd,
    Ifcase,
    Iftrue,
    Iffalse,
    Or,
    Else,
    Fi,
    // Diagnostics.
    Message,
    Show,
    Showthe,
    /// `\showbox`: the box in a register, printed (tex.web:23714).
    Showbox,
    /// `\showlists`: the whole nest, printed (show_activities, tex.web:4394).
    Showlists,
    /// `\dump`: write the tables and stop (`stop`, tex.web:20471).  The
    /// interpreter only ends the run; the host writes the file.
    Dump,
}

impl Primitive {
    /// Every primitive this engine binds, in the order it binds them.
    pub const ALL: &'static [Self] = &[
        Self::Expandafter,
        Self::Noexpand,
        Self::Csname,
        Self::The,
        Self::Number,
        Self::String,
        Self::Meaning,
        Self::Romannumeral,
        Self::Catcode,
        Self::Endlinechar,
        Self::Def,
        Self::Gdef,
        Self::Edef,
        Self::Xdef,
        Self::Let,
        Self::Global,
        Self::Long,
        Self::Outer,
        Self::Begingroup,
        Self::Endgroup,
        Self::Aftergroup,
        Self::Afterassignment,
        Self::Count,
        Self::Dimen,
        Self::Countdef,
        Self::Dimendef,
        Self::Chardef,
        Self::Mathchardef,
        Self::Toks,
        Self::Toksdef,
        Self::Skip,
        Self::Skipdef,
        Self::Muskip,
        Self::Muskipdef,
        Self::Advance,
        Self::Multiply,
        Self::Divide,
        Self::Fontdimen,
        Self::Font,
        Self::Textfont,
        Self::Scriptfont,
        Self::Scriptscriptfont,
        Self::Errorstopmode,
        Self::Scrollmode,
        Self::Nonstopmode,
        Self::Batchmode,
        Self::Lccode,
        Self::Uccode,
        Self::Sfcode,
        Self::Mathcode,
        Self::Delcode,
        Self::Hyphenchar,
        Self::Skewchar,
        Self::Hbox,
        Self::Vbox,
        Self::Vtop,
        Self::Vsplit,
        Self::Leaders,
        Self::Cleaders,
        Self::Xleaders,
        Self::Mark,
        Self::Vadjust,
        Self::Discretionary,
        Self::Unkern,
        Self::Lastkern,
        Self::ExSpace,
        Self::Special,
        Self::Halign,
        Self::Setlanguage,
        Self::Valign,
        Self::Cr,
        Self::Crcr,
        Self::Span,
        Self::Omit,
        Self::Noalign,
        Self::EndTemplate,
        Self::EndUTemplate,
        Self::Setbox,
        Self::Shipout,
        Self::EndOutput,
        Self::Box,
        Self::Copy,
        Self::Moveleft,
        Self::Moveright,
        Self::Raise,
        Self::Lower,
        Self::Unhbox,
        Self::Unhcopy,
        Self::Unvbox,
        Self::Unvcopy,
        Self::Wd,
        Self::Ht,
        Self::Dp,
        Self::Hrule,
        Self::Vrule,
        Self::Hskip,
        Self::Vskip,
        Self::Hfil,
        Self::Hfill,
        Self::Hss,
        Self::Hfilneg,
        Self::Vfil,
        Self::Vfill,
        Self::Vss,
        Self::Vfilneg,
        Self::Kern,
        Self::Penalty,
        Self::Patterns,
        Self::Hyphenation,
        Self::Char,
        Self::Noboundary,
        Self::Immediate,
        Self::Write,
        Self::Insert,
        Self::Openout,
        Self::Closeout,
        Self::Input,
        Self::End,
        Self::Uppercase,
        Self::Lowercase,
        Self::Inputlineno,
        Self::Pagegoal,
        Self::Pagetotal,
        Self::Pagestretch,
        Self::Pagefilstretch,
        Self::Pagefillstretch,
        Self::Pagefilllstretch,
        Self::Pageshrink,
        Self::Pagedepth,
        Self::Par,
        Self::Indent,
        Self::Noindent,
        Self::If,
        Self::Ifcat,
        Self::Ifx,
        Self::Ifnum,
        Self::Ifdim,
        Self::Ifvoid,
        Self::Ifhbox,
        Self::Ifvbox,
        Self::Ifodd,
        Self::Ifcase,
        Self::Iftrue,
        Self::Iffalse,
        Self::Or,
        Self::Else,
        Self::Fi,
        Self::Message,
        Self::Show,
        Self::Showthe,
        Self::Showbox,
        Self::Showlists,
        Self::Dump,
    ];

    /// The slot in `ALL`.
    ///
    /// A format writes this number instead of the name, and the engine hash in
    /// its header is what makes the numbering safe to change: a format from a
    /// build that numbered primitives differently is refused before it is read.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&p| p == self)
            .expect("every primitive is in ALL")
    }

    /// The name the primitive is bound to, which is also the name TeX prints
    /// for it (`print_cmd_chr`).
    #[must_use]
    pub const fn name(self) -> &'static [u8] {
        match self {
            Self::Expandafter => b"expandafter",
            Self::Noexpand => b"noexpand",
            Self::Csname => b"csname",
            Self::The => b"the",
            Self::Number => b"number",
            Self::String => b"string",
            Self::Meaning => b"meaning",
            Self::Romannumeral => b"romannumeral",
            Self::Catcode => b"catcode",
            Self::Endlinechar => b"endlinechar",
            Self::Def => b"def",
            Self::Gdef => b"gdef",
            Self::Edef => b"edef",
            Self::Xdef => b"xdef",
            Self::Let => b"let",
            Self::Global => b"global",
            Self::Long => b"long",
            Self::Outer => b"outer",
            Self::Begingroup => b"begingroup",
            Self::Endgroup => b"endgroup",
            Self::Aftergroup => b"aftergroup",
            Self::Afterassignment => b"afterassignment",
            Self::Count => b"count",
            Self::Dimen => b"dimen",
            Self::Countdef => b"countdef",
            Self::Dimendef => b"dimendef",
            Self::Chardef => b"chardef",
            Self::Mathchardef => b"mathchardef",
            Self::Toks => b"toks",
            Self::Toksdef => b"toksdef",
            Self::Skip => b"skip",
            Self::Skipdef => b"skipdef",
            Self::Muskip => b"muskip",
            Self::Muskipdef => b"muskipdef",
            Self::Advance => b"advance",
            Self::Multiply => b"multiply",
            Self::Divide => b"divide",
            Self::Fontdimen => b"fontdimen",
            Self::Font => b"font",
            Self::Textfont => b"textfont",
            Self::Scriptfont => b"scriptfont",
            Self::Scriptscriptfont => b"scriptscriptfont",
            Self::Errorstopmode => b"errorstopmode",
            Self::Scrollmode => b"scrollmode",
            Self::Nonstopmode => b"nonstopmode",
            Self::Batchmode => b"batchmode",
            Self::Lccode => b"lccode",
            Self::Uccode => b"uccode",
            Self::Sfcode => b"sfcode",
            Self::Mathcode => b"mathcode",
            Self::Delcode => b"delcode",
            Self::Hyphenchar => b"hyphenchar",
            Self::Skewchar => b"skewchar",
            Self::Hbox => b"hbox",
            Self::Vbox => b"vbox",
            Self::Vtop => b"vtop",
            Self::Vsplit => b"vsplit",
            Self::Leaders => b"leaders",
            Self::Cleaders => b"cleaders",
            Self::Xleaders => b"xleaders",
            Self::Mark => b"mark",
            Self::Vadjust => b"vadjust",
            Self::Discretionary => b"discretionary",
            Self::Unkern => b"unkern",
            Self::Lastkern => b"lastkern",
            Self::ExSpace => b" ",
            Self::Special => b"special",
            Self::Halign => b"halign",
            Self::Setlanguage => b"setlanguage",
            Self::Valign => b"valign",
            Self::Cr => b"cr",
            Self::Crcr => b"crcr",
            Self::Span => b"span",
            Self::Omit => b"omit",
            Self::Noalign => b"noalign",
            Self::EndTemplate => b"endtemplate",
            Self::EndUTemplate => b"endutemplate",
            Self::Setbox => b"setbox",
            Self::Shipout => b"shipout",
            // The end of an output routine, which only this engine can write:
            // the name has an `@`, so no document can type it.
            Self::EndOutput => b"prelum@endoutput",
            Self::Box => b"box",
            Self::Copy => b"copy",
            Self::Moveleft => b"moveleft",
            Self::Moveright => b"moveright",
            Self::Raise => b"raise",
            Self::Lower => b"lower",
            Self::Unhbox => b"unhbox",
            Self::Unhcopy => b"unhcopy",
            Self::Unvbox => b"unvbox",
            Self::Unvcopy => b"unvcopy",
            Self::Wd => b"wd",
            Self::Ht => b"ht",
            Self::Dp => b"dp",
            Self::Hrule => b"hrule",
            Self::Vrule => b"vrule",
            Self::Hskip => b"hskip",
            Self::Vskip => b"vskip",
            Self::Hfil => b"hfil",
            Self::Hfill => b"hfill",
            Self::Hss => b"hss",
            Self::Hfilneg => b"hfilneg",
            Self::Vfil => b"vfil",
            Self::Vfill => b"vfill",
            Self::Vss => b"vss",
            Self::Vfilneg => b"vfilneg",
            Self::Kern => b"kern",
            Self::Penalty => b"penalty",
            Self::Patterns => b"patterns",
            Self::Hyphenation => b"hyphenation",
            Self::Char => b"char",
            Self::Noboundary => b"noboundary",
            Self::Immediate => b"immediate",
            Self::Write => b"write",
            Self::Insert => b"insert",
            Self::Openout => b"openout",
            Self::Closeout => b"closeout",
            Self::Input => b"input",
            Self::End => b"end",
            Self::Uppercase => b"uppercase",
            Self::Lowercase => b"lowercase",
            Self::Inputlineno => b"inputlineno",
            Self::Pagegoal => b"pagegoal",
            Self::Pagetotal => b"pagetotal",
            Self::Pagestretch => b"pagestretch",
            Self::Pagefilstretch => b"pagefilstretch",
            Self::Pagefillstretch => b"pagefillstretch",
            Self::Pagefilllstretch => b"pagefilllstretch",
            Self::Pageshrink => b"pageshrink",
            Self::Pagedepth => b"pagedepth",
            Self::Par => b"par",
            Self::Indent => b"indent",
            Self::Noindent => b"noindent",
            Self::If => b"if",
            Self::Ifcat => b"ifcat",
            Self::Ifx => b"ifx",
            Self::Ifnum => b"ifnum",
            Self::Ifdim => b"ifdim",
            Self::Ifvoid => b"ifvoid",
            Self::Ifhbox => b"ifhbox",
            Self::Ifvbox => b"ifvbox",
            Self::Ifodd => b"ifodd",
            Self::Ifcase => b"ifcase",
            Self::Iftrue => b"iftrue",
            Self::Iffalse => b"iffalse",
            Self::Or => b"or",
            Self::Else => b"else",
            Self::Fi => b"fi",
            Self::Message => b"message",
            Self::Show => b"show",
            Self::Showthe => b"showthe",
            Self::Showbox => b"showbox",
            Self::Showlists => b"showlists",
            Self::Dump => b"dump",
        }
    }

    /// The math size a `\textfont`-style primitive names, if it is one.
    #[must_use]
    pub const fn math_size(self) -> Option<MathSize> {
        match self {
            Self::Textfont => Some(MathSize::Text),
            Self::Scriptfont => Some(MathSize::Script),
            Self::Scriptscriptfont => Some(MathSize::ScriptScript),
            _ => None,
        }
    }

    /// The index of the `page_so_far` entry a page quantity reads, if it is
    /// one (`tex.web:19258`).
    #[must_use]
    pub const fn page_dimen(self) -> Option<usize> {
        match self {
            Self::Pagegoal => Some(0),
            Self::Pagetotal => Some(1),
            Self::Pagestretch => Some(2),
            Self::Pagefilstretch => Some(3),
            Self::Pagefillstretch => Some(4),
            Self::Pagefilllstretch => Some(5),
            Self::Pageshrink => Some(6),
            Self::Pagedepth => Some(7),
            _ => None,
        }
    }

    /// The mode a `\batchmode`-style primitive selects, if it is one.
    #[must_use]
    pub const fn interaction(self) -> Option<Interaction> {
        match self {
            Self::Batchmode => Some(Interaction::Batch),
            Self::Nonstopmode => Some(Interaction::Nonstop),
            Self::Scrollmode => Some(Interaction::Scroll),
            Self::Errorstopmode => Some(Interaction::ErrorStop),
            _ => None,
        }
    }
}

/// An index into the macro arena.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MacroId(u32);

impl MacroId {
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// A macro definition.
///
/// `param_text` is the text between the name and the opening brace, with
/// `Token::Param(n)` standing for `#n` — so `\def\a#1,#2.{..}` is
/// `[Param(1), Char(','), Param(2), Char('.')]`.  Keeping the delimiters in one
/// list rather than splitting them into a separate structure means `\show`
/// can print a definition back exactly as it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Macro {
    pub param_text: Vec<Token>,
    pub body: Vec<Spanned>,
    /// `\long`: the arguments may contain `\par`.
    pub long: bool,
    /// `\outer`: the macro may not appear in an argument (not enforced yet).
    pub outer: bool,
}

impl Macro {
    /// How many parameters the macro takes.
    #[must_use]
    pub fn parameter_count(&self) -> usize {
        self.param_text
            .iter()
            .filter(|t| matches!(t, Token::Param(_)))
            .count()
    }
}

/// A restoration to perform when a group closes.
///
/// Meanings are restored by the eqtb itself, because it owns them.  Catcodes
/// and the endline character belong to the tokenizer, so they come back to the
/// caller as a list.  TeX keeps all three in the same array and the same save
/// stack; this is the same thing with the array split by owner.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Undo {
    Catcode(u8, Catcode),
    Endlinechar(Option<u8>),
}

/// A character code table: the five tables `def_code` writes
/// (`tex.web:23044`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    /// `\lccode`: the lower-case mapping, 0..=255.
    Lower,
    /// `\uccode`: the upper-case mapping, 0..=255.
    Upper,
    /// `\sfcode`: the space factor, 0..=32767.
    SpaceFactor,
    /// `\mathcode`: class, family and character, 0..=32768.  32768
    /// (`"8000`) marks the character as active.
    Math,
    /// `\delcode`: small family, family and character, or -1 for none.
    Delimiter,
}

impl Code {
    /// Every table, in slot order.
    pub const ALL: &'static [Self] = &[
        Self::Lower,
        Self::Upper,
        Self::SpaceFactor,
        Self::Math,
        Self::Delimiter,
    ];

    /// The slot in the code array.
    const fn index(self) -> usize {
        match self {
            Self::Lower => 0,
            Self::Upper => 1,
            Self::SpaceFactor => 2,
            Self::Math => 3,
            Self::Delimiter => 4,
        }
    }

    /// The largest legal value (`@<Let |n| be the largest legal code value@>`).
    #[must_use]
    pub const fn max(self) -> i32 {
        match self {
            Self::Lower | Self::Upper => 255,
            Self::SpaceFactor => 32_767,
            Self::Math => 32_768,
            Self::Delimiter => 16_777_215,
        }
    }

    /// Whether a negative value is legal.  Only `\delcode` has one, and -1
    /// means "no delimiter".
    #[must_use]
    pub const fn allows_negative(self) -> bool {
        matches!(self, Self::Delimiter)
    }

    /// The table's name, for diagnostics.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lower => "lccode",
            Self::Upper => "uccode",
            Self::SpaceFactor => "sfcode",
            Self::Math => "mathcode",
            Self::Delimiter => "delcode",
        }
    }
}

/// How many code tables exist.
pub const CODES: usize = 5;

/// An integer parameter: the `int_par` region of the eqtb, which unlike a
/// register has a fixed, named slot (`tex.web:5029`).
///
/// The order is the order of `int_base+code` in `tex.web:4985`, so a slot
/// number is a section of the source, not an accident of this file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IntPar {
    Pretolerance,
    Tolerance,
    LinePenalty,
    HyphenPenalty,
    ExHyphenPenalty,
    ClubPenalty,
    WidowPenalty,
    DisplayWidowPenalty,
    BrokenPenalty,
    BinOpPenalty,
    RelPenalty,
    PreDisplayPenalty,
    PostDisplayPenalty,
    InterLinePenalty,
    DoubleHyphenDemerits,
    FinalHyphenDemerits,
    AdjDemerits,
    Mag,
    DelimiterFactor,
    Looseness,
    Time,
    Day,
    Month,
    Year,
    ShowBoxBreadth,
    ShowBoxDepth,
    HBadness,
    VBadness,
    Pausing,
    TracingOnline,
    TracingMacros,
    TracingStats,
    TracingParagraphs,
    TracingPages,
    TracingOutput,
    TracingLostChars,
    TracingCommands,
    TracingRestores,
    UCHyph,
    OutputPenalty,
    MaxDeadCycles,
    /// `\deadcycles`: output routines that have run without a `\shipout`
    /// since the last one that shipped.  TeX keeps it outside the eqtb
    /// (`tex.web:1014`); here it is an ordinary integer parameter, which is
    /// what makes it readable and assignable.
    DeadCycles,
    /// `\spacefactor`: the punctuation state of the last character, 1000 in
    /// the ordinary case.  TeX keeps it in the nest (`set_aux`); here it is
    /// an integer parameter, so a group restores it and a format carries it.
    SpaceFactor,
    /// `\insertpenalties`: insertions held over from the last page.  The page
    /// builder does not place insertions yet, so it stays zero
    /// (tex.web:1004).
    InsertPenalties,
    HangAfter,
    FloatingPenalty,
    GlobalDefs,
    Fam,
    EscapeChar,
    DefaultHyphenchar,
    DefaultSkewchar,
    NewLineChar,
    Language,
    LeftHyphenMin,
    RightHyphenMin,
    HoldingInserts,
    ErrorContextLines,
    /// `\badness`.  Not an `int_par` in `tex.web` (it is a `last_item`),
    /// but this engine keeps it in the table so trip.tex line 20 can read it
    /// before a paragraph exists (spec/interp.allium, P3).
    Badness,
}

impl IntPar {
    /// Every parameter, in slot order.
    pub const ALL: &'static [Self] = &[
        Self::Pretolerance,
        Self::Tolerance,
        Self::LinePenalty,
        Self::HyphenPenalty,
        Self::ExHyphenPenalty,
        Self::ClubPenalty,
        Self::WidowPenalty,
        Self::DisplayWidowPenalty,
        Self::BrokenPenalty,
        Self::BinOpPenalty,
        Self::RelPenalty,
        Self::PreDisplayPenalty,
        Self::PostDisplayPenalty,
        Self::InterLinePenalty,
        Self::DoubleHyphenDemerits,
        Self::FinalHyphenDemerits,
        Self::AdjDemerits,
        Self::Mag,
        Self::DelimiterFactor,
        Self::Looseness,
        Self::Time,
        Self::Day,
        Self::Month,
        Self::Year,
        Self::ShowBoxBreadth,
        Self::ShowBoxDepth,
        Self::HBadness,
        Self::VBadness,
        Self::Pausing,
        Self::TracingOnline,
        Self::TracingMacros,
        Self::TracingStats,
        Self::TracingParagraphs,
        Self::TracingPages,
        Self::TracingOutput,
        Self::TracingLostChars,
        Self::TracingCommands,
        Self::TracingRestores,
        Self::UCHyph,
        Self::OutputPenalty,
        Self::MaxDeadCycles,
        Self::DeadCycles,
        Self::SpaceFactor,
        Self::InsertPenalties,
        Self::HangAfter,
        Self::FloatingPenalty,
        Self::GlobalDefs,
        Self::Fam,
        Self::EscapeChar,
        Self::DefaultHyphenchar,
        Self::DefaultSkewchar,
        Self::NewLineChar,
        Self::Language,
        Self::LeftHyphenMin,
        Self::RightHyphenMin,
        Self::HoldingInserts,
        Self::ErrorContextLines,
        Self::Badness,
    ];

    /// The slot in the parameter array.  The variants are fieldless and in
    /// slot order, so the discriminant is the slot.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The value iniTeX gives the parameter (`tex.web:5235`).  The date is a
    /// constant because the engine must not read the host clock (RULEBOOK §2):
    /// TeX's own fallback is noon on 4 July 1776.
    #[must_use]
    pub const fn initial(self) -> i32 {
        match self {
            Self::Tolerance => 10_000,
            Self::Mag => 1000,
            Self::HangAfter => 1,
            Self::MaxDeadCycles => 25,
            Self::SpaceFactor => 1000,
            Self::EscapeChar => 92,
            Self::Time => 720,
            Self::Day => 4,
            Self::Month => 7,
            Self::Year => 1776,
            _ => 0,
        }
    }

    /// The name the primitive is bound to.
    #[must_use]
    pub const fn name(self) -> &'static [u8] {
        match self {
            Self::Pretolerance => b"pretolerance",
            Self::Tolerance => b"tolerance",
            Self::LinePenalty => b"linepenalty",
            Self::HyphenPenalty => b"hyphenpenalty",
            Self::ExHyphenPenalty => b"exhyphenpenalty",
            Self::ClubPenalty => b"clubpenalty",
            Self::WidowPenalty => b"widowpenalty",
            Self::DisplayWidowPenalty => b"displaywidowpenalty",
            Self::BrokenPenalty => b"brokenpenalty",
            Self::BinOpPenalty => b"binoppenalty",
            Self::RelPenalty => b"relpenalty",
            Self::PreDisplayPenalty => b"predisplaypenalty",
            Self::PostDisplayPenalty => b"postdisplaypenalty",
            Self::InterLinePenalty => b"interlinepenalty",
            Self::DoubleHyphenDemerits => b"doublehyphendemerits",
            Self::FinalHyphenDemerits => b"finalhyphendemerits",
            Self::AdjDemerits => b"adjdemerits",
            Self::Mag => b"mag",
            Self::DelimiterFactor => b"delimiterfactor",
            Self::Looseness => b"looseness",
            Self::Time => b"time",
            Self::Day => b"day",
            Self::Month => b"month",
            Self::Year => b"year",
            Self::ShowBoxBreadth => b"showboxbreadth",
            Self::ShowBoxDepth => b"showboxdepth",
            Self::HBadness => b"hbadness",
            Self::VBadness => b"vbadness",
            Self::Pausing => b"pausing",
            Self::TracingOnline => b"tracingonline",
            Self::TracingMacros => b"tracingmacros",
            Self::TracingStats => b"tracingstats",
            Self::TracingParagraphs => b"tracingparagraphs",
            Self::TracingPages => b"tracingpages",
            Self::TracingOutput => b"tracingoutput",
            Self::TracingLostChars => b"tracinglostchars",
            Self::TracingCommands => b"tracingcommands",
            Self::TracingRestores => b"tracingrestores",
            Self::UCHyph => b"uchyph",
            Self::OutputPenalty => b"outputpenalty",
            Self::MaxDeadCycles => b"maxdeadcycles",
            Self::DeadCycles => b"deadcycles",
            Self::SpaceFactor => b"spacefactor",
            Self::InsertPenalties => b"insertpenalties",
            Self::HangAfter => b"hangafter",
            Self::FloatingPenalty => b"floatingpenalty",
            Self::GlobalDefs => b"globaldefs",
            Self::Fam => b"fam",
            Self::EscapeChar => b"escapechar",
            Self::DefaultHyphenchar => b"defaulthyphenchar",
            Self::DefaultSkewchar => b"defaultskewchar",
            Self::NewLineChar => b"newlinechar",
            Self::Language => b"language",
            Self::LeftHyphenMin => b"lefthyphenmin",
            Self::RightHyphenMin => b"righthyphenmin",
            Self::HoldingInserts => b"holdinginserts",
            Self::ErrorContextLines => b"errorcontextlines",
            Self::Badness => b"badness",
        }
    }
}

/// How many integer parameters exist: the 54 of `tex.web`, plus `\badness`
/// (a `last_item` there) and `\deadcycles` (a page integer there).
pub const INT_PARS: usize = 58;

/// A dimension parameter: the `dimen_par` region (`tex.web:5323`), in the
/// order of `dimen_base+code`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DimenPar {
    ParIndent,
    MathSurround,
    LineSkipLimit,
    HSize,
    VSize,
    MaxDepth,
    SplitMaxDepth,
    BoxMaxDepth,
    HFuzz,
    VFuzz,
    DelimiterShortfall,
    NullDelimiterSpace,
    ScriptSpace,
    PreDisplaySize,
    DisplayWidth,
    DisplayIndent,
    OverfullRule,
    HangIndent,
    HOffset,
    VOffset,
    EmergencyStretch,
    /// `\prevdepth`: the depth of the last box in the current vertical list.
    /// TeX keeps it in the nest (`push_nest`, tex.web:4335); here it is a
    /// dimension parameter, and the interpreter saves it when it pushes a
    /// list and restores it when it pops one.
    Prevdepth,
}

impl DimenPar {
    /// Every dimension parameter, in slot order.
    pub const ALL: &'static [Self] = &[
        Self::ParIndent,
        Self::MathSurround,
        Self::LineSkipLimit,
        Self::HSize,
        Self::VSize,
        Self::MaxDepth,
        Self::SplitMaxDepth,
        Self::BoxMaxDepth,
        Self::HFuzz,
        Self::VFuzz,
        Self::DelimiterShortfall,
        Self::NullDelimiterSpace,
        Self::ScriptSpace,
        Self::PreDisplaySize,
        Self::DisplayWidth,
        Self::DisplayIndent,
        Self::OverfullRule,
        Self::HangIndent,
        Self::HOffset,
        Self::VOffset,
        Self::EmergencyStretch,
        Self::Prevdepth,
    ];

    /// The slot in the parameter array.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The name the primitive is bound to.
    #[must_use]
    pub const fn name(self) -> &'static [u8] {
        match self {
            Self::ParIndent => b"parindent",
            Self::MathSurround => b"mathsurround",
            Self::LineSkipLimit => b"lineskiplimit",
            Self::HSize => b"hsize",
            Self::VSize => b"vsize",
            Self::MaxDepth => b"maxdepth",
            Self::SplitMaxDepth => b"splitmaxdepth",
            Self::BoxMaxDepth => b"boxmaxdepth",
            Self::HFuzz => b"hfuzz",
            Self::VFuzz => b"vfuzz",
            Self::DelimiterShortfall => b"delimitershortfall",
            Self::NullDelimiterSpace => b"nulldelimiterspace",
            Self::ScriptSpace => b"scriptspace",
            Self::PreDisplaySize => b"predisplaysize",
            Self::DisplayWidth => b"displaywidth",
            Self::DisplayIndent => b"displayindent",
            Self::OverfullRule => b"overfullrule",
            Self::HangIndent => b"hangindent",
            Self::HOffset => b"hoffset",
            Self::VOffset => b"voffset",
            Self::EmergencyStretch => b"emergencystretch",
            Self::Prevdepth => b"prevdepth",
        }
    }

    /// The value iniTeX gives the parameter.  Every one is zero except
    /// `\prevdepth`, which is "nothing here yet" (tex.web:4832).
    #[must_use]
    pub const fn initial(self) -> i32 {
        /// One point, in scaled points.
        const UNITY: i32 = 65_536;
        match self {
            Self::Prevdepth => crate::interp::IGNORE_DEPTH,
            // tex.web:2320: \maxdepth is 4pt, and the two split depths are
            // unbounded until the user says otherwise.
            Self::MaxDepth => 4 * UNITY,
            Self::SplitMaxDepth | Self::BoxMaxDepth => prelum_box::MAX_DIMEN,
            Self::DelimiterShortfall => 5 * UNITY,
            // 1.2pt, which is 12/10 of a point.
            Self::NullDelimiterSpace => 12 * UNITY / 10,
            Self::ScriptSpace => UNITY / 2,
            _ => 0,
        }
    }
}

/// How many dimension parameters exist (`dimen_pars`, `tex.web:5323`).
pub const DIMEN_PARS: usize = 22;

/// A glue parameter: the `glue_par` region (`tex.web:4600`), in the order of
/// `glue_base+code`.  The last three hold muglue, whose numbers are in mu
/// rather than points (spec/muglue.allium).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GluePar {
    LineSkip,
    BaselineSkip,
    ParSkip,
    AboveDisplaySkip,
    BelowDisplaySkip,
    AboveDisplayShortSkip,
    BelowDisplayShortSkip,
    LeftSkip,
    RightSkip,
    TopSkip,
    SplitTopSkip,
    TabSkip,
    SpaceSkip,
    XSpaceSkip,
    ParFillSkip,
    ThinMuSkip,
    MedMuSkip,
    ThickMuSkip,
}

/// A glue specification with both orders normal, for the initial values.
const fn normal_glue(width: i32, stretch: i32, shrink: i32) -> Glue {
    Glue {
        width,
        stretch,
        shrink,
        stretch_order: 0,
        shrink_order: 0,
    }
}

impl GluePar {
    /// Every glue parameter, in slot order.
    pub const ALL: &'static [Self] = &[
        Self::LineSkip,
        Self::BaselineSkip,
        Self::ParSkip,
        Self::AboveDisplaySkip,
        Self::BelowDisplaySkip,
        Self::AboveDisplayShortSkip,
        Self::BelowDisplayShortSkip,
        Self::LeftSkip,
        Self::RightSkip,
        Self::TopSkip,
        Self::SplitTopSkip,
        Self::TabSkip,
        Self::SpaceSkip,
        Self::XSpaceSkip,
        Self::ParFillSkip,
        Self::ThinMuSkip,
        Self::MedMuSkip,
        Self::ThickMuSkip,
    ];

    /// The slot in the parameter array.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Whether the value is muglue: its numbers are in mu, and it is scanned
    /// and printed in that unit (`assign_mu_glue`, tex.web:4164).
    #[must_use]
    pub const fn is_mu(self) -> bool {
        matches!(self, Self::ThinMuSkip | Self::MedMuSkip | Self::ThickMuSkip)
    }

    /// The value the parameter starts with (tex.web:2321).
    ///
    /// \baselineskip is 12pt and \parskip is 0pt plus 1pt, so a plain
    /// document has lines 12pt apart and paragraphs set off from each other;
    /// \topskip and \splittopskip are 10pt, and \parfillskip is 0pt plus
    /// 1fil, which is what pushes the last line of a paragraph left.
    #[must_use]
    pub const fn initial(self) -> Glue {
        /// One point, in scaled points.
        const UNITY: i32 = 65_536;
        match self {
            Self::BaselineSkip => normal_glue(12 * UNITY, 0, 0),
            Self::ParSkip => normal_glue(0, UNITY, 0),
            Self::AboveDisplaySkip | Self::BelowDisplaySkip => {
                normal_glue(10 * UNITY, 2 * UNITY, 5 * UNITY)
            }
            Self::AboveDisplayShortSkip | Self::BelowDisplayShortSkip => {
                normal_glue(7 * UNITY, 2 * UNITY, 4 * UNITY)
            }
            Self::TopSkip | Self::SplitTopSkip => normal_glue(10 * UNITY, 0, 0),
            // 0pt plus 1fil: the stretch is one unit of the highest order.
            Self::ParFillSkip => Glue {
                width: 0,
                stretch: UNITY,
                shrink: 0,
                stretch_order: 1,
                shrink_order: 0,
            },
            _ => normal_glue(0, 0, 0),
        }
    }

    /// The name the primitive is bound to.
    #[must_use]
    pub const fn name(self) -> &'static [u8] {
        match self {
            Self::LineSkip => b"lineskip",
            Self::BaselineSkip => b"baselineskip",
            Self::ParSkip => b"parskip",
            Self::AboveDisplaySkip => b"abovedisplayskip",
            Self::BelowDisplaySkip => b"belowdisplayskip",
            Self::AboveDisplayShortSkip => b"abovedisplayshortskip",
            Self::BelowDisplayShortSkip => b"belowdisplayshortskip",
            Self::LeftSkip => b"leftskip",
            Self::RightSkip => b"rightskip",
            Self::TopSkip => b"topskip",
            Self::SplitTopSkip => b"splittopskip",
            Self::TabSkip => b"tabskip",
            Self::SpaceSkip => b"spaceskip",
            Self::XSpaceSkip => b"xspaceskip",
            Self::ParFillSkip => b"parfillskip",
            Self::ThinMuSkip => b"thinmuskip",
            Self::MedMuSkip => b"medmuskip",
            Self::ThickMuSkip => b"thickmuskip",
        }
    }
}

/// How many glue parameters exist: 15 in points and 3 in mu.
pub const GLUE_PARS: usize = 18;

/// A token parameter: the ten fixed token-list slots of region 4
/// (`local_base`..`toks_base-1`, `tex.web:4720`).  They are assigned like
/// `\toks` registers but have a name instead of a number, and the paragraph
/// builder and the page builder read them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToksPar {
    Output,
    EveryPar,
    EveryMath,
    EveryDisplay,
    EveryHbox,
    EveryVbox,
    EveryJob,
    EveryCr,
    ErrHelp,
    /// `\topmark`: the last mark on the page before this one (tex.web:1232).
    TopMark,
    /// `\firstmark`: the first mark on the page being shipped.
    FirstMark,
    /// `\botmark`: the last mark on the page being shipped.
    BotMark,
    /// `\splitfirstmark`: the first mark of the last `\vsplit`.
    SplitFirstMark,
    /// `\splitbotmark`: the last mark of the last `\vsplit`.
    SplitBotMark,
}

impl ToksPar {
    /// Every token parameter, in slot order.
    pub const ALL: &'static [Self] = &[
        Self::Output,
        Self::EveryPar,
        Self::EveryMath,
        Self::EveryDisplay,
        Self::EveryHbox,
        Self::EveryVbox,
        Self::EveryJob,
        Self::EveryCr,
        Self::ErrHelp,
        Self::TopMark,
        Self::FirstMark,
        Self::BotMark,
        Self::SplitFirstMark,
        Self::SplitBotMark,
    ];

    /// The slot in the parameter array.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The name the primitive is bound to.
    #[must_use]
    pub const fn name(self) -> &'static [u8] {
        match self {
            Self::Output => b"output",
            Self::EveryPar => b"everypar",
            Self::EveryMath => b"everymath",
            Self::EveryDisplay => b"everydisplay",
            Self::EveryHbox => b"everyhbox",
            Self::EveryVbox => b"everyvbox",
            Self::EveryJob => b"everyjob",
            Self::EveryCr => b"everycr",
            Self::ErrHelp => b"errhelp",
            Self::TopMark => b"topmark",
            Self::FirstMark => b"firstmark",
            Self::BotMark => b"botmark",
            Self::SplitFirstMark => b"splitfirstmark",
            Self::SplitBotMark => b"splitbotmark",
        }
    }
}

/// How many token parameters exist (`every_cr_loc-local_base+1`, `tex.web:4727`).
pub const TOKS_PARS: usize = 14;

/// How many math families each of the three tables holds (`tex.web:4745`).
pub const MATH_FAMILIES: usize = 16;

/// The three math sizes.  Each is a table of sixteen families; a family is
/// looked up at the size the formula is being set in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MathSize {
    Text,
    Script,
    ScriptScript,
}

/// TeX's interaction mode (`interaction`, `tex.web:1747`).
///
/// The engine collects diagnostics and keeps going instead of stopping at the
/// terminal, so the mode has no effect on the run yet; it is recorded because
/// the four primitives set it and `\show` prints it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Interaction {
    Batch,
    Nonstop,
    Scroll,
    #[default]
    ErrorStop,
}

impl MathSize {
    /// The three sizes, in `text_size`, `script_size`,
    /// `script_script_size` order.
    pub const ALL: [Self; 3] = [Self::Text, Self::Script, Self::ScriptScript];

    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Text => 0,
            Self::Script => 1,
            Self::ScriptScript => 2,
        }
    }
}

/// One entry on the save stack.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Save {
    Meaning(Cs, Meaning),
    Catcode(u8, Catcode),
    Endlinechar(Option<u8>),
    Count(u16, i32),
    Dimen(u16, i32),
    IntPar(IntPar, i32),
    Code(Code, u8, i32),
    Toks(u16, Vec<Spanned>),
    Skip(u16, Glue),
    MuSkip(u16, Glue),
    DimenPar(DimenPar, i32),
    GluePar(GluePar, Glue),
    ToksPar(ToksPar, Vec<Spanned>),
    MathFont(MathSize, u8, i32),
    CurFont(u16),
    Box(u16, Option<Node>),
}

/// How many registers of each kind exist (`tex.web:4091`).
pub const REGISTERS: usize = 256;

/// A font, as far as L1 needs one.
///
/// Metrics — character widths, ligatures, kerns — belong to L2
/// (`prelum-font-tfm`).  What L1 needs is the parameter list that
/// `\fontdimen` reads and writes, and an identity that `\ifx` can compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    /// The identifier `\font` defined, which is what `\the\textfont2`
    /// inserts (`font_id_text`, `tex.web:5507`).  `None` is the null font,
    /// whose identifier is `\nullfont`.
    pub id: Option<Cs>,
    pub name: Box<[u8]>,
    /// The `\fontdimen` values, in scaled points.  A font starts with seven;
    /// `\fontdimen` may add more to the last font loaded (`tex.web:11286`).
    pub params: Vec<i32>,
    /// `\hyphenchar`: the character that enables hyphenation, or -1.
    pub hyphen_char: i32,
    /// `\skewchar`: the character that carries an accent, or -1.
    pub skew_char: i32,
    /// The size the font is used at, in scaled points.
    pub size: i32,
    /// The metric file, already scaled to `size`.
    pub metrics: Option<prelum_font_tfm::Tfm>,
}

impl Font {
    /// The null font (`tex.web:10784`): seven zero parameters, no characters,
    /// and the hyphen character TeX gives it.
    #[must_use]
    pub fn null() -> Self {
        Self {
            id: None,
            name: Box::from(&b"nullfont"[..]),
            params: vec![0; 7],
            hyphen_char: i32::from(b'-'),
            skew_char: -1,
            size: 0,
            metrics: None,
        }
    }
}

/// A glue specification: a width, and the stretch and shrink that a line
/// breaker may use.  TeX stores the two in scaled points plus an order, so
/// `5fil` is 5pt of stretch with order 1 (tex.web:9064).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Glue {
    pub width: i32,
    pub stretch: i32,
    pub stretch_order: u8,
    pub shrink: i32,
    pub shrink_order: u8,
}

/// How much the page builder has seen (`page_contents`, tex.web:19199).
///
/// The three values are ordered in the original so that `>= box_there`
/// asks whether a box has been contributed; `inserts_only` is the state a
/// page is in when its first contribution was an insertion.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum PageContents {
    /// `empty`: nothing has been contributed.
    #[default]
    Empty,
    /// `inserts_only`: only insertions have been contributed.
    InsertsOnly,
    /// `box_there`: a box or rule has been contributed.
    BoxThere,
}

impl PageContents {
    /// Whether nothing has been contributed yet.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        matches!(self, PageContents::Empty)
    }

    /// Whether a box or rule has been contributed.
    #[must_use]
    pub const fn is_box_there(self) -> bool {
        matches!(self, PageContents::BoxThere)
    }
}

/// The page builder's measurements (`page_so_far`, tex.web:986).
///
/// The eight quantities are \pagegoal, \pagetotal, the four stretches,
/// \pageshrink and \pagedepth, in that order.  While the page is empty the
/// goal reads max_dimen and everything else reads zero (tex.web:8497).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PageSoFar {
    /// `page_goal`: \vsize, frozen when the page started.
    pub goal: i32,
    /// `page_total`: the height of what has been contributed.
    pub total: i32,
    /// `page_depth`: the depth of the last box, clamped to \maxdepth.
    pub depth: i32,
    /// `page_stretch`, `page_filstretch`, `page_fillstretch` and
    /// `page_filllstretch`, by order of infinity.
    pub stretch: [i32; 4],
    /// `page_shrink`.
    pub shrink: i32,
    /// `page_contents`: how far the page has been built.
    pub contents: PageContents,
    /// `page_max_depth`: \maxdepth, frozen when the page started.
    pub max_depth: i32,
    /// `least_page_cost`: the cheapest break cost seen on this page.
    pub least_cost: i32,
    /// `best_page_break`: the index in the page list of that break.
    pub best_break: Option<usize>,
    /// `best_size`: `page_goal` at the cheapest break.  Insertions shrink
    /// the goal as they arrive, so the page is packed at the goal that was in
    /// force when the break was chosen (tex.web:19564).
    pub best_size: i32,
    /// `first_mark`: the first mark contributed to this page (tex.web:19212).
    pub first_mark: Option<Vec<Spanned>>,
    /// `bot_mark`: the last mark contributed to this page.
    pub bot_mark: Option<Vec<Spanned>>,
}

impl Default for PageSoFar {
    fn default() -> Self {
        Self {
            goal: MAX_DIMEN,
            total: 0,
            depth: 0,
            stretch: [0; 4],
            shrink: 0,
            contents: PageContents::Empty,
            max_depth: 0,
            least_cost: 1_073_741_823,
            best_break: None,
            best_size: 0,
            first_mark: None,
            bot_mark: None,
        }
    }
}

impl PageSoFar {
    /// One of the eight quantities, by the index `Primitive::page_dimen`
    /// gives it (tex.web:19258).
    #[must_use]
    pub fn value(&self, which: usize) -> i32 {
        if self.contents.is_empty() {
            return if which == 0 { MAX_DIMEN } else { 0 };
        }
        match which {
            0 => self.goal,
            1 => self.total,
            2 => self.stretch[0],
            3 => self.stretch[1],
            4 => self.stretch[2],
            5 => self.stretch[3],
            6 => self.shrink,
            _ => self.depth,
        }
    }

    /// Store one of the eight quantities, by the same index (alter_page_so_far,
    /// tex.web:23249).  The store is unconditional: page_so_far is not a
    /// parameter, so a group does not restore it and \global changes nothing.
    pub fn set(&mut self, which: usize, value: i32) {
        match which {
            0 => self.goal = value,
            1 => self.total = value,
            2 => self.stretch[0] = value,
            3 => self.stretch[1] = value,
            4 => self.stretch[2] = value,
            5 => self.stretch[3] = value,
            6 => self.shrink = value,
            _ => self.depth = value,
        }
    }
}

pub struct Eqtb {
    meanings: Vec<Meaning>,
    save: Vec<Save>,
    boundaries: Vec<usize>,
    macros: Vec<Macro>,
    counts: [i32; REGISTERS],
    dimens: [i32; REGISTERS],
    int_pars: [i32; INT_PARS],
    dimen_pars: [i32; DIMEN_PARS],
    glue_pars: [Glue; GLUE_PARS],
    toks_pars: Vec<Vec<Spanned>>,
    codes: [[i32; 256]; CODES],
    toks: Vec<Vec<Spanned>>,
    skips: Vec<Glue>,
    mu_skips: Vec<Glue>,
    fonts: Vec<Font>,
    /// The three math font tables (`math_font_base`, `tex.web:4745`).
    math_fonts: [[i32; MATH_FAMILIES]; 3],
    /// `interaction`: global, so the save stack never touches it.
    interaction: Interaction,
    /// `cur_font_loc`: the font a font identifier selects (`tex.web:22815`).
    cur_font: u16,
    /// The box registers (`box_base`, `tex.web:4782`).  A register is void
    /// when it holds nothing, which is how `\box0` empties it.
    boxes: Vec<Option<Node>>,
    /// The page builder's running totals.
    page: PageSoFar,
    /// `last_kern` (tex.web:19235): the width of the kern node that was
    /// appended last, or zero.  The interpreter keeps it up to date as nodes
    /// join the current list, which is what `\lastkern` reads
    /// (tex.web:8543).  It is not part of the format: `\dump` needs an empty
    /// list, so there is never a kern to remember.
    last_kern: i32,
}

/// The initial code tables (`tex.web:4838`): every character maps to itself,
/// digits are class 7 in family 0, letters are class 7 in family 1, space
/// factors are 1000 except for letters (999), and every delimiter is absent
/// except the null one.
fn initial_codes() -> [[i32; 256]; CODES] {
    let mut codes = [[0i32; 256]; CODES];
    for (k, _) in (0..256).enumerate() {
        codes[Code::Math.index()][k] = k as i32;
        codes[Code::SpaceFactor.index()][k] = 1000;
        codes[Code::Delimiter.index()][k] = -1;
    }
    // `var_code` is 0x7000: class 7, family 0, "use the current family".
    const VAR: i32 = 0x7000;
    for k in b'0'..=b'9' {
        codes[Code::Math.index()][usize::from(k)] = i32::from(k) + VAR;
    }
    for k in b'A'..=b'Z' {
        let lower = k + 32;
        for ch in [k, lower] {
            let i = usize::from(ch);
            codes[Code::Math.index()][i] = i32::from(ch) + VAR + 0x100;
            codes[Code::Lower.index()][i] = i32::from(lower);
            codes[Code::Upper.index()][i] = i32::from(k);
            codes[Code::SpaceFactor.index()][i] = 999;
        }
    }
    // The null delimiter, which error recovery uses.
    codes[Code::Delimiter.index()][usize::from(b'.')] = 0;
    codes
}

impl Default for Eqtb {
    fn default() -> Self {
        Self::new()
    }
}

impl Eqtb {
    #[must_use]
    pub fn new() -> Self {
        let mut int_pars = [0i32; INT_PARS];
        for &p in IntPar::ALL {
            int_pars[p.index()] = p.initial();
        }
        let mut dimen_pars = [0i32; DIMEN_PARS];
        for &p in DimenPar::ALL {
            dimen_pars[p.index()] = p.initial();
        }
        let mut glue_pars = [Glue::default(); GLUE_PARS];
        for &p in GluePar::ALL {
            glue_pars[p.index()] = p.initial();
        }
        Self {
            meanings: Vec::new(),
            save: Vec::new(),
            boundaries: Vec::new(),
            macros: Vec::new(),
            counts: [0; REGISTERS],
            dimens: [0; REGISTERS],
            int_pars,
            dimen_pars,
            glue_pars,
            toks_pars: vec![Vec::new(); TOKS_PARS],
            last_kern: 0,
            codes: initial_codes(),
            // 256 token registers, all undefined: an undefined list and an
            // empty one read the same, which is why one Vec is enough.
            toks: vec![Vec::new(); REGISTERS],
            skips: vec![Glue::default(); REGISTERS],
            mu_skips: vec![Glue::default(); REGISTERS],
            // Font 0 is the null font, which exists before any \font runs.
            fonts: vec![Font::null()],
            // Every math slot starts as the null font (tex.web:4833).
            math_fonts: [[0; MATH_FAMILIES]; 3],
            interaction: Interaction::ErrorStop,
            // cur_font:=null_font (tex.web:4832).
            cur_font: 0,
            // Every box register starts void (tex.web:4831).
            boxes: vec![None; REGISTERS],
            page: PageSoFar::default(),
        }
    }

    /// The meaning of `cs`, or `Undefined` if the slot has never been written.
    #[must_use]
    pub fn get(&self, cs: Cs) -> Meaning {
        self.meanings
            .get(cs.index() as usize)
            .copied()
            .unwrap_or(Meaning::Undefined)
    }

    /// Assign a meaning.  A local assignment saves the old value, which is what
    /// `\endgroup` restores.
    pub fn set(&mut self, cs: Cs, meaning: Meaning, global: bool) {
        let slot = cs.index() as usize;
        if slot >= self.meanings.len() {
            self.meanings.resize(slot + 1, Meaning::Undefined);
        }
        if !global {
            self.save.push(Save::Meaning(cs, self.meanings[slot]));
        }
        self.meanings[slot] = meaning;
    }

    /// Record a `\catcode` assignment.  The caller writes the table; this only
    /// remembers the old value so that `end_group` can put it back.
    pub fn assign_catcode(&mut self, ch: u8, old: Catcode, global: bool) {
        if !global {
            self.save.push(Save::Catcode(ch, old));
        }
    }

    /// Record an `\endlinechar` assignment.
    pub fn assign_endlinechar(&mut self, old: Option<u8>, global: bool) {
        if !global {
            self.save.push(Save::Endlinechar(old));
        }
    }

    /// The value of an integer register.
    ///
    /// # Panics
    ///
    /// Only if `i` is out of range, which `register_index` prevents.
    #[must_use]
    pub fn count(&self, i: u16) -> i32 {
        self.counts[usize::from(i)]
    }

    /// The value of a dimension register, in scaled points.
    ///
    /// # Panics
    ///
    /// Only if `i` is out of range, which `register_index` prevents.
    #[must_use]
    pub fn dimen(&self, i: u16) -> i32 {
        self.dimens[usize::from(i)]
    }

    /// Assign an integer register, saving the old value unless the assignment
    /// is global.
    pub fn set_count(&mut self, i: u16, value: i32, global: bool) {
        let slot = usize::from(i);
        if !global {
            self.save.push(Save::Count(i, self.counts[slot]));
        }
        self.counts[slot] = value;
    }

    /// Assign a dimension register, in scaled points.
    pub fn set_dimen(&mut self, i: u16, value: i32, global: bool) {
        let slot = usize::from(i);
        if !global {
            self.save.push(Save::Dimen(i, self.dimens[slot]));
        }
        self.dimens[slot] = value;
    }

    /// The contents of a token register, as a token list.
    ///
    /// # Panics
    ///
    /// Only if `i` is out of range, which `scan_register` prevents.
    #[must_use]
    pub fn toks(&self, i: u16) -> &[Spanned] {
        &self.toks[usize::from(i)]
    }

    /// Assign a token register, saving the old list unless the assignment is
    /// global.
    pub fn set_toks(&mut self, i: u16, value: Vec<Spanned>, global: bool) {
        let slot = usize::from(i);
        if !global {
            self.save
                .push(Save::Toks(i, std::mem::take(&mut self.toks[slot])));
        }
        self.toks[slot] = value;
    }

    /// The value of a glue register.
    ///
    /// # Panics
    ///
    /// Only if `i` is out of range, which `scan_register` prevents.
    #[must_use]
    pub fn skip(&self, i: u16) -> Glue {
        self.skips[usize::from(i)]
    }

    /// Assign a glue register, saving the old value unless the assignment is
    /// global.
    pub fn set_skip(&mut self, i: u16, value: Glue, global: bool) {
        let slot = usize::from(i);
        if !global {
            self.save.push(Save::Skip(i, self.skips[slot]));
        }
        self.skips[slot] = value;
    }

    /// The box in a box register, or `None` when the register is void.
    ///
    /// # Panics
    ///
    /// Only if `i` is out of range, which `scan_register` prevents.
    #[must_use]
    pub fn box_register(&self, i: u16) -> Option<&Node> {
        self.boxes[usize::from(i)].as_ref()
    }

    /// Store a box in a box register, saving the old contents unless the
    /// assignment is global.
    pub fn set_box_register(&mut self, i: u16, value: Option<Node>, global: bool) {
        let slot = usize::from(i);
        if !global {
            self.save.push(Save::Box(i, self.boxes[slot].clone()));
        }
        self.boxes[slot] = value;
    }

    /// Empty a box register without saving it: `\box` takes the box "at the
    /// same level" (tex.web:20945), so a group does not put it back.
    pub fn take_box_register(&mut self, i: u16) -> Option<Node> {
        self.boxes[usize::from(i)].take()
    }

    /// The value of an integer parameter.
    ///
    /// # Panics
    ///
    /// Only if the slot arithmetic is wrong, which `index` prevents.
    #[must_use]
    pub fn int_par(&self, p: IntPar) -> i32 {
        self.int_pars[p.index()]
    }

    /// Assign an integer parameter.  Unlike a font parameter this *is* on the
    /// save stack, because TeX keeps it in the eqtb's `int_par` region.
    pub fn set_int_par(&mut self, p: IntPar, value: i32, global: bool) {
        let slot = p.index();
        if !global {
            self.save.push(Save::IntPar(p, self.int_pars[slot]));
        }
        self.int_pars[slot] = value;
    }

    /// The value of a dimension parameter, in scaled points.
    ///
    /// # Panics
    ///
    /// Only if the slot arithmetic is wrong, which `index` prevents.
    #[must_use]
    pub fn dimen_par(&self, p: DimenPar) -> i32 {
        self.dimen_pars[p.index()]
    }

    /// Assign a dimension parameter.
    pub fn set_dimen_par(&mut self, p: DimenPar, value: i32, global: bool) {
        let slot = p.index();
        if !global {
            self.save.push(Save::DimenPar(p, self.dimen_pars[slot]));
        }
        self.dimen_pars[slot] = value;
    }

    /// The value of a muglue register.
    ///
    /// # Panics
    ///
    /// Only if `i` is out of range, which `scan_register` prevents.
    #[must_use]
    pub fn mu_skip(&self, i: u16) -> Glue {
        self.mu_skips[usize::from(i)]
    }

    /// Assign a muglue register.
    pub fn set_mu_skip(&mut self, i: u16, value: Glue, global: bool) {
        let slot = usize::from(i);
        if !global {
            self.save.push(Save::MuSkip(i, self.mu_skips[slot]));
        }
        self.mu_skips[slot] = value;
    }

    /// The value of a glue parameter.
    ///
    /// # Panics
    ///
    /// Only if the slot arithmetic is wrong, which `index` prevents.
    #[must_use]
    pub fn glue_par(&self, p: GluePar) -> Glue {
        self.glue_pars[p.index()]
    }

    /// The page builder's running totals.
    #[must_use]
    pub fn page(&self) -> &PageSoFar {
        &self.page
    }

    /// The page builder's running totals, for a contribution to update.
    pub fn page_mut(&mut self) -> &mut PageSoFar {
        &mut self.page
    }

    /// The width of the kern node appended last (`\lastkern`).
    pub fn last_kern(&self) -> i32 {
        self.last_kern
    }

    /// Remember the tail kern, or forget it when something else is appended.
    pub fn set_last_kern(&mut self, value: i32) {
        self.last_kern = value;
    }

    /// Assign a glue parameter.
    pub fn set_glue_par(&mut self, p: GluePar, value: Glue, global: bool) {
        let slot = p.index();
        if !global {
            self.save.push(Save::GluePar(p, self.glue_pars[slot]));
        }
        self.glue_pars[slot] = value;
    }

    /// The contents of a token parameter, as a token list.  An unassigned
    /// parameter is empty.
    ///
    /// # Panics
    ///
    /// Only if the slot arithmetic is wrong, which `index` prevents.
    #[must_use]
    pub fn toks_par(&self, p: ToksPar) -> &[Spanned] {
        &self.toks_pars[p.index()]
    }

    /// Assign a token parameter.
    pub fn set_toks_par(&mut self, p: ToksPar, value: Vec<Spanned>, global: bool) {
        let slot = p.index();
        if !global {
            self.save
                .push(Save::ToksPar(p, std::mem::take(&mut self.toks_pars[slot])));
        }
        self.toks_pars[slot] = value;
    }

    /// A character code from one of the five tables.
    ///
    /// # Panics
    ///
    /// Never: the index is a `u8`.
    #[must_use]
    pub fn code(&self, kind: Code, ch: u8) -> i32 {
        self.codes[kind.index()][usize::from(ch)]
    }

    /// Assign a character code.  The save stack restores it, so a group undoes
    /// it, as with every other eqtb assignment.
    pub fn set_code(&mut self, kind: Code, ch: u8, value: i32, global: bool) {
        let slot = kind.index();
        if !global {
            self.save
                .push(Save::Code(kind, ch, self.codes[slot][usize::from(ch)]));
        }
        self.codes[slot][usize::from(ch)] = value;
    }

    /// Open a group: everything assigned from now on is undone by `end_group`.
    pub fn begin_group(&mut self) {
        self.boundaries.push(self.save.len());
    }

    /// Close a group.  Returns the restorations the caller must apply, or
    /// `None` if no group was open.
    pub fn end_group(&mut self) -> Option<Vec<Undo>> {
        let boundary = self.boundaries.pop()?;
        let mut undos = Vec::new();
        while self.save.len() > boundary {
            match self.save.pop().expect("length checked") {
                Save::Meaning(cs, old) => {
                    let slot = cs.index() as usize;
                    if slot < self.meanings.len() {
                        self.meanings[slot] = old;
                    }
                }
                Save::Catcode(ch, old) => undos.push(Undo::Catcode(ch, old)),
                Save::Endlinechar(old) => undos.push(Undo::Endlinechar(old)),
                Save::Count(i, old) => self.counts[usize::from(i)] = old,
                Save::Dimen(i, old) => self.dimens[usize::from(i)] = old,
                Save::IntPar(p, old) => self.int_pars[p.index()] = old,
                Save::Code(kind, ch, old) => self.codes[kind.index()][usize::from(ch)] = old,
                Save::Toks(i, old) => self.toks[usize::from(i)] = old,
                Save::Skip(i, old) => self.skips[usize::from(i)] = old,
                Save::MuSkip(i, old) => self.mu_skips[usize::from(i)] = old,
                Save::DimenPar(p, old) => self.dimen_pars[p.index()] = old,
                Save::GluePar(p, old) => self.glue_pars[p.index()] = old,
                Save::ToksPar(p, old) => self.toks_pars[p.index()] = old,
                Save::MathFont(size, family, old) => {
                    self.math_fonts[size.index()][usize::from(family)] = old;
                }
                Save::CurFont(old) => self.cur_font = old,
                Save::Box(i, old) => self.boxes[usize::from(i)] = old,
            }
        }
        Some(undos)
    }

    /// How many groups are open.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.boundaries.len()
    }

    /// How many assignments are pending restoration.
    #[must_use]
    pub fn save_depth(&self) -> usize {
        self.save.len()
    }

    /// A font by number.  Font 0 is always the null font.
    ///
    /// # Panics
    ///
    /// Only if `id` did not come from this table.
    #[must_use]
    pub fn font(&self, id: u16) -> &Font {
        &self.fonts[usize::from(id)]
    }

    pub fn font_mut(&mut self, id: u16) -> &mut Font {
        &mut self.fonts[usize::from(id)]
    }

    /// How many fonts exist, including the null font.
    #[must_use]
    pub fn font_count(&self) -> usize {
        self.fonts.len()
    }

    /// The font loaded from `name` at `size`, if there is one.
    ///
    /// The comparison is on the file name and the size, never on the
    /// identifier: `\font\rip=trip` after `\font\trip=trip` finds the
    /// first record and renames it (tex.web:23408).
    #[must_use]
    pub fn font_loaded(&self, name: &[u8], size: i32) -> Option<u16> {
        self.fonts
            .iter()
            .position(|font| font.size == size && &*font.name == name)
            .and_then(|i| u16::try_from(i).ok())
    }

    /// Add a font and return its number.
    pub fn add_font(&mut self, font: Font) -> u16 {
        let id = u16::try_from(self.fonts.len()).expect("font table overflow");
        self.fonts.push(font);
        id
    }

    /// The font in one slot of the math font tables.  Font 0 is the null
    /// font, so an untouched slot reads as the null font.
    #[must_use]
    pub fn math_font(&self, size: MathSize, family: u8) -> u16 {
        self.math_fonts[size.index()][usize::from(family)] as u16
    }

    /// Assign a math font slot.  Like every eqtb entry, a group restores it.
    pub fn set_math_font(&mut self, size: MathSize, family: u8, font: u16, global: bool) {
        let old = self.math_fonts[size.index()][usize::from(family)];
        if !global {
            self.save.push(Save::MathFont(size, family, old));
        }
        self.math_fonts[size.index()][usize::from(family)] = i32::from(font);
    }

    /// The font a font identifier selects.  Font 0 is the null font, so before
    /// any selection this is the null font.
    #[must_use]
    pub fn cur_font(&self) -> u16 {
        self.cur_font
    }

    /// Select a font.  `set_font` goes through `define`, so a group restores
    /// the previous one (`tex.web:22815`).
    pub fn set_cur_font(&mut self, font: u16) {
        self.save.push(Save::CurFont(self.cur_font));
        self.cur_font = font;
    }

    /// The current interaction mode.
    #[must_use]
    pub fn interaction(&self) -> Interaction {
        self.interaction
    }

    /// Set the interaction mode.  It is a program variable, not an eqtb entry,
    /// so it is not saved: a group does not restore it (`tex.web:23452`).
    pub fn set_interaction(&mut self, mode: Interaction) {
        self.interaction = mode;
    }

    /// The macro arena, in definition order.
    #[must_use]
    pub fn macros(&self) -> &[Macro] {
        &self.macros
    }

    /// How many macros have been defined.  Definitions are never collected:
    /// that is what a fixed-point iteration needs to stay cheap.
    #[must_use]
    pub fn macro_count(&self) -> usize {
        self.macros.len()
    }

    pub fn add_macro(&mut self, m: Macro) -> MacroId {
        let id = MacroId(u32::try_from(self.macros.len()).expect("macro arena overflow"));
        self.macros.push(m);
        id
    }

    /// # Panics
    ///
    /// Only if `id` did not come from this table.
    #[must_use]
    pub fn macro_(&self, id: MacroId) -> &Macro {
        &self.macros[id.0 as usize]
    }
}

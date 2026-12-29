//! Errors are values.
//!
//! Spec §7.4: a bad document produces diagnostics, not a crash, and the two
//! error modes differ in what the *driver* does with them, not in what the
//! engine reports.  The expander therefore appends to a log and carries on, in
//! the way TeX's `error` routine does; `--strict` is a driver policy.

use prelum_box::Scaled;
use prelum_input::{SourceSpan, Token, MEM_MAX};

/// What went wrong.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DiagnosticKind {
    /// `Paragraph ended before \x was complete` — a `\par` inside the
    /// argument of a macro that is not `\long`.
    ParagraphEnded {
        /// The macro being scanned, as `sprint_cs` prints it.
        name: String,
        /// The argument scanned so far, for TeX's `Runaway argument?`
        /// display; empty when there is nothing to show.
        runaway: String,
    },
    /// `#` not followed by `1`..`9` where a parameter was expected, or
    /// parameters out of order.
    IllegalParameter { name: String },
    ParametersNotConsecutive,
    TooManyParameters,
    /// A definition or group ended at end of input.
    MissingBrace,
    /// A token list was expected and the next token was not `{`.
    MissingLeftBrace,
    /// `\csname` ran to the end of the input without `\endcsname`.
    MissingEndCsname,
    /// A token that cannot be a control-sequence name where one is required.
    NotACommand,
    /// A closing brace with nothing to close.
    /// A `}` with nothing of its kind to close.  `forgotten` is what TeX
    /// says the writer may have forgotten, empty for a plain brace group
    /// (`extra_right_brace`, tex.web:20737).
    ExtraBrace { forgotten: &'static str },
    /// `Argument of \cs has an extra }` while a macro's parameter is being
    /// scanned (`macro_call`, tex.web:8066).
    ArgumentExtraBrace { name: String },
    /// `Text line contains an invalid character` (tex.web:7318): a character
    /// whose catcode is 15 reached the scanner.
    InvalidCharacter,
    /// `\endgroup` with no `\begingroup` open.
    ExtraEndgroup,
    TooManyRightBraces,
    /// `\setbox` while another prefixed command is being executed, which is
    /// what `do_assignments` does (tex.web:23190).
    ImproperSetbox,
    /// A token that cannot be used at the bottom level, where `off_save` has
    /// no group to insert a match for: "Extra <command>"
    /// (tex.web:20698).  The payload is `print_cmd_chr`'s name for it.
    ExtraToken { what: String },
    /// A `$` inserted to close the formula level (`off_save`, tex.web:20685).
    MissingMathShiftInserted,
    /// A `$` inside a `\left` group: TeX inserts `\right.` and reads the
    /// `$` again (`off_save`, tex.web:20687).
    MissingRightInserted,
    /// A `$` inside a `\begingroup`: TeX inserts `\endgroup` and reads the
    /// `$` again (`off_save`, tex.web:20681).
    MissingEndgroupInserted,
    /// A `$` inside a subformula: TeX inserts the `}` the formula was
    /// missing (`off_save`, tex.web:20960).
    MissingRightBrace,
    /// A `}` closing an alignment group: TeX inserts `\cr` before it
    /// (tex.web:21655).
    MissingCrInserted,
    /// A `$` with no group left to close: `off_save` at the bottom level
    /// drops the token instead of inserting one (tex.web:20661).
    ExtraMathShift,
    /// e-TeX's `\middle` with no `\left` to sit in (etex.ch:2637).
    ExtraMiddle,
    /// "Limit controls must follow a math operator": `\limits` or
    /// `\nolimits` whose last noad is not an operator (tex.web:22028).
    LimitSwitch,
    /// "Ambiguous; you need another { and }": a second `\over` or `\above`
    /// in one list, whose meaning depends on the grouping (tex.web:22289).
    AmbiguousFraction,
    /// "Extra \right": a `\right` with no `\left` in sight (tex.web:22391).
    ExtraRight,
    /// "Missing delimiter (. inserted)": `\left`, `\right`, `\overwithdelims`
    /// and friends want a delimiter and got something else.  TeX reads the
    /// token again after saying so (tex.web:22058).
    MissingDelimiter,
    /// "Extra \endcsname" (tex.web:7873): `\endcsname` outside a name.
    ExtraEndcsname,
    /// The delimiter of a delimited parameter did not appear.
    DelimiterNotFound {
        /// The macro being matched, as `sprint_cs` prints it.
        name: String,
    },
    /// `\primitive`/`\pdfprimitive` was followed by a control sequence
    /// with no primitive meaning (LuaTeX's "Missing primitive name").
    MissingPrimitiveName,
    /// An `\outer` macro turned up while a scanner was reading an argument,
    /// a definition, a token list or skipped conditional text; suppressed
    /// by `\suppressoutererror`.
    ForbiddenControlSequence { what: &'static str, name: String },
    /// `\expandafter` at the end of the input.
    MissingToken,
    /// `\vsplit<n>` without the keyword `to` (tex.web:20997).
    MissingTo,
    /// `\vsplit` on a box that is not a `\vbox` (tex.web:19073).
    VsplitNeedsVbox,
    /// `\lastbox` on an empty page (tex.web:20970): TeX's "Sorry...I
    /// usually can't take things from the current page".
    LastboxFromPage,
    /// `\leaders` not followed by the skip that says how much room it
    /// fills (tex.web:20925).
    LeadersNeedGlue,
    /// A token inside `\csname` that is not a character.
    NotACharacter(Token),
    /// More than a million expansions for one token: a macro that reproduces
    /// itself.  TeX runs out of memory instead of reporting; this is a guard,
    /// not a behaviour to match.
    ExpansionLimit,
    /// A number was required and the next token was not one.
    MissingNumber,
    /// `\else` or `\fi` with no conditional open, or a conditional that
    /// ran to the end of the input.
    UnbalancedConditional,
    /// `\fi`, `\else` or `\or` with no conditional to close (tex.web:9902).
    ExtraConditionalDelimiter { delimiter: &'static str },
    /// A file ended while its tokens were being skipped for a conditional
    /// (`check_outer_validity`, tex.web:7157).
    IncompleteConditional { name: String, line: u32 },
    /// A file ended while a definition body was being scanned
    /// (`check_outer_validity`, tex.web:7186).
    FileEndedScanningDefinition { name: String, runaway: String },
    /// `\unless` before a token that is not a conditional (etex.ch:4745).
    UnlessNotConditional,
    /// `\errmessage`: the document's own error text, already expanded.
    ErrorMessage(String),
    /// `\catcode` outside 0..=15.
    InvalidCatcode(i32),
    /// A register number outside 0..=255.
    BadRegisterCode(i32),
    /// A character code outside 0..=255.
    BadCharacterCode(i32),
    /// A dimension larger than about 19 feet, or one that overflowed.
    DimensionTooLarge,
    /// A dimension with a unit this engine does not know.
    IllegalUnit,
    /// The same complaint while scanning math units: "(mu inserted)"
    /// (tex.web:8973).
    IllegalMuUnit,
    /// A `fil` with more than three `l`s: TeX clamps it to `filll`.
    IllegalUnitFilll,
    /// A mu value and a pt value were mixed: "Incompatible glue units", and
    /// TeX assumes 1mu = 1pt.
    IncompatibleGlueUnits,
    /// A register command whose register is not a register: "You can't use
    /// `\relax' after \advance".
    CantUseAfter { what: String, command: &'static str },
    /// "cannot \read from terminal in nonstop modes": a \read of a number
    /// that is not a stream, which needs a keyboard this engine does not have
    /// (tex.web:9520).
    CannotReadFromTerminal,
    /// "Invalid \catcode table": `\catcodetable` named a table that no
    /// `\initcatcodetable` or `\savecatcodetable` created
    /// (`maincontrol.c:3520`).
    InvalidCatcodeTable,
    /// LuaTeX's `\directlua` with no interpreter behind it: the build
    /// has no `lua` feature, or runs where a C library cannot be linked.
    LuaUnavailable,
    /// A `\directlua` chunk that raised.  The message is Lua's own, with
    /// the chunk's name and the line it failed on.
    LuaError { message: String },
    /// "TeX capacity exceeded, sorry [main memory size=...]": `mem_max`
    /// (tex.web:390).  A `\def` or `\edef` whose body never closes, or a
    /// macro that expands to itself, would otherwise grow until the host's
    /// memory ran out; TeX stops at a fixed word count instead, and so does
    /// this.
    CapacityExceeded,
    /// "Missing ) inserted for expression": a parenthesized expression met
    /// something that is not `)` (etex.ch:5078).
    MissingRightParen,
    /// "Arithmetic overflow": a multiply or a divide whose result does not
    /// fit in 32 bits, or a division by zero.  The register keeps its value.
    ArithmeticOverflow,
    /// `\fontdimen` at zero or beyond a font's parameter count.
    FontDimenOutOfRange { name: String, params: usize },
    /// A font identifier was required and the next token was not one.
    MissingFontIdentifier,
    /// `\font` could not load the metric file: "not loadable: Metric (TFM)
    /// file not found" or "... Bad metric (TFM) file".
    FontNotLoadable {
        /// The control sequence `\font` was defining, without its escape.
        target: String,
        /// The file name it was given.
        name: String,
        /// Whether the file was found but could not be parsed.
        found: bool,
        /// ` at 12.0pt` or ` scaled 500`, empty when the design size was
        /// used: TeX names the size it failed to load (tex.web:10948).
        size: String,
        /// `\escapechar`, so a negative one drops the backslash from the
        /// name, as `print_cs` does.
        escape: Option<char>,
    },
    /// `\font` was given no file name at all.
    MissingFileName,
    /// "Missing # inserted in alignment preamble": a column's template has
    /// no `#` (tex.web:15468).
    MissingSharpInPreamble,
    /// "Only one # is allowed per tab": the part after `#` has another
    /// (tex.web:15488).
    OnlyOneSharp,
    /// "Extra alignment tab has been changed to \cr" (tex.web:15618).
    ExtraAlignmentTab,
    /// "Misplaced \cr", "Misplaced \span", "Misplaced \omit" or
    /// "Misplaced \noalign": an alignment command with no alignment to act
    /// on (tex.web:21604).
    MisplacedAlignCommand { command: &'static str },
    /// LuaTeX's obsolete `\mathoption` command.
    ObsoleteMathOption,
    /// "Misplaced alignment tab character &": a tab mark with no alignment
    /// open (tex.web:21600).
    MisplacedAlignmentTab,
    /// "You can't use `\\eqno' outside a display formula": `\eqno` and
    /// `\leqno` number a display line, and only there (tex.web:21730).
    MisplacedEqNo,
    /// "Improper \\halign inside $$'s": a display formula that holds more
    /// than the alignment (tex.web:15350).  The formula is deleted and the
    /// alignment takes the display.
    ImproperHalignInDisplay,
    /// "Improper \\beginL" and its three relatives: a text direction
    /// directive used while `\TeXXeTstate` is not positive
    /// (etex.ch:3873-3882).  The payload is the directive's name.
    ImproperDirection(&'static str),
    /// "Missing $$ inserted": an alignment in a display ends the display, and
    /// the token after it is not a `$` (tex.web:22637).
    MissingDoubleDollar,
    /// "Display math should end with $$": a `$$` formula closed with a single
    /// `$`, which TeX reads as the first of the pair it wanted
    /// (tex.web:22473).
    DisplayMathNotClosed,
    /// "Improper `at' size (%Dpt), replaced by 10pt": the size a `\font`
    /// was given is not positive.
    ImproperAtSize(Scaled),
    /// "Illegal magnification has been changed to 1000".
    IllegalMagnification,
    /// "Incompatible magnification (1999);\n the previous value will be
    /// retained (2000)." (`prepare_mag`, tex.web:6133).
    IncompatibleMagnification { value: i32, retained: i32 },
    /// `\the` (or `\showthe`) was followed by something that is not an
    /// internal quantity.
    /// A backtick followed by a control sequence that is not a single
    /// character: TeX uses `0` and puts the token back (tex.web:8746).
    ImproperAlphabeticConstant,
    /// `\the` followed by something that is not an internal quantity; the
    /// payload is `print_cmd_chr`'s name for it (tex.web:8597).
    CantUseAfterThe { what: String },
    /// "You can't use `\eqno' in horizontal mode": a command that exists in
    /// one mode only, met in another (`you_cant`, tex.web:20436).  The mode is
    /// the one in force, so the message changes with it.
    CantUseInMode { command: &'static str, mode: crate::interp::Mode },
    /// "You can't use `macro parameter character #' in horizontal mode":
    /// `you_cant` for a character token with no meaning in the current mode.
    CantUseTokenInMode { what: String, mode: crate::interp::Mode },
    /// "You can't use `\inputlineno' in vertical mode": a `last_item` used
    /// as a command, which cannot be assigned.  Every command is in vertical
    /// mode here, because there is no paragraph builder yet, and this is the
    /// message TeX gives at top level.
    CantUseInVerticalMode { name: &'static str },
    /// "You can't use `\\spacefactor' in math mode": a `set_aux` value read
    /// or written outside a horizontal list (tex.web:8465).
    ImproperSpacefactor,
    /// "Improper \\prevdepth": `\prevdepth` read outside a vertical list
    /// (tex.web:8465).  TeX forgets it and uses zero.
    ImproperPrevdepth,
    /// "Bad space factor (n)": `\\spacefactor` takes 1 to 32767
    /// (tex.web:23227).
    BadSpaceFactor(i32),
    /// "You can't use `\\spacefactor' in math mode": a `set_aux` value
    /// written outside a horizontal list (tex.web:23207).
    CantUseInMathMode { name: &'static str },
    /// "You can't use `\\vskip' in horizontal mode": a vertical item in a
    /// horizontal list, or the reverse.
    CantUseInHorizontalMode { name: &'static str },
    /// "You can't use `\\vskip' in restricted horizontal mode": the same,
    /// inside an `\\hbox`, which `print_mode` names separately.
    CantUseInRestrictedHorizontalMode { name: &'static str },
    /// "You can't use `\\unvbox' in internal vertical mode": a horizontal
    /// item in a `\\vbox`.
    CantUseInInternalVerticalMode { name: &'static str },
    /// "A <box> was supposed to be here": `\\setbox0=` or `\\box` was
    /// followed by something that is not a box.
    BoxExpected,
    /// "Incompatible list can't be unboxed": an `\\hbox` unboxed into a
    /// vertical list, or a `\\vbox` into a horizontal one (tex.web:21341).
    IncompatibleList,
    /// "You can't dump inside a group": `\\dump` with the save stack
    /// non-empty (tex.web:23821).
    CantDumpInGroup,
    /// "Improper discretionary list": a discretionary sublist held something
    /// that is not a box, rule, kern, character or ligature, so TeX deleted
    /// the list from that node on (tex.web:21465).
    ImproperDiscretionaryList,
    /// "Illegal math \discretionary": the third part of a discretionary is
    /// not empty and the list is a formula's (tex.web:21442).  TeX deletes
    /// that part.
    IllegalMathDiscretionary,
    /// "Output loop---N consecutive dead cycles": the output routine ran and
    /// shipped nothing, too many times in a row (tex.web:1014).
    OutputLoop {
        /// How many cycles in a row shipped nothing.
        cycles: u32,
    },
    /// `\box255` was not void when the page was about to be put into it;
    /// TeX discards the box (tex.web:19772).
    Box255NotVoid,
    /// The output routine left `\box255` non-void; TeX discards it
    /// (tex.web:19966).
    OutputRoutineDidNotUseAll,
    /// `\input` could not open a file.
    FileNotFound { name: String },
    /// `\insert255`: box 255 is the page, so TeX changes it to `\insert0`
    /// (tex.web:21195).
    Insert255,
    /// An insertion found an `\hbox` in its box register; TeX discards it
    /// and reports only the first line, the rest being help text
    /// (tex.web:19398).
    InsertionNotVbox,
    /// The correction glue `\skip<n>` of an insertion has infinite shrink
    /// order, which would make the page's shrink unbounded; TeX makes it
    /// finite and complains (tex.web:19643).
    InfiniteGlueShrinkage { class: u8 },
    /// `\vsplit` met infinitely shrinkable glue (tex.web:19020).
    InfiniteGlueShrinkageInSplit,
    /// A formula was dropped because the fonts math needs are not there:
    /// family 2 must have `total_mathsy_params` (22) `\fontdimen` values
    /// and family 3 `total_mathex_params` (13), in all three sizes
    /// (tex.web:22435, 22445).  `extension` tells which of the two it was.
    MathFormulaDeleted { extension: bool },
    /// A paragraph's glue has infinite shrink order, which would let any
    /// line fit; TeX makes it finite and complains once per paragraph
    /// (tex.web:16281).
    InfiniteShrinkageInParagraph,
    /// `\openout` on a stream that is already a file.
    StreamAlreadyOpen { number: i32 },
    /// `\interactionmode` with a value outside 0 to 3 (pdftex.web:37753).
    /// The mode keeps the value it had.
    BadInteractionMode(i32),
    /// `\leftmarginkern`/`\rightmarginkern` on a void register or a
    /// non-hbox (pdftex web, `left_margin_kern_code`).  pdfTeX continues
    /// A pdfTeX backend primitive rejected its arguments or state.
    PdfBackend {
        primitive: &'static str,
        message: String,
    },
    /// XeTeX's `\XeTeXpicfile`/`\XeTeXpdffile` could not read the picture
    /// (`xetex.web:30725`).  The message and help are XeTeX's, not pdfTeX's.
    XeTeXImageError { name: String },
    /// `\XeTeXglyph` was given a glyph number outside 0..=65535
    /// (xetex.web:30536).
    BadGlyphNumber(i32),
    /// `\XeTeXglyph` was used with a font that is not a native OpenType
    /// font (`not_native_font_error`, xetex.web:31152).
    XeTeXNotNativeFont { name: String },
    /// without inserting the value.
    PdfMarginKern,
    /// The host could not write a file a stream closed.
    WriteFailed { name: String },
    /// `fetch`'s complaint about an atom whose family has no font at the
    /// size it is set in (tex.web:14235): "\(\scriptfont 0 is undefined
    /// (character ?)".
    UndefinedFamily {
        /// Which of the three tables the family was looked up in.
        size: prelum_math::Size,
        /// The family, 0..=15.
        family: u8,
        /// The character that needed it.
        ch: u8,
    },
    /// "Missing character: There is no v in font trip!": a character the
    /// font has no metrics for (`char_warning`, tex.web:11299).  TeX prints
    /// it only when `\tracinglostchars` is positive.
    MissingCharacter {
        /// The character the font lacks.
        ch: u32,
        /// The font's file name, as `\font` was given it.
        font: String,
        /// XeTeX's `("HEX)` or `(U+....)` annotation; empty under pdfTeX.
        suffix: String,
    },
    /// "Bad \patterns": a token that is neither a letter nor a digit
    /// (tex.web:18773).
    BadPatterns,
    /// "Nonletter": a pattern character whose \lccode is zero.
    Nonletter,
    /// "Duplicate pattern": the same pattern entered twice; the new values
    /// are stored anyway (tex.web:18817).
    DuplicatePattern,
    /// "Improper \hyphenation will be flushed": a token that cannot be part
    /// of an exception.
    ImproperHyphenation,
    /// "Not a letter": an exception character whose \lccode is zero.
    NotALetter,
    /// "Undefined control sequence": a name with no meaning, reported by an
    /// expansion and then skipped (tex.web:7723).  TeX follows the complaint
    /// with the offending name in its context display; the name is carried
    /// here so a caller can print it, but it stays out of the message itself,
    /// which is what `trip.log` compares.
    UndefinedControlSequence {
        /// The name, without the escape character.
        name: String,
    },
    /// A number larger than TeX can hold: it is replaced by 2147483647.
    NumberTooBig,
    /// \mathchardef outside 0..=0x7FFF: TeX uses 0 instead.
    BadMathChar(i32),
    /// A Unicode math code that does not fit the fifteen-bit \mathcode: XeTeX
    /// reports it and reads zero (xetex.web:9841).
    ExtendedMathchar,
    /// A delimiter code that names a wide delimiter, read through \delcode:
    /// XeTeX reports it and reads zero (xetex.web:9851).
    ExtendedDelimiter,
    /// Using \Umathcode where a number is read: only \Umathcodenum is a
    /// number (xetex.web:9789).
    UmathcodeNotANumber,
    /// Using \Udelcode where a number is read (xetex.web:9798).
    UdelcodeNotANumber,
    /// `\accent` used in a formula: TeX asks for `\mathaccent` and carries on
    /// as if it had been written (tex.web:22105).
    AccentInMath,
    /// A number outside the range a restricted scanner allows: "Bad number
    /// (16)".  TeX uses 0 instead.
    BadNumber(i32),
    /// A mark class outside 0 to 32767 (etex.ch:2632): "Bad mark (n)".  TeX
    /// uses class 0 instead.
    BadMark(i32),
    /// `\lccode`, `\uccode`, `\sfcode`, `\mathcode` or `\delcode` outside
    /// its table's range; TeX uses 0 instead.
    InvalidCode {
        value: i32,
        max: i32,
        /// Whether the value must be non-negative.  All but \delcode must be.
        nonnegative: bool,
    },
}

/// A diagnostic and where it happened.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    pub span: SourceSpan,
    /// The `show_context` entries captured when the expander raised it.
    /// Scanners run inside a command, and the transcript is written after,
    /// so the input stack has usually moved on by the time the interpreter
    /// prints the error.
    pub context: Option<Vec<crate::expand::ContextEntry>>,
    /// Order among the expander's notices, so a diagnostic raised before a
    /// file closes prints before the `)` or `Warning:` line the close emits.
    pub seq: u64,
}

impl std::fmt::Display for DiagnosticKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ParagraphEnded { name, .. } => {
                write!(f, "Paragraph ended before {name} was complete")
            }
            Self::ParametersNotConsecutive => {
                write!(f, "Parameters must be numbered consecutively")
            }
            Self::TooManyParameters => write!(f, "You already have nine parameters"),
            Self::IllegalParameter { name } => {
                write!(f, "Illegal parameter number in definition of {name}")
            }
            Self::MissingBrace => write!(f, "File ended while scanning a definition"),
            Self::MissingLeftBrace => write!(f, "Missing {{ inserted"),
            Self::MissingEndCsname => write!(f, "Missing \\endcsname inserted"),
            Self::NotACommand => write!(f, "Missing control sequence inserted"),
            Self::ArgumentExtraBrace { name } => {
                write!(f, "Argument of {name} has an extra }}")
            }
            Self::InvalidCharacter => {
                write!(f, "Text line contains an invalid character")
            }
            Self::ExtraBrace { forgotten } => {
                if forgotten.is_empty() {
                    write!(f, "Extra }}")
                } else {
                    write!(f, "Extra }}, or forgotten {forgotten}")
                }
            }
            Self::ExtraEndgroup => write!(f, "Extra \\endgroup"),
            Self::TooManyRightBraces => write!(f, "Too many }}'s"),
            Self::ImproperSetbox => write!(f, "Improper \\setbox"),
            Self::ExtraToken { what } => write!(f, "Extra {what}"),
            Self::MissingMathShiftInserted => write!(f, "Missing $ inserted"),
            Self::MissingRightInserted => write!(f, "Missing \\right. inserted"),
            Self::MissingEndgroupInserted => write!(f, "Missing \\endgroup inserted"),
            Self::MissingRightBrace => write!(f, "Missing }} inserted"),
            Self::MissingCrInserted => write!(f, "Missing \\cr inserted"),
            Self::ExtraMathShift => write!(f, "Extra $"),
            Self::ExtraMiddle => write!(f, "Extra \\middle"),
            Self::ExtraRight => write!(f, "Extra \\right"),
            Self::LimitSwitch => {
                write!(f, "Limit controls must follow a math operator")
            }
            Self::AmbiguousFraction => {
                write!(f, "Ambiguous; you need another {{ and }}")
            }
            Self::MissingDelimiter => write!(f, "Missing delimiter (. inserted)"),
            Self::ExtraEndcsname => write!(f, "Extra \\endcsname"),
            Self::DelimiterNotFound { name } => {
                write!(f, "Use of {name} doesn't match its definition")
            }
            Self::MissingPrimitiveName => write!(f, "Missing primitive name"),
            Self::ForbiddenControlSequence { what, name } => {
                write!(
                    f,
                    "Forbidden control sequence found while scanning {what} of {name}"
                )
            }
            Self::MissingToken => write!(f, "Missing token inserted"),
            Self::MissingTo => write!(f, "Missing `to' inserted"),
            Self::VsplitNeedsVbox => write!(f, "\\vsplit needs a \\vbox"),
            Self::LastboxFromPage => {
                write!(
                    f,
                    "Sorry, I usually can't take things from the current page"
                )
            }
            Self::LeadersNeedGlue => write!(f, "Leaders not followed by proper glue"),
            Self::NotACharacter(t) => write!(f, "Missing character inserted, found {t:?}"),
            Self::ExpansionLimit => write!(f, "Expansion limit exceeded"),
            Self::MissingNumber => write!(f, "Missing number, treated as zero"),
            Self::UnbalancedConditional => write!(f, "Unbalanced conditional"),
            Self::ExtraConditionalDelimiter { delimiter } => {
                write!(f, "Extra {delimiter}")
            }
            Self::IncompleteConditional { name, line } => {
                write!(f, "Incomplete {name}; all text was ignored after line {line}")
            }
            Self::FileEndedScanningDefinition { name, .. } => {
                write!(f, "File ended while scanning definition of {name}")
            }
            Self::UnlessNotConditional => {
                write!(f, "You can't use `\\unless' before this token")
            }
            Self::ErrorMessage(text) => write!(f, "{text}"),
            Self::InvalidCatcode(n) => write!(f, "Invalid code ({n}) for a category code"),
            Self::BadRegisterCode(n) => write!(f, "Bad register code ({n})"),
            Self::BadCharacterCode(n) => write!(f, "Bad character code ({n})"),
            Self::DimensionTooLarge => write!(f, "Dimension too large"),
            Self::IllegalUnit => write!(f, "Illegal unit of measure (pt inserted)"),
            Self::IllegalMuUnit => write!(f, "Illegal unit of measure (mu inserted)"),
            Self::CantUseAfter { what, command } => {
                write!(f, "You can't use `{what}' after \\{command}")
            }
            Self::CannotReadFromTerminal => {
                write!(f, "cannot \\read from terminal in nonstop modes")
            }
            Self::InvalidCatcodeTable => write!(f, "Invalid \\catcode table"),
            Self::LuaUnavailable => {
                write!(f, "Lua is not available in this build")
            }
            Self::LuaError { message } => write!(f, "Lua error: {message}"),
            Self::CapacityExceeded => {
                write!(f, "TeX capacity exceeded, sorry [main memory size={MEM_MAX}]")
            }
            Self::MissingRightParen => write!(f, "Missing ) inserted for expression"),
            Self::ArithmeticOverflow => write!(f, "Arithmetic overflow"),
            Self::IllegalUnitFilll => {
                write!(f, "Illegal unit of measure (replaced by filll)")
            }
            Self::IncompatibleGlueUnits => write!(f, "Incompatible glue units"),
            Self::FontDimenOutOfRange { name, params } => {
                write!(f, "Font \\{name} has only {params} fontdimen parameters")
            }
            Self::MissingFontIdentifier => write!(f, "Missing font identifier"),
            Self::FontNotLoadable {
                target,
                name,
                found,
                size,
                escape,
            } => {
                let backslash = escape.map(String::from).unwrap_or_default();
                if *found {
                    write!(
                        f,
                        "Font {backslash}{target}={name}{size} not loadable: Bad metric (TFM) file"
                    )
                } else {
                    write!(
                        f,
                        "Font {backslash}{target}={name}{size} not loadable: Metric (TFM) file not found"
                    )
                }
            }
            Self::MissingFileName => write!(f, "Missing file name"),
            Self::MissingSharpInPreamble => {
                write!(f, "Missing # inserted in alignment preamble")
            }
            Self::OnlyOneSharp => write!(f, "Only one # is allowed per tab"),
            Self::ExtraAlignmentTab => {
                write!(f, "Extra alignment tab has been changed to \\cr")
            }
            Self::MisplacedAlignCommand { command } => write!(f, "Misplaced {command}"),
            Self::ObsoleteMathOption => write!(f, "mathoption: obsolete command"),
            Self::MisplacedAlignmentTab => {
                write!(f, "Misplaced alignment tab character &")
            }
            Self::MisplacedEqNo => {
                write!(f, "You can't use `\\eqno' outside a display formula")
            }
            Self::ImproperHalignInDisplay => {
                write!(f, "Improper \\halign inside $$'s")
            }
            Self::ImproperDirection(name) => write!(f, "Improper \\{name}"),
            Self::DisplayMathNotClosed => {
                write!(f, "Display math should end with $$")
            }
            Self::CantUseInMode { command, mode } => {
                write!(
                    f,
                    "You can't use `\\{command}' in {}",
                    crate::show::mode_name(*mode)
                )
            }
            Self::CantUseTokenInMode { what, mode } => {
                write!(
                    f,
                    "You can't use `{what}' in {}",
                    crate::show::mode_name(*mode)
                )
            }
            Self::MissingDoubleDollar => {
                write!(f, "Missing $$ inserted")
            }
            Self::ImproperAtSize(size) => {
                write!(
                    f,
                    "Improper `at' size ({}pt), replaced by 10pt",
                    prelum_box::print_scaled(*size)
                )
            }
            Self::IllegalMagnification => {
                write!(f, "Illegal magnification has been changed to 1000")
            }
            Self::IncompatibleMagnification { value, retained } => {
                write!(
                    f,
                    "Incompatible magnification ({value});\n the previous value will be retained ({retained})."
                )
            }
            Self::ImproperAlphabeticConstant => {
                write!(f, "Improper alphabetic constant")
            }
            Self::CantUseAfterThe { what } => {
                write!(f, "You can't use `{what}' after \\the")
            }
            Self::CantUseInVerticalMode { name } => {
                write!(f, "You can't use `\\{name}' in vertical mode")
            }
            Self::CantUseInHorizontalMode { name } => {
                write!(f, "You can't use `\\{name}' in horizontal mode")
            }
            Self::CantUseInRestrictedHorizontalMode { name } => {
                write!(f, "You can't use `\\{name}' in restricted horizontal mode")
            }
            Self::CantUseInInternalVerticalMode { name } => {
                write!(f, "You can't use `\\{name}' in internal vertical mode")
            }
            Self::CantUseInMathMode { name } => {
                write!(f, "You can't use `\\{name}' in math mode")
            }
            Self::ImproperSpacefactor => write!(f, "Improper \\spacefactor"),
            Self::ImproperPrevdepth => write!(f, "Improper \\prevdepth"),
            Self::BadSpaceFactor(n) => write!(f, "Bad space factor ({n})"),
            Self::PdfBackend { primitive, message } => {
                write!(f, "pdfTeX error ({primitive}): {message}")
            }
            Self::XeTeXImageError { name } => {
                write!(f, "Unable to load picture or PDF file '{name}'.")
            }
            Self::BadGlyphNumber(n) => write!(f, "Bad glyph number ({n})"),
            Self::XeTeXNotNativeFont { name } => write!(
                f,
                "Cannot use \\XeTeXglyph with {name}; not a native platform font"
            ),
            Self::PdfMarginKern => {
                write!(f, "pdfTeX error (marginkern): a non-empty hbox expected")
            }
            Self::BoxExpected => write!(f, "A <box> was supposed to be here"),
            Self::ImproperDiscretionaryList => write!(f, "Improper discretionary list"),
            Self::IllegalMathDiscretionary => {
                write!(f, "Illegal math \\discretionary")
            }
            Self::IncompatibleList => write!(f, "Incompatible list can't be unboxed"),
            Self::CantDumpInGroup => write!(f, "You can't dump inside a group"),
            Self::OutputLoop { cycles } => {
                write!(f, "Output loop---{cycles} consecutive dead cycles")
            }
            Self::Box255NotVoid => write!(f, "\\box255 is not void"),
            Self::OutputRoutineDidNotUseAll => {
                write!(f, "Output routine didn't use all of \\box255")
            }
            Self::FileNotFound { name } => write!(f, "I can't find file `{name}'"),
            // The rest of what TeX says here is `help1` text, not part of
            // the message (tex.web:21203).
            Self::Insert255 => write!(f, "You can't \\insert255"),
            Self::InsertionNotVbox => {
                write!(f, "Insertions can only be added to a vbox")
            }
            Self::InfiniteGlueShrinkageInSplit => {
                write!(f, "Infinite glue shrinkage found in box being split")
            }
            Self::InfiniteGlueShrinkage { class } => {
                write!(f, "Infinite glue shrinkage inserted from \\skip{class}")
            }
            Self::MathFormulaDeleted { extension: false } => {
                write!(f, "Math formula deleted: Insufficient symbol fonts")
            }
            Self::MathFormulaDeleted { extension: true } => {
                write!(f, "Math formula deleted: Insufficient extension fonts")
            }
            Self::InfiniteShrinkageInParagraph => {
                write!(f, "Infinite glue shrinkage found in a paragraph")
            }
            Self::BadInteractionMode(n) => write!(f, "Bad interaction mode ({n})"),
            Self::StreamAlreadyOpen { number } => {
                write!(f, "Stream {number} is already open")
            }
            Self::WriteFailed { name } => write!(f, "I can't write `{name}'"),
            Self::UndefinedFamily { size, family, ch } => write!(
                f,
                "\\{} {family} is undefined (character {})",
                size_name(*size),
                print_ascii(u32::from(*ch))
            ),
            Self::MissingCharacter { ch, font, suffix } => write!(
                f,
                "Missing character: There is no {}{suffix} in font {font}!",
                print_ascii(*ch)
            ),
            Self::BadPatterns => write!(f, "Bad \\patterns"),
            Self::Nonletter => write!(f, "Nonletter"),
            Self::DuplicatePattern => write!(f, "Duplicate pattern"),
            Self::ImproperHyphenation => write!(f, "Improper \\hyphenation will be flushed"),
            Self::NotALetter => write!(f, "Not a letter"),
            Self::UndefinedControlSequence { .. } => {
                write!(f, "Undefined control sequence")
            }
            Self::NumberTooBig => write!(f, "Number too big"),
            Self::BadMathChar(n) => write!(f, "Bad mathchar ({n})"),
            Self::ExtendedMathchar => write!(f, "Extended mathchar used as mathchar"),
            Self::ExtendedDelimiter => write!(f, "Extended delcode used as delcode"),
            Self::UmathcodeNotANumber => {
                write!(f, "Can't use \\Umathcode as a number (try \\Umathcodenum)")
            }
            Self::UdelcodeNotANumber => {
                write!(f, "Can't use \\Udelcode as a number (try \\Udelcodenum)")
            }
            Self::AccentInMath => {
                write!(f, "Please use \\mathaccent for accents in math mode")
            }
            Self::BadNumber(n) => write!(f, "Bad number ({n})"),
            Self::BadMark(n) => write!(f, "Bad mark ({n})"),
            Self::InvalidCode {
                value,
                max,
                nonnegative,
            } => {
                if *nonnegative {
                    write!(f, "Invalid code ({value}), should be in the range 0..{max}")
                } else {
                    write!(f, "Invalid code ({value}), should be at most {max}")
                }
            }
        }
    }
}

/// The name `print_size` gives one of the three tables (tex.web:13798),
/// without the escape: `print_esc` puts the current `\escapechar` first.
fn size_name(size: prelum_math::Size) -> &'static str {
    match size {
        prelum_math::Size::Text => "textfont",
        prelum_math::Size::Script => "scriptfont",
        prelum_math::Size::ScriptScript => "scriptscriptfont",
    }
}

/// A character code as `print` puts it out.
///
/// `print_ASCII` is `print` (tex.web:1661), and `print` of a number below
/// 256 prints the string with that number -- which for the codes above 127
/// is the `^^` form, as trip.log's `^^c8` shows.  The codes below 32 and 127
/// are the other three `^^` forms.
pub fn print_ascii(ch: u32) -> String {
    match ch {
        32..=126 => char::from(u8::try_from(ch).expect("below 127")).to_string(),
        127 => "^^?".to_string(),
        c if c < 32 => format!("^^{}", char::from(u8::try_from(c + 64).expect("below 96"))),
        // Above 255 TeX82 has no spelling: print the scalar, which is what a
        // XeTeX transcript shows.
        c if c > 255 => char::from_u32(c).map_or_else(|| format!("U+{c:04X}"), String::from),
        c => format!("^^{c:02x}"),
    }
}

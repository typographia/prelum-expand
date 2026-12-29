//! The equivalence table.
//!
//! TeX keeps one dense array of meanings indexed by a control-sequence id, plus
//! a *save stack*: every local assignment pushes the old value, and leaving a
//! group pops back to the group's boundary.  That is the whole of `\begingroup`
//! and `\endgroup`, and it is why groups cost nothing when nothing is assigned.
//!
//! Spec §7.3: slots are dense and numeric, never a name-keyed map, because the
//! hot path must not hash.

use std::collections::BTreeMap;
use std::rc::Rc;

use prelum_box::{Node, Scaled, MAX_DIMEN};
use prelum_input::{Catcode, Cs, Personality, Spanned, Token};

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
    Char(char),
    /// `\let\x=a`: a character *token*, with the catcode it had.  It behaves
    /// as the token would, so `\let\x={` makes `\x` open a group.
    CharToken { ch: char, cat: Catcode },
    /// `\mathchardef\a="2A`: a math character, class, family and character
    /// packed into 32 bits: XeTeX puts class in bits 21..23, family in 24..31 and
    /// the scalar in 0..20 (xetex.h:79-85).  The pdfTeX path produces the
    /// same fifteen-bit value inside it.
    MathChar(u32),
    /// `\Umathchardef\a"4"0"28` and `\Umathcharnumdef\a"800028`: the
    /// same field packing as `MathChar`, but XeTeX's command codes
    /// `XeTeX_math_given` and `math_given` are distinct, so two of these
    /// with equal fields are `\ifx`-equal to each other and not to a
    /// `\mathchardef` of the same number (xetex.web:27712).  `\meaning`
    /// prints the three fields separately under this name, which is what
    /// `amsmath` reads to find the math axis height.
    UMathChar(u32),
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
    /// A Lua function bound by `token.set_lua`, called as a TeX command.
    /// `id` indexes the interpreter's function table; `expandable` is the
    /// LuaTeX distinction between `lua_expandable_call` and `lua_call`.
    LuaCall { id: i32, expandable: bool },
}

/// Which personalities bind a name in the tables below.
///
/// A personality is chosen once (docs/08 F1), and the tables stay one dense
/// list with a mask per entry rather than a `dyn` dispatch: the mask is read
/// when the name is installed, never while a token is read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PrimitiveMask(u8);

impl PrimitiveMask {
    /// Bound under the `pdftex` personality.
    pub const PDFTEX: Self = Self(1);
    /// Bound under the `xetex` personality.
    pub const XETEX: Self = Self(2);
    /// Bound only where a Lua is present (`--lua` installs these by name).
    pub const LUATEX: Self = Self(4);
    /// Bound under every personality.
    pub const ALL: Self = Self(7);

    /// The union of two masks.
    #[must_use]
    pub const fn or(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether a run of this personality binds the name.
    #[must_use]
    pub const fn allows(self, personality: Personality) -> bool {
        let bit = match personality {
            Personality::PdfTeX => Self::PDFTEX.0,
            Personality::XeTeX => Self::XETEX.0,
            // LuaTeX drops the old pdfTeX names and binds its own surface.
            Personality::LuaTeX => Self::LUATEX.0,
        };
        self.0 & bit != 0
    }
}

prelum_macros::named_enum! {
    /// A primitive.
    ///
    /// TeX enters every primitive into the eqtb when it starts (`primitive`,
    /// `tex.web:12480`), so `\let`, `\ifx` and `\show` all see one meaning per
    /// name.  This enum is that meaning: `\let\x=\count` copies a value, not a
    /// name, and `\ifx\count\dimen` is false because the two values differ.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    @mask
    pub enum Primitive {
        /// Expansion: acted on by `Expander::next_expanded`.
        Expandafter => b"expandafter",
        Noexpand => b"noexpand",
        /// pdfTeX's `\pdfprimitive` (pdftex web, line 6872) and the
        /// `\primitive` of XeTeX and LuaTeX (xetex web, line 6803): run
        /// the primitive meaning of the next control sequence, whatever
        /// the name is currently defined to be.
        Pdfprimitive => b"pdfprimitive" [pdftex],
        Primitive => b"primitive" [xetex, luatex],
        Csname => b"csname",
        /// `\endcsname` (tex.web:7871): ends the name a `\csname` builds.
        /// It is a primitive, so `\let\cs_end:\endcsname` ends a name too.
        Endcsname => b"endcsname",
        The => b"the",
        /// e-TeX's `\unexpanded`: the tokens of its argument, unexpanded
        /// (etex.ch:3682).  In an `\edef` it is spliced into the body as it
        /// stands, so the body keeps the tokens; in the document the tokens
        /// go back into the input and expand as usual.
        Unexpanded => b"unexpanded",
        /// XeTeX's `\creationdate`: the run's creation time in pdfTeX's
        /// `D:YYYYMMDDHHmmSS` form (xetex web, `getcreationdate`).
        Creationdate => b"creationdate" [xetex],
        /// e-TeX's `\predisplaydirection` (etex.ch:3847): the direction of
        /// the last display.  Zero is left-to-right, which is what a run
        /// without TeX-XeT has.
        Predisplaydirection => b"predisplaydirection",
        /// `\leftmarginkern`/`\rightmarginkern`: the protrusion kern at a
        /// box's margin (pdftex web, `left_margin_kern_code`; XeTeX and
        /// LuaTeX define the same pair).
        Leftmarginkern => b"leftmarginkern",
        Rightmarginkern => b"rightmarginkern",
        /// pdfTeX's `\expanded`: the text expanded as far as it goes, inserted
        /// as tokens (pdftex.web:10875).  Unlike `\unexpanded` it is not a
        /// splice inside a definition: the tokens it inserts are read again.
        Expanded => b"expanded",
        /// e-TeX's four expression scanners (`etex.ch:4945`): each is a
        /// `last_item`, so it is read as a value, not executed.
        Numexpr => b"numexpr",
        /// e-TeX's `\detokenize`: the text as characters, the way it would
        /// be written to a file (etex.ch:3682).
        Detokenize => b"detokenize",
        Dimexpr => b"dimexpr",
        Glueexpr => b"glueexpr",
        Muexpr => b"muexpr",
        Number => b"number",
        String => b"string",
        Meaning => b"meaning",
        Romannumeral => b"romannumeral",
        /// `\jobname` (tex.web:9238): the name of the run, as characters.
        Jobname => b"jobname",
        /// `\pdfshellescape` (pdftex.web:9889): 0 when a shell may not be
        /// run, 1 when it may, 2 when only restricted commands may.
        Pdfshellescape => b"pdfshellescape" [pdftex],
        /// XeTeX's name for the same question (xetex.web:9998).  expl3 asks
        /// `\tex_shellescape:D`, which is `\shellescape` when the engine has
        /// it; without the name a LaTeX document stops at an undefined
        /// control sequence before its first paragraph.
        Shellescape => b"shellescape" [xetex],
        /// `\interactionmode` (pdftex.web:37739): the interaction mode as a
        /// number, 0 to 3.
        Interactionmode => b"interactionmode",
        /// `\lastnodetype` (pdftex.web:37203): the type of the last node of
        /// the current list, or -1 when there is none.
        Lastnodetype => b"lastnodetype",
        /// e-TeX's glue components (pdftex.web:39317): the stretch and
        /// shrink of a glue specification, and their orders of infinity.
        Gluestretch => b"gluestretch",
        Glueshrink => b"glueshrink",
        Gluestretchorder => b"gluestretchorder",
        Glueshrinkorder => b"glueshrinkorder",
        /// Assignments and definitions.
        Catcode => b"catcode",
        Endlinechar => b"endlinechar",
        Def => b"def",
        Gdef => b"gdef",
        Edef => b"edef",
        Xdef => b"xdef",
        Let => b"let",
        /// LuaTeX's `\glet` (luatex: `let_cmd` cur_chr 0): a global `\let`.
        Glet => b"glet" [luatex],
        /// `\futurelet` (tex.web:22832): a `\let` that looks one token
        /// further ahead and puts both tokens back.
        Futurelet => b"futurelet",
        Global => b"global",
        Long => b"long",
        Outer => b"outer",
        /// e-TeX's `\protected`: a prefix for `\def` and friends that makes
        /// the macro refuse to expand inside another definition
        /// (etex.ch:2754).
        Protected => b"protected",
        Begingroup => b"begingroup",
        Endgroup => b"endgroup",
        Aftergroup => b"aftergroup",
        Afterassignment => b"afterassignment",
        Count => b"count",
        Attribute => b"attribute" [luatex],
        Dimen => b"dimen",
        Countdef => b"countdef",
        Attributedef => b"attributedef" [luatex],
        Dimendef => b"dimendef",
        Chardef => b"chardef",
        Mathchardef => b"mathchardef",
        /// `\radical<24-bit code>` (tex.web:23036): a radical atom.  It has
        /// no meaning outside math mode, but it must exist as a primitive:
        /// `\DeclareMathRadical` does `\let\sqrtsign\radical` and then looks
        /// for `radical` in the resulting `\meaning` (latex.ltx:13650).
        Radical => b"radical",
        /// `\over`, `\atop` and `\above` (tex.web:22210): the infix
        /// fraction bar.  They take the list so far as the numerator and the
        /// rest of the list as the denominator.
        Over => b"over",
        Atop => b"atop",
        Above => b"above",
        /// `\overwithdelims`, `\atopwithdelims` and `\abovewithdelims`
        /// (tex.web:22232): the same three bars, with a delimiter pair
        /// around the fraction.
        OverWithDelims => b"overwithdelims",
        AtopWithDelims => b"atopwithdelims",
        AboveWithDelims => b"abovewithdelims",
        /// `\left` and `\right` (tex.web:22369): a delimiter pair around a
        /// math list of its own.
        Left => b"left",
        Right => b"right",
        /// `\delimiter<27-bit code>` (tex.web:22040): a delimiter by value.
        Delimiter => b"delimiter",
        /// `\mathaccent<15-bit code>` (tex.web:5700): an accent over the
        /// nucleus that follows.
        Mathaccent => b"mathaccent",
        /// `\accent<8-bit number>` (tex.web:21486): an accent over the
        /// character that follows, in horizontal text.
        Accent => b"accent",
        /// e-TeX's `\middle<delimiter>` (etex.ch:3769): one more delimiter in
        /// a `\left`/`\right` pair, sized like the pair.
        Middle => b"middle",
        /// `\vcenter<spec>` (tex.web:5741): a box centered on the axis of the
        /// formula it is written in.
        Vcenter => b"vcenter",
        /// Deprecated: plain.tex defines `\mbox` as `\leavevmode\hbox`, and
        /// that definition is what runs.  The name is kept so that the eqtb's
        /// primitive table does not change shape; it is only entered with the
        /// `native-plain` feature on.
        Mbox => b"mbox",
        /// `\mathchar<15-bit code>` (tex.web:5702): one math character,
        /// class, family and code in one number.
        Mathchar => b"mathchar",
        /// `\mkern<mudimen>` and `\mskip<muglue>` (tex.web:20565): space
        /// in math units, which only a formula can use.
        Mkern => b"mkern",
        Mskip => b"mskip",
        /// `\nonscript` (tex.web:5714): suppress the glue after it when the
        /// list is set at script size.
        Nonscript => b"nonscript",
        /// `\mathchoice` (tex.web:5704): four mlists, one per size.
        Mathchoice => b"mathchoice",
        /// `\limits` and `\nolimits` (tex.web:21995): where an operator
        /// puts its scripts.
        Limits => b"limits",
        NoLimits => b"nolimits",
        /// `\displaylimits` (tex.web:21968): the placement the operator's
        /// class already names, which undoes a `\limits`.
        DisplayLimits => b"displaylimits",
        /// `\mathord` and its seven relatives (tex.web:21968): one field
        /// whose class is the command.  They are `math_comp`, a command
        /// code that carries the noad type it makes.
        MathOrd => b"mathord",
        MathOp => b"mathop",
        MathBin => b"mathbin",
        MathRel => b"mathrel",
        MathOpen => b"mathopen",
        MathClose => b"mathclose",
        MathPunct => b"mathpunct",
        MathInner => b"mathinner",
        /// `\overline` and `\underline` (tex.web:21968): the same
        /// `math_comp` code with the noad that carries a rule.
        Overline => b"overline",
        Underline => b"underline",
        /// `\eqno` and `\leqno` (tex.web:21730): the equation number of a
        /// displayed formula, on the right or on the left.
        EqNo => b"eqno",
        LeqNo => b"leqno",
        /// The four style commands inside a formula (tex.web:21884).
        DisplayStyle => b"displaystyle",
        TextStyle => b"textstyle",
        ScriptStyle => b"scriptstyle",
        ScriptScriptStyle => b"scriptscriptstyle",
        /// LuaTeX's cramped style commands and the current-style query.
        CrampedDisplayStyle => b"crampeddisplaystyle" [luatex],
        CrampedTextStyle => b"crampedtextstyle" [luatex],
        CrampedScriptStyle => b"crampedscriptstyle" [luatex],
        CrampedScriptScriptStyle => b"crampedscriptscriptstyle" [luatex],
        MathStyle => b"mathstyle" [luatex],
        Toks => b"toks",
        Toksdef => b"toksdef",
        Skip => b"skip",
        Skipdef => b"skipdef",
        Muskip => b"muskip",
        Muskipdef => b"muskipdef",
        Advance => b"advance",
        Multiply => b"multiply",
        Divide => b"divide",
        Fontdimen => b"fontdimen",
        /// e-TeX's character metrics (etex.ch:3444): the width, height, depth
        /// and italic correction of one character in one font.
        /// `amsmath`'s XeTeX branch sizes `\Mathstrutbox@` from the height
        /// and depth of the parenthesis in text family 0, so a build without
        /// them cannot typeset a formula at all.
        Fontcharwd => b"fontcharwd",
        Fontcharht => b"fontcharht",
        Fontchardp => b"fontchardp",
        Fontcharic => b"fontcharic",
        Font => b"font",
        /// pdfTeX's `\letterspacefont` (pdftex.web:6842): a font whose
        /// characters are widened by a fixed amount.
        Letterspacefont => b"letterspacefont" [pdftex, luatex],
        /// LuaTeX's font-table copy and expansion helpers.
        Copyfont => b"copyfont" [luatex],
        /// pdfTeX's name for the same font copy (`pdftex.web:6844`).
        Pdfcopyfont => b"pdfcopyfont" [pdftex],
        Textfont => b"textfont",
        Scriptfont => b"scriptfont",
        Scriptscriptfont => b"scriptscriptfont",
        Errorstopmode => b"errorstopmode",
        Scrollmode => b"scrollmode",
        Nonstopmode => b"nonstopmode",
        Batchmode => b"batchmode",
        Lccode => b"lccode",
        Uccode => b"uccode",
        Sfcode => b"sfcode",
        /// `\spacefactor` (tex.web:8425): an `aux` field of the current
        /// horizontal list, not an eqtb parameter.
        Spacefactor => b"spacefactor",
        Mathcode => b"mathcode",
        Delcode => b"delcode",
        Hyphenchar => b"hyphenchar",
        Skewchar => b"skewchar",
        /// The per-character font integers pdfTeX's microtype hooks read
        /// (pdftex web, assign_font_int): the expansion factor and the protrusion and
        /// kerning codes.  The primitive is the storage and its reading;
        /// acting on the values is the PDF writer's job.
        Efcode => b"efcode" [pdftex, luatex],
        Lpcode => b"lpcode",
        Rpcode => b"rpcode",
        Knaccode => b"knaccode" [pdftex],
        Knbccode => b"knbccode" [pdftex],
        Knbscode => b"knbscode" [pdftex],
        Shbscode => b"shbscode" [pdftex],
        Stbscode => b"stbscode" [pdftex],
        Tagcode => b"tagcode" [pdftex, luatex],
        /// Lists and boxes.
        Hbox => b"hbox",
        Vbox => b"vbox",
        Vtop => b"vtop",
        /// `\vsplit<n> to <dimen>` (tex.web:19047).
        Vsplit => b"vsplit",
        /// `\lastbox`: the last box on the current list, taken off it
        /// (tex.web:20954).
        Lastbox => b"lastbox",
        /// `\leaders`, `\cleaders` and `\xleaders` (tex.web:20902).
        Leaders => b"leaders",
        Cleaders => b"cleaders",
        Xleaders => b"xleaders",
        Gleaders => b"gleaders" [luatex],
        /// `\mark{...}` (tex.web:21245).
        Mark => b"mark",
        /// `\marks<n>{...}` (etex.ch): `\mark` for mark class `n`.
        Marks => b"marks",
        /// LuaTeX's `\clearmarks<n>`: discard all five marks of class n.
        Clearmarks => b"clearmarks" [luatex],
        /// LuaTeX's per-language hyphenation data (hyph_data_cmd).
        Prehyphenchar => b"prehyphenchar" [luatex],
        Posthyphenchar => b"posthyphenchar" [luatex],
        Preexhyphenchar => b"preexhyphenchar" [luatex],
        Postexhyphenchar => b"postexhyphenchar" [luatex],
        Hyphenationmin => b"hyphenationmin" [luatex],
        Hjcode => b"hjcode" [luatex],
        /// e-TeX's mark readers with a class digit in front
        /// (etex.ch:2620).  The engine keeps one class, so class 0 reads the
        /// value the classic primitive reads and any other class is empty.
        TopMarks => b"topmarks",
        FirstMarks => b"firstmarks",
        BotMarks => b"botmarks",
        SplitFirstMarks => b"splitfirstmarks",
        SplitBotMarks => b"splitbotmarks",
        /// `\\vadjust{...}`: vertical material for the page, written
        /// in a line (tex.web:21191).
        Vadjust => b"vadjust",
        /// `\\discretionary{pre}{post}{no}`: where a line may break
        /// (tex.web:21388).
        Discretionary => b"discretionary",
        /// `\\-`: a discretionary whose pre-break list is the current
        /// font's hyphen (tex.web:21399).
        ExplicitHyphen => b"-",
        ExplicitDiscretionary => b"explicitdiscretionary" [luatex],
        AutomaticDiscretionary => b"automaticdiscretionary" [luatex],
        /// `\\unkern`: the tail kern is removed (remove_item, tex.web:21256).
        Unkern => b"unkern",
        /// `\\unskip`: the tail glue is removed (remove_item, tex.web:21256).
        Unskip => b"unskip",
        /// `\\unpenalty`: the tail penalty is removed (remove_item,
        /// tex.web:21256).
        Unpenalty => b"unpenalty",
        /// `\\lastskip`: the width of the tail glue (tex.web:8431).
        Lastskip => b"lastskip",
        /// `\\lastkern`: the width of the tail kern (tex.web:8431).
        Lastkern => b"lastkern",
        /// `\\lastpenalty`: the value of the tail penalty (tex.web:8431).
        Lastpenalty => b"lastpenalty",
        /// `\\ ` (the control space, tex.web:5657): a normal inter-word space.
        ExSpace => b" ",
        /// `\\/` (it_shift, tex.web:13474): the italic correction of the
        /// character before it, as a kern.
        ItalicCorr => b"/",
        /// `\\parshape` (tex.web:23285): the indent and width of each line
        /// of the paragraph.
        Parshape => b"parshape",
        /// e-TeX's `\\currentgrouptype` (etex.ch:4745): the kind of group
        /// that is open, in e-TeX's numbering.
        Currentgrouptype => b"currentgrouptype",
        /// `\\ignorespaces` (tex.web:5694): skip the spaces that follow.
        Ignorespaces => b"ignorespaces",
        /// `\\special{...}`: a whatsit for the output driver
        /// (tex.web:13500).
        Special => b"special",
        /// Alignments.
        Halign => b"halign",
        /// `\setlanguage`: sets `\language` (tex.web:18257).
        Setlanguage => b"setlanguage",
        Valign => b"valign",
        Cr => b"cr",
        Crcr => b"crcr",
        Span => b"span",
        /// LuaTeX's control-sequence spellings of `&` and `#` inside
        /// alignment templates.
        Aligntab => b"aligntab" [luatex],
        Alignmark => b"alignmark" [luatex],
        Omit => b"omit",
        Noalign => b"noalign",
        /// The end of a `v` template; frozen in TeX, a primitive here because the
        /// eqtb is name-based (tex.web:15436).
        EndTemplate => b"endtemplate",
        Setbox => b"setbox",
        Shipout => b"shipout",
        /// The end of an output routine, inserted after `\output`'s tokens.
        EndOutput => b"prelum@endoutput",
        Box => b"box",
        Copy => b"copy",
        /// Box shifts: the next box is moved when it joins the list
        /// (tex.web:21035).
        Moveleft => b"moveleft",
        Moveright => b"moveright",
        Raise => b"raise",
        Lower => b"lower",
        /// Unboxing: the box's list joins the current list (unpackage,
        /// tex.web:21333).
        Unhbox => b"unhbox",
        Unhcopy => b"unhcopy",
        Unvbox => b"unvbox",
        Unvcopy => b"unvcopy",
        /// e-TeX's `\pagediscards` and `\splitdiscards` (etex.ch:6322):
        /// the lists saved by `\savingvdiscards`, unboxed like a `\vbox`
        /// and handed over so a second use finds them empty (etex.ch:6320).
        Pagediscards => b"pagediscards",
        Splitdiscards => b"splitdiscards",
        Wd => b"wd",
        Ht => b"ht",
        Dp => b"dp",
        Hrule => b"hrule",
        Nohrule => b"nohrule" [luatex],
        Novrule => b"novrule" [luatex],
        Vrule => b"vrule",
        Hskip => b"hskip",
        Vskip => b"vskip",
        /// The infinite shorthands (append_glue, tex.web:20596): a fixed glue, not
        /// a scanned one.
        Hfil => b"hfil",
        Hfill => b"hfill",
        Hss => b"hss",
        Hfilneg => b"hfilneg",
        Vfil => b"vfil",
        Vfill => b"vfill",
        Vss => b"vss",
        Vfilneg => b"vfilneg",
        Kern => b"kern",
        Penalty => b"penalty",
        Patterns => b"patterns",
        Hyphenation => b"hyphenation",
        Char => b"char",
        /// `\noboundary`: the next character takes no left boundary ligature
        /// (tex.web:20047).
        Noboundary => b"noboundary",
        Immediate => b"immediate",
        /// `\write`: the expanded tokens go to a stream (tex.web:24847).
        Write => b"write",
        /// `\insert`: vertical material for a page class (tex.web:21191).
        Insert => b"insert",
        /// `\openout`: a stream number becomes a file (tex.web:24930).
        Openout => b"openout",
        /// `\closeout`: the file is written and the stream is free again
        /// (tex.web:24956).
        Closeout => b"closeout",
        /// `\input`: read a file and run it (tex.web:10260).
        Input => b"input",
        /// `\endinput`: stop reading the current file at the next line
        /// (tex.web:7557).
        Endinput => b"endinput",
        /// The read side of the streams: `\openin`, `\closein`, `\read`
        /// and the `\ifeof` test (tex.web:10440).
        Openin => b"openin",
        Closein => b"closein",
        Read => b"read",
        /// `\readline<n>` (pdftex.web:38603): the same command as `\read`,
        /// with the line taken literally instead of being tokenized.
        Readline => b"readline",
        Ifeof => b"ifeof",
        /// `\end`: finish the run (tex.web:20490).
        End => b"end",
        /// Case shifting: a token list rewritten in place and put back.
        Uppercase => b"uppercase",
        Lowercase => b"lowercase",
        /// An internal quantity that is not a parameter: `last_item` in
        /// scan_something_internal (tex.web:8431).  It is read by \the and
        /// \number, and cannot be assigned.
        Inputlineno => b"inputlineno",
        /// `\currentgrouplevel` (etex.ch): how many groups are open.
        Currentgrouplevel => b"currentgrouplevel",
        /// e-TeX's `\currentiflevel` (etex.ch:3378): how many conditionals
        /// are open.  `\currentiftype` and `\currentifbranch` read the same
        /// stack; they are not bound yet because the stack keeps the branch,
        /// not the conditional's command code.
        Currentiflevel => b"currentiflevel",
        /// e-TeX's other two conditional inquiries (etex.ch:3378): the
        /// conditional's command code (negative under `\unless`) and the
        /// branch (1 true, -1 else, 0 neither).
        Currentiftype => b"currentiftype",
        Currentifbranch => b"currentifbranch",
        /// e-TeX's parshape readers (etex.ch:3455): one line of the
        /// `\parshape` list, by its one-based number.  `\parshapedimen` is
        /// the flat list (indent, length, indent, length, ...).
        Parshapelength => b"parshapelength",
        Parshapeindent => b"parshapeindent",
        Parshapedimen => b"parshapedimen",
        /// e-TeX's penalty arrays (etex.ch:6336): arrays used instead of
        /// `\interlinepenalty`, `\clubpenalty` and the widow penalties.
        Interlinepenalties => b"interlinepenalties",
        Clubpenalties => b"clubpenalties",
        Widowpenalties => b"widowpenalties",
        Displaywidowpenalties => b"displaywidowpenalties",
        /// e-TeX's glue conversions (etex.ch:5404): `\mutoglue` reads a mu
        /// glue where a glue is wanted, `\gluetomu` the other way round.
        Mutoglue => b"mutoglue",
        Gluetomu => b"gluetomu",
        /// The eight page quantities (set_page_dimen, tex.web:19240).  There is no
        /// page builder, so the page is empty and they have its initial values.
        Pagegoal => b"pagegoal",
        Pagetotal => b"pagetotal",
        Pagestretch => b"pagestretch",
        Pagefilstretch => b"pagefilstretch",
        Pagefillstretch => b"pagefillstretch",
        Pagefilllstretch => b"pagefilllstretch",
        Pageshrink => b"pageshrink",
        Pagedepth => b"pagedepth",
        /// A paragraph break.  The tokenizer owns the control sequence; the meaning
        /// exists so that \show and \ifx see it.
        Par => b"par",
        /// \indent and \noindent (start_par, tex.web:21096).
        Indent => b"indent",
        /// pdfTeX's `\quitvmode` (pdftex web, line 29909): a paragraph start
        /// that does nothing outside vertical mode.
        Quitvmode => b"quitvmode" [pdftex, luatex],
        Noindent => b"noindent",
        /// Conditionals.
        If => b"if",
        Ifcat => b"ifcat",
        Ifx => b"ifx",
        /// `\ifdefined`: is the next token a defined control sequence?
        Ifdefined => b"ifdefined",
        /// `\ifcsname`: is the name built up to `\endcsname` defined?
        Ifcsname => b"ifcsname",
        /// `\iffontchar` (etex.ch:3444): a font identifier and a character
        /// code; true when the font has that character.
        Iffontchar => b"iffontchar",
        /// `\unless`: invert the conditional that follows.
        Unless => b"unless",
        Ifnum => b"ifnum",
        Ifdim => b"ifdim",
        Ifvoid => b"ifvoid",
        Ifhbox => b"ifhbox",
        Ifvbox => b"ifvbox",
        Ifodd => b"ifodd",
        /// The four mode tests (tex.web:9885).  `\ifmmode` is always false
        /// until math mode exists.
        Ifvmode => b"ifvmode",
        Ifhmode => b"ifhmode",
        Ifmmode => b"ifmmode",
        Ifinner => b"ifinner",
        /// `\ifincsname` (pdftex.web:38626): is a `\csname` being read?
        Ifincsname => b"ifincsname",
        /// pdfTeX's absolute integer and dimension comparisons
        /// (pdftex web, line 38627), and XeTeX's primitive test.
        Ifpdfabsnum => b"ifpdfabsnum" [pdftex],
        Ifpdfabsdim => b"ifpdfabsdim" [pdftex],
        Ifpdfprimitive => b"ifpdfprimitive" [pdftex],
        Ifprimitive => b"ifprimitive" [xetex, luatex],
        /// LuaTeX's names for the absolute comparisons.
        Ifabsnum => b"ifabsnum" [luatex],
        Ifabsdim => b"ifabsdim" [luatex],
        Ifcase => b"ifcase",
        Iftrue => b"iftrue",
        Iffalse => b"iffalse",
        Or => b"or",
        Else => b"else",
        Fi => b"fi",
        /// The e-TeX extensions.  `\eTeXversion` and `\eTeXrevision` are
        /// `convert`s, so they expand to characters like `\number`; a format
        /// tests them before it uses anything the extensions add.
        EtexVersion => b"eTeXversion",
        /// `\eTeXrevision` (etex.ch:196): `.6` for e-TeX 2.6.
        EtexRevision => b"eTeXrevision",
        /// pdfTeX's identity (`pdftex.web:10813`).  `\pdftexversion` is a
        /// `last_item` (pdftex.web:9867), so it is read with `\the` and does
        /// not expand; `\pdftexrevision` is a `convert` and expands to the
        /// revision as characters.
        /// `\fontname` (tex.web:9236): a `convert` that prints the name the
        /// font was loaded under.
        Fontname => b"fontname",
        Pdftexversion => b"pdftexversion" [pdftex],
        Pdftexrevision => b"pdftexrevision" [pdftex],
        /// pdfTeX's identity and object queries (`pdftex.web:10859-10910`,
        /// `11359`).
        Pdftexbanner => b"pdftexbanner" [pdftex],
        Pdffontname => b"pdffontname" [pdftex],
        Pdffontobjnum => b"pdffontobjnum" [pdftex],
        Pdfpageref => b"pdfpageref" [pdftex],
        Pdfxformname => b"pdfxformname" [pdftex],
        Pdfximagebbox => b"pdfximagebbox" [pdftex],
        /// XeTeX's identity (xetex.web:321-322): \XeTeXversion is a
        /// last_item, so it is read with \the and does not expand, and
        /// \XeTeXrevision is a convert and expands to characters.  Neither
        /// name exists under pdftex, so \ifdefined tells the two apart.
        XeTeXversion => b"XeTeXversion" [xetex],
        XeTeXrevision => b"XeTeXrevision" [xetex],
        /// XeTeX's font and shaping inquiries (xetex.web:30834-30872).
        /// They are last_items: read with \the, not expanding.  The ones that
        /// ask a font for an OpenType feature return zero here because the
        /// font reader does not expose layout tables; a zero is a value, not
        /// a lie about a table that was never read.
        XeTeXcountGlyphs => b"XeTeXcountglyphs" [xetex],
        XeTeXcountVariations => b"XeTeXcountvariations" [xetex],
        XeTeXvariation => b"XeTeXvariation" [xetex],
        XeTeXfindVariationByName => b"XeTeXfindvariationbyname" [xetex],
        XeTeXvariationMin => b"XeTeXvariationmin" [xetex],
        XeTeXvariationMax => b"XeTeXvariationmax" [xetex],
        XeTeXvariationDefault => b"XeTeXvariationdefault" [xetex],
        XeTeXcountFeatures => b"XeTeXcountfeatures" [xetex],
        XeTeXfeatureCode => b"XeTeXfeaturecode" [xetex],
        XeTeXfindFeatureByName => b"XeTeXfindfeaturebyname" [xetex],
        XeTeXisExclusiveFeature => b"XeTeXisexclusivefeature" [xetex],
        XeTeXcountSelectors => b"XeTeXcountselectors" [xetex],
        XeTeXselectorCode => b"XeTeXselectorcode" [xetex],
        XeTeXfindSelectorByName => b"XeTeXfindselectorbyname" [xetex],
        XeTeXisDefaultSelector => b"XeTeXisdefaultselector" [xetex],
        XeTeXOTcountScripts => b"XeTeXOTcountscripts" [xetex],
        XeTeXOTcountLanguages => b"XeTeXOTcountlanguages" [xetex],
        XeTeXOTcountFeatures => b"XeTeXOTcountfeatures" [xetex],
        XeTeXOTscriptTag => b"XeTeXOTscripttag" [xetex],
        XeTeXOTlanguageTag => b"XeTeXOTlanguagetag" [xetex],
        XeTeXOTfeatureTag => b"XeTeXOTfeaturetag" [xetex],
        /// \XeTeXcharglyph and \XeTeXglyphindex (xetex.web:31082): the cmap
        /// of the current font in both directions.  The first is implemented;
        /// the second needs the glyph-name table and is a value of zero.
        XeTeXcharGlyph => b"XeTeXcharglyph" [xetex],
        XeTeXglyphIndex => b"XeTeXglyphindex" [xetex],
        XeTeXglyphBounds => b"XeTeXglyphbounds" [xetex],
        XeTeXfontType => b"XeTeXfonttype" [xetex],
        XeTeXfirstFontChar => b"XeTeXfirstfontchar" [xetex],
        XeTeXlastFontChar => b"XeTeXlastfontchar" [xetex],
        XeTeXpdfPageCount => b"XeTeXpdfpagecount" [xetex],
        /// The three name converts (xetex.web:30849-30853).  An AAT or
        /// Graphite font names a variation, feature or selector; an OpenType
        /// font has no such names, so these expand to nothing.
        XeTeXvariationName => b"XeTeXvariationname" [xetex],
        XeTeXfeatureName => b"XeTeXfeaturename" [xetex],
        XeTeXselectorName => b"XeTeXselectorname" [xetex],
        XeTeXglyphName => b"XeTeXglyphname" [xetex],
        /// XeTeX's extension commands (xetex.web:29678-29686).  Each reads its
        /// arguments and stops the run with Unsupported, which is the honest
        /// answer until pictures, PDF inclusion and locale line breaking
        /// exist.
        XeTeXpicFile => b"XeTeXpicfile" [xetex],
        XeTeXpdfFile => b"XeTeXpdffile" [xetex],
        /// \XeTeXglyph (xetex.web:30836): set a glyph by its id, bypassing
        /// the cmap.
        XeTeXglyph => b"XeTeXglyph" [xetex],
        XeTeXlinebreakLocale => b"XeTeXlinebreaklocale" [xetex],
        XeTeXinputEncoding => b"XeTeXinputencoding" [xetex],
        XeTeXdefaultEncoding => b"XeTeXdefaultencoding" [xetex],
        /// The extended math codes (xetex.web:6767-6817).  Every one exists
        /// under xetex and none exists under pdftex; the six that unicode-math
        /// writes are implemented in phase 3, and the rest stop the run with
        /// Unsupported rather than reading a number and pretending.
        XeTeXmathCode => b"XeTeXmathcode" [xetex],
        XeTeXmathCodeNum => b"XeTeXmathcodenum" [xetex],
        XeTeXmathCharDef => b"XeTeXmathchardef" [xetex],
        XeTeXmathChar => b"XeTeXmathchar" [xetex],
        XeTeXmathCharNum => b"XeTeXmathcharnum" [xetex],
        XeTeXmathCharNumDef => b"XeTeXmathcharnumdef" [xetex],
        XeTeXmathAccent => b"XeTeXmathaccent" [xetex],
        XeTeXradical => b"XeTeXradical" [xetex],
        XeTeXdelCode => b"XeTeXdelcode" [xetex],
        XeTeXdelCodeNum => b"XeTeXdelcodenum" [xetex],
        XeTeXdelimiter => b"XeTeXdelimiter" [xetex],
        /// \XeTeXcharclass (xetex.web:27887): the inter-character class of a
        /// scalar.  XeTeX stores it in the space-factor table (sf_code);
        /// here it is an ordinary code assignment on that table.
        XeTeXcharClass => b"XeTeXcharclass" [xetex],
        /// \XeTeXinterchartoks (xetex.web:29686): the token list inserted
        /// between two character classes.  The classes are the two arguments,
        /// so it is not a plain token parameter; the table is sparse, keyed by
        /// the pair, and a \the reads the pair the same way.
        XeTeXinterCharToks => b"XeTeXinterchartoks" [xetex],
        /// \Uchar and \Ucharcat (xetex.web:11066): converts that turn a
        /// scalar, and optionally a category, into one character token.
        /// LuaTeX has \Uchar but not \Ucharcat (luatexdir/tex/commands.c:353).
        Uchar => b"Uchar" [xetex, luatex],
        Ucharcat => b"Ucharcat" [xetex],
        /// pdfTeX's `\pdfcreationdate` (pdftex.web:10883): the PDF creation
        /// timestamp as characters.  The engine must not read the host clock,
        /// so the value is the same fixed date the parameters use -- noon on
        /// 4 July 1776, UTC -- in pdfTeX's `D:YYYYMMDDHHmmSS+HH'MM'` form.
        Pdfcreationdate => b"pdfcreationdate" [pdftex],
        /// pdfTeX's `\pdfsavepos` (pdftex.web:35229): a whatsit that records
        /// where it sits when the page is shipped.
        Pdfsavepos => b"pdfsavepos" [pdftex, xetex],
        /// LuaTeX's names for the same position whatsit and its result.
        SavePos => b"savepos" [luatex],
        LastXPos => b"lastxpos" [luatex],
        LastYPos => b"lastypos" [luatex],
        /// LuaTeX's font-id accessors.
        FontId => b"fontid" [luatex],
        SetFontId => b"setfontid" [luatex],
        /// LuaTeX's insertion-height convert.
        Insertht => b"insertht" [luatex],
        /// pdfTeX's name for the same insertion-class height convert
        /// (`pdftex.web:10837`, `11331`).
        Pdfinsertht => b"pdfinsertht" [pdftex],
        /// pdfTeX's PDF graphics and hyperref extension primitives
        /// (`pdftex.web:33829-33897`).
        Pdfsave => b"pdfsave" [pdftex],
        Pdfrestore => b"pdfrestore" [pdftex],
        Pdfsetmatrix => b"pdfsetmatrix" [pdftex],
        Pdfliteral => b"pdfliteral" [pdftex],
        Pdfcolorstack => b"pdfcolorstack" [pdftex],
        Pdfcolorstackinit => b"pdfcolorstackinit" [pdftex],
        Pdfdest => b"pdfdest" [pdftex],
        Pdfstartlink => b"pdfstartlink" [pdftex],
        Pdfendlink => b"pdfendlink" [pdftex],
        Pdfannot => b"pdfannot" [pdftex],
        Pdfoutline => b"pdfoutline" [pdftex],
        Pdfcatalog => b"pdfcatalog" [pdftex],
        Pdfinfo => b"pdfinfo" [pdftex],
        /// pdfTeX's PDF-extension commands (`pdftex.web:33861-33913`,
        /// `35177-35447`): list directives, font attributes, glyph Unicode
        /// maps, and the zero-size backend marker whatsits.
        Pdfnames => b"pdfnames" [pdftex],
        Pdftrailer => b"pdftrailer" [pdftex],
        Pdffontattr => b"pdffontattr" [pdftex],
        Pdfincludechars => b"pdfincludechars" [pdftex],
        Pdfglyphtounicode => b"pdfglyphtounicode" [pdftex],
        Pdfnobuiltintounicode => b"pdfnobuiltintounicode" [pdftex],
        Pdfspacefont => b"pdfspacefont" [pdftex],
        Pdfinterwordspaceon => b"pdfinterwordspaceon" [pdftex],
        Pdfinterwordspaceoff => b"pdfinterwordspaceoff" [pdftex],
        Pdffakespace => b"pdffakespace" [pdftex],
        Pdfrunninglinkoff => b"pdfrunninglinkoff" [pdftex],
        Pdfrunninglinkon => b"pdfrunninglinkon" [pdftex],
        Pdfsnaprefpoint => b"pdfsnaprefpoint" [pdftex],
        Pdfsnapycomp => b"pdfsnapycomp" [pdftex],
        Pdfsnapy => b"pdfsnapy" [pdftex],
        Pdfendthread => b"pdfendthread" [pdftex],
        /// pdfTeX's font-map loading commands (`pdftex.web:35386`):
        /// `\pdfmapfile` adds a map file's entries and `\pdfmapline` one
        /// line of map data.  The entries are kept in order in `PdfState` and
        /// merged into the host's font map after the run.
        Pdfmapfile => b"pdfmapfile" [pdftex, xetex],
        Pdfmapline => b"pdfmapline" [pdftex, xetex],
        Pdfobj => b"pdfobj" [pdftex],
        Pdfximage => b"pdfximage" [pdftex],
        Pdfrefximage => b"pdfrefximage" [pdftex],
        Pdfxform => b"pdfxform" [pdftex],
        Pdfrefxform => b"pdfrefxform" [pdftex],
        Pdfrefobj => b"pdfrefobj" [pdftex],
        Pdfthread => b"pdfthread" [pdftex],
        Pdfstartthread => b"pdfstartthread" [pdftex],
        Pdftrailerid => b"pdftrailerid" [pdftex],
        /// LuaTeX's image primitives (luatex: `saveimageresource`,
        /// `useimageresource`, `lastsavedimageresourceindex`,
        /// `lastsavedimageresourcepages`): the same operations under the
        /// names pdfTeX packages alias to them.
        Saveimageresource => b"saveimageresource" [luatex],
        Useimageresource => b"useimageresource" [luatex],
        Lastsavedimageresourceindex => b"lastsavedimageresourceindex" [luatex],
        Lastsavedimageresourcepages => b"lastsavedimageresourcepages" [luatex],
        /// LuaTeX's box resources: save a box register as a reusable form.
        Saveboxresource => b"saveboxresource" [luatex],
        Useboxresource => b"useboxresource" [luatex],
        Lastsavedboxresourceindex => b"lastsavedboxresourceindex" [luatex],
        /// LuaTeX's scanner local-control terminator.
        Endlocalcontrol => b"endlocalcontrol" [luatex],
        Pdflastobj => b"pdflastobj" [pdftex],
        Pdflastxform => b"pdflastxform" [pdftex],
        Pdflastximage => b"pdflastximage" [pdftex],
        Pdflastximagepages => b"pdflastximagepages" [pdftex],
        Pdflastximagecolordepth => b"pdflastximagecolordepth" [pdftex],
        Pdflastannot => b"pdflastannot" [pdftex],
        Pdfretval => b"pdfretval" [pdftex],
        Pdflastlink => b"pdflastlink" [pdftex],
        Pdffontexpand => b"pdffontexpand" [pdftex],
        ExpandGlyphsInFont => b"expandglyphsinfont" [luatex],
        Pdfnoligatures => b"pdfnoligatures" [pdftex],
        /// LuaTeX's name for the no-ligature font flag, a font integer
        /// (`assign_font_int`): `\ignoreligaturesinfont\font` sets it, and
        /// reading it tests the flag.
        IgnoreLigaturesInFont => b"ignoreligaturesinfont" [luatex],
        Pdffontsize => b"pdffontsize" [pdftex],
        /// `\pdflastxpos` and `\pdflastypos` (pdftex.web:9879): `last_item`s,
        /// so they are read as values and do not expand.  The number is in
        /// scaled points from the page's top-left corner.
        Pdflastxpos => b"pdflastxpos" [pdftex, xetex],
        Pdflastypos => b"pdflastypos" [pdftex, xetex],
        /// pdfTeX's `\pdfstrcmp` (pdftex.web:34169): two general texts,
        /// compared byte by byte, as `-1`, `0` or `1`.
        Pdfstrcmp => b"pdfstrcmp" [pdftex, xetex],
        /// pdfTeX's PDF string converters (`pdftex.web:10875-10881`,
        /// `utils.c:474-680`): the expanded token list is spelled as a PDF
        /// literal string, a PDF name (without `/`), uppercase hex, or read
        /// back from hex to bytes.
        Pdfescapestring => b"pdfescapestring" [pdftex],
        Pdfescapename => b"pdfescapename" [pdftex],
        Pdfescapehex => b"pdfescapehex" [pdftex],
        Pdfunescapehex => b"pdfunescapehex" [pdftex],
        /// pdfTeX's `\pdfmatch` (pdftex.web:11234): match an extended
        /// regular expression against a string, answering `1`, `0`, or `-1`
        /// for an invalid pattern; optional `icase` and `subcount N`.
        Pdfmatch => b"pdfmatch" [pdftex],
        /// pdfTeX's `\pdflastmatch` (pdftex.web:11270): the capture selected
        /// by the match index, as `start->text` or `-1->`.
        Pdflastmatch => b"pdflastmatch" [pdftex],
        /// pdfTeX's `\pdffilesize` (pdftex.web:11144): the size of a file in
        /// bytes, or nothing when there is no such file.
        Pdffilesize => b"pdffilesize" [pdftex],
        /// XeTeX's names for the same two (xetex.web:13532): `\strcmp` and
        /// `\filesize`.  LaTeX's own engine test looks for `\filesize`
        /// when `\pdffilesize` is undefined (ltvers.dtx), so without this
        /// no LaTeX document loads under the `xetex` personality at all.
        Strcmp => b"strcmp" [xetex],
        Filesize => b"filesize" [xetex],
        /// `\pdffiledump`/`\filedump`: uppercase hex of a file's bytes, with
        /// optional `offset` and `length` (pdftex web, convert codes).
        Pdffiledump => b"pdffiledump" [pdftex],
        Filedump => b"filedump" [xetex],
        /// `\pdffilemoddate`/`\filemoddate`: the file's modification time
        /// as a PDF date string, `D:YYYYMMDDhhmmss+hh'mm'`.
        Pdffilemoddate => b"pdffilemoddate" [pdftex],
        Filemoddate => b"filemoddate" [xetex],
        /// The wall-clock timer: `\pdfelapsedtime`/`\elapsedtime` read the
        /// scaled seconds since the last reset, and the reset primitive sets
        /// the base (pdftex web, line 33893).
        Pdfelapsedtime => b"pdfelapsedtime" [pdftex],
        Elapsedtime => b"elapsedtime" [xetex],
        Pdfresettimer => b"pdfresettimer" [pdftex],
        Resettimer => b"resettimer" [xetex],
        /// pdfTeX's and XeTeX's random numbers: the seed, the uniform
        /// deviate and the seed setter (pdftex web, line 33895).
        Pdfrandomseed => b"pdfrandomseed" [pdftex],
        Randomseed => b"randomseed" [xetex, luatex],
        Pdfuniformdeviate => b"pdfuniformdeviate" [pdftex],
        Uniformdeviate => b"uniformdeviate" [xetex, luatex],
        Pdfnormaldeviate => b"pdfnormaldeviate" [pdftex],
        Normaldeviate => b"normaldeviate" [xetex, luatex],
        Pdfsetrandomseed => b"pdfsetrandomseed" [pdftex],
        Setrandomseed => b"setrandomseed" [xetex, luatex],
        /// `\pdfmdfivesum`/`\mdfivesum`: the uppercase MD5 of a file's
        /// contents (with the `file` keyword) or of the text itself.
        Pdfmdfivesum => b"pdfmdfivesum" [pdftex],
        Mdfivesum => b"mdfivesum" [xetex],
        /// Diagnostics.
        Message => b"message",
        /// e-TeX's `\scantokens`: a balanced text, rendered to characters
        /// and read again as if it were a file (etex.ch:4599).
        Scantokens => b"scantokens",
        /// `\errmessage`: a message the document itself raises
        /// (tex.web:1315).
        Errmessage => b"errmessage",
        Show => b"show",
        Showthe => b"showthe",
        /// e-TeX's `\showtokens` (etex.ch:3662): display a general text
        /// unexpanded.
        Showtokens => b"showtokens",
        /// e-TeX's `\showifs` (etex.ch:3662): the open conditionals, one
        /// line each, innermost first.
        Showifs => b"showifs",
        /// e-TeX's `\showgroups` (etex.ch:3490): every open grouping level,
        /// innermost first, then the bottom level.
        Showgroups => b"showgroups",
        /// e-TeX's `\beginL` (etex.ch:3856): a left-to-right run starts
        /// here, and the writers reverse every run that is not in the
        /// direction in force.  With `\TeXXeTstate` not positive the
        /// directive is "Improper \beginL" (etex.ch:3873).
        Beginl => b"beginL" [pdftex, xetex],
        /// `\endL` (etex.ch:3858): the left-to-right run ends here.
        Endl => b"endL" [pdftex, xetex],
        /// `\beginR` (etex.ch:3860): a right-to-left run starts here.
        Beginr => b"beginR" [pdftex, xetex],
        /// `\endR` (etex.ch:3862): the right-to-left run ends here.
        Endr => b"endR" [pdftex, xetex],
        /// `\showbox`: the box in a register, printed (tex.web:23714).
        Showbox => b"showbox",
        /// `\showlists`: the whole nest, printed (show_activities, tex.web:4394).
        Showlists => b"showlists",
        /// `\dump`: write the tables and stop (`stop`, tex.web:20471).  The
        /// interpreter only ends the run; the host writes the file.
        Dump => b"dump",
        /// LuaTeX's `\directlua` (luatex: `do_directlua`): a general text
        /// is the chunk, and what `tex.print` wrote is read back as input.
        /// The interpreter has no Lua of its own -- a host that wants one
        /// hands over a [`LuaSource`](crate::interp::LuaSource).
        Directlua => b"directlua" [luatex],
        /// LuaTeX's `\pdfvariable` (luatex: `variable_cmd`): names a
        /// backend variable such as `gentounicode` or `horigin`.
        Pdfvariable => b"pdfvariable" [luatex],
        /// LuaTeX's backend extension, feedback and DVI variable commands.
        Pdfextension => b"pdfextension" [luatex],
        Pdffeedback => b"pdffeedback" [luatex],
        Dviextension => b"dviextension" [luatex],
        Dvifeedback => b"dvifeedback" [luatex],
        Dvivariable => b"dvivariable" [luatex],
        /// LuaTeX's `\lastnamedcs` (luatex: `cs_name_cmd` chr 1): the
        /// control sequence the last `\ifcsname` tested.
        Lastnamedcs => b"lastnamedcs" [luatex],
        /// LuaTeX's `\luaescapestring` (luatex: `lua_escape_string_code`):
        /// a general text as characters, with what Lua reads specially
        /// inside a string literal escaped, ready to sit between quotes in
        /// a chunk.
        Luaescapestring => b"luaescapestring" [luatex],
        /// LuaTeX's ghost glyphs (kerning-only virtual characters).
        Leftghost => b"leftghost" [luatex],
        Rightghost => b"rightghost" [luatex],
        /// LuaTeX's paragraph local boxes.
        Localleftbox => b"localleftbox" [luatex],
        Localrightbox => b"localrightbox" [luatex],
        /// LuaTeX's immediate-assignment expansion commands.
        Immediateassignment => b"immediateassignment" [luatex],
        Immediateassigned => b"immediateassigned" [luatex],
        /// LuaTeX's Lua callback commands.
        Luafunction => b"luafunction" [luatex],
        Luabytecode => b"luabytecode" [luatex],
        Luadef => b"luadef" [luatex],
        Luafunctioncall => b"luafunctioncall" [luatex],
        Luabytecodecall => b"luabytecodecall" [luatex],
        Latelua => b"latelua" [luatex],
        Lateluafunction => b"lateluafunction" [luatex],
        /// LuaTeX's identity: `\luatexversion` is 122 for LuaTeX 1.22, and
        /// `\luatexrevision` is the character `0`.  Like `\directlua`,
        /// they exist only where a Lua does -- a pdfTeX run leaves them
        /// undefined, and packages probe for exactly that.
        Luatexversion => b"luatexversion" [luatex],
        Luatexrevision => b"luatexrevision" [luatex],
        /// LuaTeX's banner, format name and obsolete math option.
        Luatexbanner => b"luatexbanner" [luatex],
        Formatname => b"formatname" [luatex],
        Mathoption => b"mathoption" [luatex],
        /// LuaTeX's `\initcatcodetable` and `\savecatcodetable`
        /// (`maincontrol.c:636`): table `n` becomes the initial one, or a
        /// copy of the one in force.
        Initcatcodetable => b"initcatcodetable" [luatex],
        Savecatcodetable => b"savecatcodetable" [luatex],
        /// web2c's `\partokenname` (partoken.ch: new in TeX Live 2022):
        /// choose the control sequence emitted where TeX would insert
        /// `\par` (a blank line, a runaway recovery, ...).
        Partokenname => b"partokenname",
        /// LuaTeX's `\ifcondition` (commands.c, if_condition_code): a
        /// no-op flagged as an if-test, so a macro that expands to a real
        /// conditional can supply the test while branch skipping still
        /// counts this token as an opener.
        Ifcondition => b"ifcondition" [luatex],
        /// LuaTeX's `\toksapp` family (commands.c, combine_toks_cmd):
        /// append or prepend a braced token list to a token register, with
        /// the `e` form expanding the source and the `g`/`x` forms assigning
        /// globally.
        Toksapp => b"toksapp" [luatex],
        Etoksapp => b"etoksapp" [luatex],
        Tokspre => b"tokspre" [luatex],
        Etokspre => b"etokspre" [luatex],
        Gtoksapp => b"gtoksapp" [luatex],
        Xtoksapp => b"xtoksapp" [luatex],
        Gtokspre => b"gtokspre" [luatex],
        Xtokspre => b"xtokspre" [luatex],
        /// LuaTeX's `\scantextokens` (input_cmd chr 3): like
        /// `\scantokens` but the last line has no `\newlinechar` and an
        /// incomplete conditional at its end is not an EOF error.
        Scantextokens => b"scantextokens" [luatex],
        /// LuaTeX's `\begincsname` (cs_name_cmd chr 2): build the name and
        /// leave an undefined control sequence undefined.
        Begincsname => b"begincsname" [luatex],
        /// LuaTeX's `\csstring` (convert_cmd): the name of a control
        /// sequence without the escape character.
        Csstring => b"csstring" [luatex],
        /// LuaTeX's `\letcharcode` (let_cmd chr 3): give an active
        /// character the meaning of a token without changing its catcode.
        Letcharcode => b"letcharcode" [luatex],
    }
}

impl Primitive {
    /// The primitive with this name, if the table has one.
    #[must_use]
    pub fn from_name(name: &[u8]) -> Option<Primitive> {
        Self::ALL.iter().copied().find(|p| p.name() == name)
    }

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
    pub param_text: Rc<[Token]>,
    pub body: Rc<[Spanned]>,
    /// `\long`: the arguments may contain `\par`.
    pub long: bool,
    /// `\outer`: the macro may not appear in an argument (not enforced yet).
    pub outer: bool,
    /// `\protected`: the macro is not expanded inside another definition
    /// (etex.ch:2754).
    pub protected: bool,
}

impl Macro {
    /// The placeholder a freed slot holds: no parameters, no body.  Writing it
    /// drops the vectors the definition owned.
    fn empty() -> Self {
        Self {
            param_text: Rc::from([]),
            body: Rc::from([]),
            long: false,
            outer: false,
            protected: false,
        }
    }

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
    Catcode(u32, Catcode),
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
    /// Under xetex the two case tables are wider; `max_xetex` is the bound
    /// that `\def_code` applies there.
    #[must_use]
    pub const fn max(self) -> i32 {
        match self {
            Self::Lower | Self::Upper => 255,
            Self::SpaceFactor => 32_767,
            Self::Math => 32_768,
            Self::Delimiter => 16_777_215,
        }
    }

    /// The largest legal value under xetex (`xetex.web:27996`): a case
    /// mapping may name any scalar (`else n:=biggest_usv`), while the space
    /// factor keeps TeX's `@'77777` and the math tables their own bounds.
    #[must_use]
    pub const fn max_xetex(self) -> i32 {
        match self {
            Self::Lower | Self::Upper => BIGGEST_USV as i32,
            Self::SpaceFactor | Self::Math | Self::Delimiter => self.max(),
        }
    }

    /// The slot in the sparse part, for the three tables that are eight-bit
    /// under pdftex and scalar-keyed under xetex.  XeTeX keeps all five by
    /// scalar (`xetex.web:5654`); the math tables already keep theirs in
    /// `wide_math` and `wide_del`, in the packed layout, so they have no
    /// slot here.
    #[must_use]
    pub const fn wide_index(self) -> Option<usize> {
        match self {
            Self::Lower => Some(0),
            Self::Upper => Some(1),
            Self::SpaceFactor => Some(2),
            Self::Math | Self::Delimiter => None,
        }
    }

    /// What a scalar above 255 reads as when nothing has been assigned to
    /// it: the values INITEX gives the whole table (`xetex.web:5746-5749`
    /// sets `sf_code(k):=1000` for every scalar; the case tables start at
    /// zero and only the letters change).
    #[must_use]
    pub const fn wide_default(self) -> i32 {
        match self {
            Self::SpaceFactor => 1000,
            _ => 0,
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

/// How many code tables keep a sparse part above 255 under xetex: the two
/// case mappings and the space factor.  The math tables have their own
/// scalar-keyed maps, in XeTeX's packed layout.
pub const WIDE_CODES: usize = 3;

/// The largest Unicode Scalar Value (`biggest_usv`, xetex.web:622): the
/// bound on a character code where xetex addresses by scalar.
pub const BIGGEST_USV: u32 = 0x10_FFFF;

/// The mask of XeTeX's scalar field in a math or delimiter code (bits 0..20).
pub const CHAR_FIELD: u32 = 0x1F_FFFF;

/// The value xetex.web calls active_math_char: use the character's active
/// meaning.
pub const ACTIVE_MATH_CHAR: u32 = 0x1F_FFFF;

/// A fifteen-bit TeX math code packed into XeTeX's 32-bit layout: class in
/// bits 21..23, family in 24..31, character in 0..20.  A mathcode of hex 8000
/// for an active character becomes ACTIVE_MATH_CHAR.
#[must_use]
pub const fn pack_math_code(narrow: i32) -> u32 {
    let bits = narrow as u32;
    if bits == 0x8000 {
        return ACTIVE_MATH_CHAR;
    }
    let class = (bits >> 12) & 0x07;
    let family = (bits >> 8) & 0x0F;
    (class << 21) | (family << 24) | (bits & 0xFF)
}

prelum_macros::named_enum! {
    /// An integer parameter: the `int_par` region of the eqtb, which unlike a
    /// register has a fixed, named slot (`tex.web:5029`).
    ///
    /// The order is the order of `int_base+code` in `tex.web:4985`, so a slot
    /// number is a section of the source, not an accident of this file.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    @mask
    pub enum IntPar {
        Pretolerance => b"pretolerance",
        Tolerance => b"tolerance",
        LinePenalty => b"linepenalty",
        HyphenPenalty => b"hyphenpenalty",
        ExHyphenPenalty => b"exhyphenpenalty",
        ClubPenalty => b"clubpenalty",
        WidowPenalty => b"widowpenalty",
        DisplayWidowPenalty => b"displaywidowpenalty",
        BrokenPenalty => b"brokenpenalty",
        BinOpPenalty => b"binoppenalty",
        RelPenalty => b"relpenalty",
        PreDisplayPenalty => b"predisplaypenalty",
        PostDisplayPenalty => b"postdisplaypenalty",
        InterLinePenalty => b"interlinepenalty",
        DoubleHyphenDemerits => b"doublehyphendemerits",
        FinalHyphenDemerits => b"finalhyphendemerits",
        AdjDemerits => b"adjdemerits",
        Mag => b"mag",
        DelimiterFactor => b"delimiterfactor",
        Looseness => b"looseness",
        Time => b"time",
        Day => b"day",
        Month => b"month",
        Year => b"year",
        ShowBoxBreadth => b"showboxbreadth",
        ShowBoxDepth => b"showboxdepth",
        HBadness => b"hbadness",
        VBadness => b"vbadness",
        Pausing => b"pausing",
        TracingOnline => b"tracingonline",
        TracingMacros => b"tracingmacros",
        TracingStats => b"tracingstats",
        TracingParagraphs => b"tracingparagraphs",
        TracingPages => b"tracingpages",
        TracingOutput => b"tracingoutput",
        TracingLostChars => b"tracinglostchars",
        TracingCommands => b"tracingcommands",
        TracingRestores => b"tracingrestores",
        UCHyph => b"uchyph",
        OutputPenalty => b"outputpenalty",
        MaxDeadCycles => b"maxdeadcycles",
        /// `\deadcycles`: output routines that have run without a `\shipout`
        /// since the last one that shipped.  TeX keeps it outside the eqtb
        /// (`tex.web:1014`); here it is an ordinary integer parameter, which is
        /// what makes it readable and assignable.
        DeadCycles => b"deadcycles",
        /// `\insertpenalties`: insertions held over from the last page.  The page
        /// builder does not place insertions yet, so it stays zero
        /// (tex.web:1004).
        InsertPenalties => b"insertpenalties",
        HangAfter => b"hangafter",
        FloatingPenalty => b"floatingpenalty",
        GlobalDefs => b"globaldefs",
        Fam => b"fam",
        EscapeChar => b"escapechar",
        DefaultHyphenchar => b"defaulthyphenchar",
        DefaultSkewchar => b"defaultskewchar",
        NewLineChar => b"newlinechar",
        Language => b"language",
        LeftHyphenMin => b"lefthyphenmin",
        RightHyphenMin => b"righthyphenmin",
        HoldingInserts => b"holdinginserts",
        ErrorContextLines => b"errorcontextlines",
        /// `\badness`.  Not an `int_par` in `tex.web` (it is a `last_item`),
        /// but this engine keeps it in the table so trip.tex line 20 can read it
        /// before a paragraph exists (spec/interp.allium, P3).
        Badness => b"badness",
        /// `\prevgraf`.  Like `\prevdepth` it belongs to the current level, so
        /// `push_nest` saves the enclosing value and `pop_nest` restores it
        /// (tex.web:4333).
        PrevGraf => b"prevgraf",
        /// pdfTeX's `\pdfoutput` (`pdftex.web:5683`): 1 when the run writes
        /// PDF, 0 when it writes DVI.  Not an `int_par` in `pdftex.web` -- it
        /// sits in the pdfTeX integer region -- but `primitive("pdfoutput",
        /// assign_int,...)` (pdftex.web:6071) makes it an ordinary integer
        /// there, assignable and restored by a group, which is what this table
        /// gives it.  The value is `expand::PDFOUTPUT`.
        Pdfoutput => b"pdfoutput" [pdftex],
        /// LuaTeX's `\outputmode` (luatex: `output_mode`): 0 for DVI,
        /// 1 for PDF.  It is an assignable integer, not a read-only last
        /// item.
        Outputmode => b"outputmode" [luatex],
        /// e-TeX's tracing switches (`etex.ch:3140`).  The engine performs no
        /// tracing of its own for these, but they are `assign_int`
        /// primitives that LaTeX and expl3 probe for, so they must exist and
        /// keep their value: `\tracingassigns` is 0 unless a document sets
        /// it, and nothing reads it here.
        TracingAssigns => b"tracingassigns",
        TracingGroups => b"tracinggroups",
        TracingIfs => b"tracingifs",
        TracingNesting => b"tracingnesting",
        TracingScanTokens => b"tracingscantokens",
        /// XeTeX's switch that turns a missing font into a silent null font
        /// (xetex web, line 30400) and pdfTeX's switch for `\primitive`
        /// (pdftex web, line 27698).
        SuppressFontNotFoundError => b"suppressfontnotfounderror" [xetex, luatex],
        IgnorePrimitiveError => b"ignoreprimitiveerror",        /// LuaTeX's `\catcodetable`: an integer parameter that names the
        /// table in force (`assign_int_cmd`, `int_base+cat_code_table_code`).
        /// Assigning it switches; a group that restores it switches back,
        /// because the value is what the scanner reads.
        Catcodetable => b"catcodetable" [luatex],
        /// pdfTeX's PDF output configuration integers
        /// (`pdftex.web:5684-5704`): compression levels, number precision,
        /// image/PK resolutions and the produced PDF version.  The initial
        /// values are pdfTeX's `@<Initialize table entries...@>`
        /// (`pdftex.web:15127-15136`); `pdftexconfig.tex` overrides them for
        /// a PDF-producing format.
        PdfCompressLevel => b"pdfcompresslevel" [pdftex],
        PdfObjCompressLevel => b"pdfobjcompresslevel" [pdftex],
        PdfInfoOmitDate => b"pdfinfoomitdate" [pdftex],
        PdfSuppressPtexInfo => b"pdfsuppressptexinfo" [pdftex],
        PdfDecimalDigits => b"pdfdecimaldigits" [pdftex],
        PdfImageResolution => b"pdfimageresolution" [pdftex],
        PdfPkResolution => b"pdfpkresolution" [pdftex],
        PdfMajorVersion => b"pdfmajorversion" [pdftex],
        PdfMinorVersion => b"pdfminorversion" [pdftex],
        /// pdfTeX's PDF backend switches and limits (`pdftex.web:5686-5719`).
        /// `\pdfoptionpdfminorversion` is bound to `PdfMinorVersion` as an
        /// alias in `with_personality`, because pdfTeX gives both names the
        /// same `pdf_minor_version_code`.
        PdfMoveChars => b"pdfmovechars" [pdftex],
        PdfUniqueResName => b"pdfuniqueresname" [pdftex],
        PdfOptionAlwaysUsePdfPageBox => b"pdfoptionalwaysusepdfpagebox" [pdftex],
        PdfOptionPdfInclusionErrorLevel => b"pdfoptionpdfinclusionerrorlevel" [pdftex],
        PdfForcePageBox => b"pdfforcepagebox" [pdftex],
        PdfPageBox => b"pdfpagebox" [pdftex],
        PdfInclusionErrorLevel => b"pdfinclusionerrorlevel" [pdftex],
        PdfGamma => b"pdfgamma" [pdftex],
        PdfImageGamma => b"pdfimagegamma" [pdftex],
        PdfImageHicolor => b"pdfimagehicolor" [pdftex],
        PdfImageApplyGamma => b"pdfimageapplygamma" [pdftex],
        PdfTracingFonts => b"pdftracingfonts" [pdftex],
        PdfGenToUnicode => b"pdfgentounicode" [pdftex],
        PdfDraftMode => b"pdfdraftmode" [pdftex],
        PdfInclusionCopyFont => b"pdfinclusioncopyfonts" [pdftex],
        PdfSuppressWarningDupDest => b"pdfsuppresswarningdupdest" [pdftex],
        PdfSuppressWarningDupMap => b"pdfsuppresswarningdupmap" [pdftex],
        PdfSuppressWarningPageGroup => b"pdfsuppresswarningpagegroup" [pdftex],
        PdfOmitCharSet => b"pdfomitcharset" [pdftex],
        PdfOmitInfoDict => b"pdfomitinfodict" [pdftex],
        PdfOmitProcSet => b"pdfomitprocset" [pdftex],
        PdfPtexUseUnderscore => b"pdfptexuseunderscore" [pdftex],
        /// pdfTeX's micro-typography switches (`pdftex.web:5932-5937`):
        /// `\pdfadjustspacing`, `\pdfprotrudechars`,
        /// `\pdfadjustinterwordglue`, `\pdfprependkern`,
        /// `\pdfappendkern`.  They are assignable integers; the package
        /// setup reads them back and the typesetter stores their values.
        Pdfadjustspacing => b"pdfadjustspacing" [pdftex],
        Pdfprotrudechars => b"pdfprotrudechars" [pdftex],
        Pdfadjustinterwordglue => b"pdfadjustinterwordglue" [pdftex],
        Pdfprependkern => b"pdfprependkern" [pdftex],
        Pdfappendkern => b"pdfappendkern" [pdftex],
        /// e-TeX's TeX-XeT switch (etex.ch:3847): positive enables the
        /// direction directives.  The value is stored and the directives are
        /// gated on it (see `Beginl` and its relatives).
        TeXXeTstate => b"TeXXeTstate" [pdftex, xetex],
        /// XeTeX's integer state variables (xetex.web:31930-31951).  They are
        /// assign_int primitives: a package that writes one and reads it back
        /// sees the value it wrote, a group restores it, and \ifdefined finds
        /// the name.  Nothing acts on them yet, which is honest: the features
        /// they switch on are not implemented, but the switch itself is state,
        /// not a lie.
        XeTeXupwardsMode => b"XeTeXupwardsmode" [xetex],
        XeTeXuseGlyphMetrics => b"XeTeXuseglyphmetrics" [xetex],
        XeTeXinterCharTokenState => b"XeTeXinterchartokenstate" [xetex],
        XeTeXdashBreakState => b"XeTeXdashbreakstate" [xetex],
        XeTeXinputNormalization => b"XeTeXinputnormalization" [xetex],
        XeTeXtracingFonts => b"XeTeXtracingfonts" [xetex],
        XeTeXinterwordSpaceShaping => b"XeTeXinterwordspaceshaping" [xetex],
        XeTeXgenerateActualText => b"XeTeXgenerateactualtext" [xetex],
        XeTeXhyphenatableLength => b"XeTeXhyphenatablelength" [xetex],
        /// The two named TeX integer parameters XeTeX adds beside the state
        /// variables.  They are not read by the line breaker here, but their
        /// values are the document's.
        XeTeXlinebreakPenalty => b"XeTeXlinebreakpenalty" [xetex],
        XeTeXprotrudeChars => b"XeTeXprotrudechars" [xetex],
        /// e-TeX's `\lastlinefit` (`primitive("lastlinefit",assign_int,
        /// int_base+last_line_fit_code)`, etex.ch:3275): how much of the
        /// previous line's glue adjustment the last line inherits, in
        /// thousandths.  The paragraph breaker reads it (etex.ch:6141).
        LastLineFit => b"lastlinefit",
        /// e-TeX's `\savingvdiscards` (etex.ch:3277): positive makes the
        /// glue, kerns and penalties that the page builder or `\vsplit`
        /// remove from the top of a vertical list collect into the lists
        /// `\pagediscards` and `\splitdiscards` read (etex.ch:6301).
        SavingVdiscards => b"savingvdiscards",
        /// e-TeX's `\savinghyphcodes` (etex.ch:3279): positive makes
        /// `\patterns` store the `\lccode` values in force with the
        /// patterns, and hyphenation then uses those instead of the ones in
        /// force at paragraph time (etex.ch:6230).
        SavingHyphcodes => b"savinghyphcodes",
        /// web2c's `\showstream` (showstream.ch): the write stream that
        /// `\show`, `\showbox`, `\showlists`, `\showthe` and the e-TeX
        /// show commands print to.  A number in 0..=15 that names an open
        /// stream redirects the output there; -1 (the default), 16 and
        /// above, or a closed stream leave it on the normal transcript.
        ShowStream => b"showstream",
        /// web2c's `\tracingstacklevels` (tracingstacklevels.ch): when
        /// positive, macro and input traces carry the input stack depth as
        /// a `~...` prefix, and expansion is abbreviated at or beyond this
        /// level.
        TracingStackLevels => b"tracingstacklevels",
        /// web2c's `\partokencontext` (partoken.ch): where TeX emits an
        /// automatic paragraph-ending token instead of calling `end_graf`
        /// directly.  0 is classic TeX; 1 adds the end of `\vbox`,
        /// `\vtop` and `\vcenter`; 2 adds `\noalign`, `\vadjust`,
        /// `\output`, `\insert` and `\valign`.
        PartokenContext => b"partokencontext",
        /// LuaTeX's error-suppression switches (commands.c,
        /// suppress_*_error_code): each is an assignable integer whose
        /// non-zero value hides one class of error.
        SuppressLongError => b"suppresslongerror" [luatex],
        SuppressOuterError => b"suppressoutererror" [luatex],
        SuppressMathParError => b"suppressmathparerror" [luatex],
        SuppressIfcsnameError => b"suppressifcsnameerror" [luatex],
        SuppressPrimitiveError => b"suppressprimitiveerror" [luatex],
        // LuaTeX's integer parameters and direction codes.  They are stored
        // state (assign_int/assign_dir); the features that read them land
        // with their gates.
        Adjustspacing => b"adjustspacing" [luatex],
        Automatichyphenmode => b"automatichyphenmode" [luatex],
        Automatichyphenpenalty => b"automatichyphenpenalty" [luatex],
        Breakafterdirmode => b"breakafterdirmode" [luatex],
        Compoundhyphenmode => b"compoundhyphenmode" [luatex],
        Discretionaryligaturemode => b"discretionaryligaturemode" [luatex],
        Draftmode => b"draftmode" [luatex],
        Exceptionpenalty => b"exceptionpenalty" [luatex],
        Explicithyphenpenalty => b"explicithyphenpenalty" [luatex],
        Fixupboxesmode => b"fixupboxesmode" [luatex],
        Glyphdimensionsmode => b"glyphdimensionsmode" [luatex],
        Hyphenationbounds => b"hyphenationbounds" [luatex],
        Hyphenpenaltymode => b"hyphenpenaltymode" [luatex],
        Localbrokenpenalty => b"localbrokenpenalty" [luatex],
        Localinterlinepenalty => b"localinterlinepenalty" [luatex],
        Luacopyinputnodes => b"luacopyinputnodes" [luatex],
        Mathdefaultsmode => b"mathdefaultsmode" [luatex],
        Mathdelimitersmode => b"mathdelimitersmode" [luatex],
        Mathdisplayskipmode => b"mathdisplayskipmode" [luatex],
        Mathemptydisplaymode => b"mathemptydisplaymode" [luatex],
        Matheqdirmode => b"matheqdirmode" [luatex],
        Matheqnogapstep => b"matheqnogapstep" [luatex],
        Mathflattenmode => b"mathflattenmode" [luatex],
        Mathitalicsmode => b"mathitalicsmode" [luatex],
        Mathlargeoperatormode => b"mathlargeoperatormode" [luatex],
        Mathnolimitsmode => b"mathnolimitsmode" [luatex],
        Mathpenaltiesmode => b"mathpenaltiesmode" [luatex],
        Mathrulesfam => b"mathrulesfam" [luatex],
        Mathrulesmode => b"mathrulesmode" [luatex],
        Mathrulethicknessmode => b"mathrulethicknessmode" [luatex],
        Mathscriptboxmode => b"mathscriptboxmode" [luatex],
        Mathscriptcharmode => b"mathscriptcharmode" [luatex],
        Mathscriptsmode => b"mathscriptsmode" [luatex],
        Mathsurroundmode => b"mathsurroundmode" [luatex],
        Nokerns => b"nokerns" [luatex],
        Noligs => b"noligs" [luatex],
        Nospaces => b"nospaces" [luatex],
        Outputbox => b"outputbox" [luatex],
        Prebinoppenalty => b"prebinoppenalty" [luatex],
        Predisplaygapfactor => b"predisplaygapfactor" [luatex],
        Prerelpenalty => b"prerelpenalty" [luatex],
        Protrudechars => b"protrudechars" [luatex],
        Shapemode => b"shapemode" [luatex],
        Synctex => b"synctex",
        Tracingfonts => b"tracingfonts",
        Variablefam => b"variablefam" [luatex],
        Bodydir => b"bodydir" [luatex],
        Linedir => b"linedir" [luatex],
        Mathdir => b"mathdir" [luatex],
        Pagedir => b"pagedir" [luatex],
        Pardir => b"pardir" [luatex],
        Textdir => b"textdir" [luatex],
        Bodydirection => b"bodydirection" [luatex],
        Linedirection => b"linedirection" [luatex],
        Mathdirection => b"mathdirection" [luatex],
        Pagedirection => b"pagedirection" [luatex],
        Pardirection => b"pardirection" [luatex],
        Textdirection => b"textdirection" [luatex],
        Boxdir => b"boxdir" [luatex],
        Boxdirection => b"boxdirection" [luatex],
    }
}

impl IntPar {
    /// Whether the parameter is a `last_item` rather than a place.  TeX
    /// keeps `\\badness` in the `last_item` command, which is forbidden in
    /// every mode when it is used as a command (tex.web:8446, 20430); it is
    /// only a value, read by a scanner.
    #[must_use]
    pub const fn is_last_item(self) -> bool {
        matches!(self, Self::Badness)
    }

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
            Self::EscapeChar => 92,
            Self::Time => 720,
            Self::Day => 4,
            Self::Month => 7,
            Self::Year => 1776,
            Self::Pdfoutput => crate::expand::PDFOUTPUT,
            // XeTeX_hyphenatable_length:=63 at startup (xetex.web:34278),
            // for compatibility with plain TeX six-letter words.
            Self::XeTeXhyphenatableLength => 63,
            // showstream.ch: "assign a default value since it's not the
            // normal 0" -- -1 means the normal terminal/log transcript.
            Self::ShowStream => -1,
            // pdfTeX's own defaults (`pdftex.web:15127-15136`); iniTeX sets
            // these, and `pdftexconfig.tex` overrides them for a format.
            Self::PdfCompressLevel => 9,
            Self::PdfDecimalDigits => 3,
            Self::PdfImageResolution => 72,
            Self::PdfMajorVersion => 1,
            Self::PdfMinorVersion => 4,
            // pdfTeX's image gamma configuration (`pdftex.web:15136-15138`).
            Self::PdfGamma => 1000,
            Self::PdfImageGamma => 2200,
            Self::PdfImageHicolor => 1,
            _ => 0,
        }
    }
}

/// How many integer parameters exist: the 54 of `tex.web`, plus `\badness`
/// (a `last_item` there), `\deadcycles` (a page integer there) and pdfTeX's
/// `\pdfoutput`.
pub const INT_PARS: usize = IntPar::ALL.len();

prelum_macros::named_enum! {
    /// A dimension parameter: the `dimen_par` region (`tex.web:5323`), in the
    /// order of `dimen_base+code`.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    @mask
    pub enum DimenPar {
        ParIndent => b"parindent",
        MathSurround => b"mathsurround",
        LineSkipLimit => b"lineskiplimit",
        HSize => b"hsize",
        VSize => b"vsize",
        MaxDepth => b"maxdepth",
        SplitMaxDepth => b"splitmaxdepth",
        BoxMaxDepth => b"boxmaxdepth",
        HFuzz => b"hfuzz",
        VFuzz => b"vfuzz",
        DelimiterShortfall => b"delimitershortfall",
        NullDelimiterSpace => b"nulldelimiterspace",
        ScriptSpace => b"scriptspace",
        PreDisplaySize => b"predisplaysize",
        DisplayWidth => b"displaywidth",
        DisplayIndent => b"displayindent",
        OverfullRule => b"overfullrule",
        HangIndent => b"hangindent",
        HOffset => b"hoffset",
        VOffset => b"voffset",
        EmergencyStretch => b"emergencystretch",
        /// `\prevdepth`: the depth of the last box in the current vertical list.
        /// TeX keeps it in the nest (`push_nest`, tex.web:4335); here it is a
        /// dimension parameter, and the interpreter saves it when it pushes a
        /// list and restores it when it pops one.
        Prevdepth => b"prevdepth",
        /// `\pdfpagewidth` and `\pdfpageheight` (pdftex.web:6405): the page
        /// size of the PDF output.  Zero means "the page box plus the
        /// margins", and the DVI writer ignores them, but `\pdflastypos`
        /// measures from the top of this page, so the value is read there.
        PdfPageWidth => b"pdfpagewidth" [pdftex, xetex],
        PdfPageHeight => b"pdfpageheight" [pdftex, xetex],
        /// pdfTeX's `\pdfhorigin` and `\pdfvorigin`
        /// (`pdftex.web:6260-6261`): the DVI page origin offset from the
        /// upper-left corner of the paper, one inch by default.
        PdfHOrigin => b"pdfhorigin" [pdftex],
        PdfVOrigin => b"pdfvorigin" [pdftex],
        PdfLinkMargin => b"pdflinkmargin" [pdftex],
        PdfDestMargin => b"pdfdestmargin" [pdftex],
        /// pdfTeX's pixel size and line-height overrides
        /// (`pdftex.web:6267-6271`, `6413-6425`).  The line heights default
        /// to `ignore_depth` and mean "leave the packed height alone" until
        /// a document sets them.
        PdfPxDim => b"pdfpxdimen" [pdftex],
        PdfThreadMargin => b"pdfthreadmargin" [pdftex],
        PdfIgnoredDimen => b"pdfignoreddimen" [pdftex],
        PdfFirstLineHeight => b"pdffirstlineheight" [pdftex],
        PdfLastLineDepth => b"pdflastlinedepth" [pdftex],
        PdfEachLineHeight => b"pdfeachlineheight" [pdftex],
        PdfEachLineDepth => b"pdfeachlinedepth" [pdftex],
        Pagebottomoffset => b"pagebottomoffset" [luatex],
        Pageheight => b"pageheight" [luatex],
        Pageleftoffset => b"pageleftoffset" [luatex],
        Pagerightoffset => b"pagerightoffset" [luatex],
        Pagetopoffset => b"pagetopoffset" [luatex],
        Pagewidth => b"pagewidth" [luatex],
        Pxdimen => b"pxdimen" [luatex],
    }
}

impl DimenPar {
    /// The slot in the parameter array.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The value iniTeX gives the parameter.  Every one is zero except
    /// `\prevdepth`, which is "nothing here yet" (tex.web:4832).
    ///
    /// iniTeX fills the tables and stops: the values a document expects —
    /// `\maxdepth` 4pt, `\delimitershortfall` 5pt — are plain.tex's, and
    /// [`Interpreter::plain`](crate::Interpreter::plain) is where they are.
    #[must_use]
    pub const fn initial(self) -> i32 {
        match self {
            Self::Prevdepth => crate::interp::IGNORE_DEPTH,
            // `1 true in`: one inch in scaled points as `pdftexconfig.tex`
            // sets both origins for a PDF-producing format.  Raw pdfTeX's
            // `(one_hundred_inch + 50) div 100` (pdftex.web:15128) rounds to
            // 4_736_287; TeX's `1in` unit and the format configuration are
            // 4_736_286, which is what LaTeX's shipout origins expect.
            Self::PdfHOrigin | Self::PdfVOrigin => 4_736_286,
            // `one_bp` (pdftex.web:15809).
            Self::PdfPxDim => 65_782,
            Self::PdfIgnoredDimen
            | Self::PdfFirstLineHeight
            | Self::PdfLastLineDepth
            | Self::PdfEachLineHeight
            | Self::PdfEachLineDepth => crate::interp::IGNORE_DEPTH,
            _ => 0,
        }
    }
}

/// How many dimension parameters exist (`dimen_pars`, `tex.web:5323`).
pub const DIMEN_PARS: usize = DimenPar::ALL.len();

prelum_macros::named_enum! {
    /// A glue parameter: the `glue_par` region (`tex.web:4600`), in the order of
    /// `glue_base+code`.  The last three hold muglue, whose numbers are in mu
    /// rather than points (spec/muglue.allium).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    @mask
    pub enum GluePar {
        LineSkip => b"lineskip",
        BaselineSkip => b"baselineskip",
        ParSkip => b"parskip",
        AboveDisplaySkip => b"abovedisplayskip",
        BelowDisplaySkip => b"belowdisplayskip",
        AboveDisplayShortSkip => b"abovedisplayshortskip",
        BelowDisplayShortSkip => b"belowdisplayshortskip",
        LeftSkip => b"leftskip",
        RightSkip => b"rightskip",
        TopSkip => b"topskip",
        SplitTopSkip => b"splittopskip",
        TabSkip => b"tabskip",
        SpaceSkip => b"spaceskip",
        XSpaceSkip => b"xspaceskip",
        ParFillSkip => b"parfillskip",
        ThinMuSkip => b"thinmuskip",
        MedMuSkip => b"medmuskip",
        ThickMuSkip => b"thickmuskip",
        /// XeTeX's \XeTeXlinebreakskip (xetex.web:5573): the glue its
        /// locale-aware line breaker inserts.  Nothing breaks lines that way
        /// yet, so the value is only stored and returned.
        XeTeXLinebreakSkip => b"XeTeXlinebreakskip" [xetex],
        Mathsurroundskip => b"mathsurroundskip" [luatex],
    }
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

    /// The value iniTeX gives the parameter, which is zero.
    ///
    /// A document that has not loaded a format has no \baselineskip, no
    /// \parfillskip and no \topskip; plain.tex is what gives them their
    /// values, and [`Interpreter::plain`](crate::Interpreter::plain) stands
    /// in for it until there is a format to load.
    #[must_use]
    pub const fn initial(self) -> Glue {
        normal_glue(0, 0, 0)
    }
}

/// How many glue parameters exist: 15 in points and 3 in mu.
pub const GLUE_PARS: usize = GluePar::ALL.len();

prelum_macros::named_enum! {
    /// A token parameter: the ten fixed token-list slots of region 4
    /// (`local_base`..`toks_base-1`, `tex.web:4720`).  They are assigned like
    /// `\toks` registers but have a name instead of a number, and the paragraph
    /// builder and the page builder read them.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    @mask
    pub enum ToksPar {
        Output => b"output",
        EveryPar => b"everypar",
        EveryMath => b"everymath",
        EveryDisplay => b"everydisplay",
        EveryHbox => b"everyhbox",
        EveryVbox => b"everyvbox",
        EveryJob => b"everyjob",
        /// e-TeX's `\everyeof` (`etex.ch:3162`): tokens inserted when a file
        /// ends.  expl3 keeps a hook there; nothing in this engine inserts
        /// them yet, but the parameter exists so the hook can be stored.
        EveryEof => b"everyeof",
        EveryCr => b"everycr",
        ErrHelp => b"errhelp",
        /// `\topmark`: the last mark on the page before this one (tex.web:1232).
        TopMark => b"topmark",
        /// `\firstmark`: the first mark on the page being shipped.
        FirstMark => b"firstmark",
        /// `\botmark`: the last mark on the page being shipped.
        BotMark => b"botmark",
        /// `\splitfirstmark`: the first mark of the last `\vsplit`.
        SplitFirstMark => b"splitfirstmark",
        /// `\splitbotmark`: the last mark of the last `\vsplit`.
        SplitBotMark => b"splitbotmark",
        /// pdfTeX's token-list page parameters (`pdftex.web:5479-5483`).
        PdfPagesAttr => b"pdfpagesattr" [pdftex],
        PdfPageAttr => b"pdfpageattr" [pdftex],
        PdfPageResources => b"pdfpageresources" [pdftex],
        /// pdfTeX's `\pdfpkmode` token list (`pdftex.web:5485`).
        PdfPkMode => b"pdfpkmode" [pdftex],
        /// LuaTeX's `\pdfvariable` token-list backend variables.  The
        /// names are internal aliases; LuaTeX reaches them through
        /// `\pdfvariable <keyword>`, not as primitives.
        PdfVariableXFormAttr => b"prelum@pdfvariable@xformattr" [pdftex],
        PdfVariableXFormResources => b"prelum@pdfvariable@xformresources" [pdftex],
        PdfVariablePkMode => b"prelum@pdfvariable@pkmode" [pdftex],
        PdfVariableTrailerId => b"prelum@pdfvariable@trailerid" [pdftex],
    }
}

impl ToksPar {
    /// The slot in the parameter array.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// How many token parameters exist (`every_cr_loc-local_base+1`, `tex.web:4727`).
pub const TOKS_PARS: usize = ToksPar::ALL.len();

/// The five mark values e-TeX keeps for each mark class (etex.ch:5807).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkKind {
    /// `\topmark`: the mark in force at the previous page break.
    Top,
    /// `\firstmark`: the first mark of the page being shipped.
    First,
    /// `\botmark`: the last mark of the page being shipped.
    Bot,
    /// `\splitfirstmark`: the first mark of the last `\vsplit`.
    SplitFirst,
    /// `\splitbotmark`: the last mark of the last `\vsplit`.
    SplitBot,
}

impl MarkKind {
    /// All five mark values, in e-TeX's `cur_mark` order
    /// (`top_mark_code`..`split_bot_mark_code`, tex.web:7864).
    pub const ALL: [Self; 5] = [
        Self::Top,
        Self::First,
        Self::Bot,
        Self::SplitFirst,
        Self::SplitBot,
    ];

    /// The class-0 token parameter slot q, e-TeX's `cur_mark[t]`
    /// (tex.web:7869).
    #[must_use]
    pub const fn toks_par(self) -> ToksPar {
        match self {
            Self::Top => ToksPar::TopMark,
            Self::First => ToksPar::FirstMark,
            Self::Bot => ToksPar::BotMark,
            Self::SplitFirst => ToksPar::SplitFirstMark,
            Self::SplitBot => ToksPar::SplitBotMark,
        }
    }
}

/// The current marks of one non-zero mark class (etex.ch:5807).
///
/// `None` is a null token-list pointer, while `Some(Vec::new())` is a
/// non-null empty token list.  e-TeX distinguishes the two when moving
/// `bot_mark` to `top_mark` at `fire_up` (etex.ch:5867): an empty token list
/// is discarded there, while a missing mark does nothing.  Queries render
/// both as empty tokens.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct MarkClassState {
    pub top: Option<Vec<Spanned>>,
    pub first: Option<Vec<Spanned>>,
    pub bot: Option<Vec<Spanned>>,
    pub split_first: Option<Vec<Spanned>>,
    pub split_bot: Option<Vec<Spanned>>,
}

impl MarkClassState {
    /// One of the five mark values, as a nullable token list.
    #[must_use]
    pub fn value(&self, kind: MarkKind) -> &Option<Vec<Spanned>> {
        match kind {
            MarkKind::Top => &self.top,
            MarkKind::First => &self.first,
            MarkKind::Bot => &self.bot,
            MarkKind::SplitFirst => &self.split_first,
            MarkKind::SplitBot => &self.split_bot,
        }
    }

    /// One of the five mark values, mutably.
    pub fn value_mut(&mut self, kind: MarkKind) -> &mut Option<Vec<Spanned>> {
        match kind {
            MarkKind::Top => &mut self.top,
            MarkKind::First => &mut self.first,
            MarkKind::Bot => &mut self.bot,
            MarkKind::SplitFirst => &mut self.split_first,
            MarkKind::SplitBot => &mut self.split_bot,
        }
    }

    /// Whether the class holds no mark at all and can be dropped.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.top.is_none()
            && self.first.is_none()
            && self.bot.is_none()
            && self.split_first.is_none()
            && self.split_bot.is_none()
    }
}

/// The marks a page contributes, per class: `(first, bot)`.
pub(crate) type PageMarkMap = BTreeMap<u16, (Option<Vec<Spanned>>, Option<Vec<Spanned>>)>;

/// The first and last mark of a `\vsplit` head, per class.
pub(crate) type SplitMarkMap = BTreeMap<u16, (Vec<Spanned>, Vec<Spanned>)>;

/// How many math families each of the three tables holds (`tex.web:4745`).
/// XeTeX (and LuaTeX) keep 256 math families (`number_math_families`,
/// xetex.web:631); pdfTeX has TeX82's 16.
pub const MATH_FAMILIES: usize = 256;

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

impl Interaction {
    /// The number `\interactionmode` reads and writes: 0 is batch, 1 is
    /// nonstop, 2 is scroll and 3 is errorstop (pdftex.web:37756).
    #[must_use]
    pub const fn index(self) -> u8 {
        match self {
            Self::Batch => 0,
            Self::Nonstop => 1,
            Self::Scroll => 2,
            Self::ErrorStop => 3,
        }
    }

    /// The mode a `\interactionmode` value names, or `None` when it is
    /// outside 0 to 3.
    #[must_use]
    pub const fn from_index(n: i32) -> Option<Self> {
        match n {
            0 => Some(Self::Batch),
            1 => Some(Self::Nonstop),
            2 => Some(Self::Scroll),
            3 => Some(Self::ErrorStop),
            _ => None,
        }
    }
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

/// Which e-TeX penalty array a primitive reads or writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PenaltyArray {
    Interline,
    Club,
    Widow,
    DisplayWidow,
}

impl PenaltyArray {
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Interline => 0,
            Self::Club => 1,
            Self::Widow => 2,
            Self::DisplayWidow => 3,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static [u8] {
        match self {
            Self::Interline => b"interlinepenalties",
            Self::Club => b"clubpenalties",
            Self::Widow => b"widowpenalties",
            Self::DisplayWidow => b"displaywidowpenalties",
        }
    }
}

/// One entry on the save stack.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Save {
    /// A save a later global assignment made void (`supersede`).  The entry
    /// stays on the stack so that the indices in `boundaries` keep pointing
    /// at the right places, but `end_group` has nothing to restore for it.
    /// The slot is kept so that `\tracingrestores` can print TeX's
    /// `{retaining ...}` line (tex.web:6080).
    Nothing(SaveKey),
    /// The meaning, and the level it was set at (`eq_level`, tex.web:5975).
    Meaning(Cs, Meaning, u16),
    Catcode(u32, Catcode),
    Endlinechar(Option<u8>),
    Count(u16, i32, u16),
    Dimen(u16, i32, u16),
    IntPar(IntPar, i32, u16),
    Code(Code, u8, i32),
    /// A wide math code keyed by scalar: the old value, or None when the
    /// scalar had no entry and the dense table's initial value applies.
    WideMath(u32, Option<u32>),
    /// A wide delimiter code keyed by scalar, with the same None rule.
    WideDelimiter(u32, Option<u32>),
    /// A case-table or space-factor entry above 255, with the same None rule:
    /// None means the scalar had no entry and `wide_default` applies.
    WideCode(Code, u32, Option<i32>),
    /// An inter-character token list: the pair key and the old list.
    InterCharToks(u32, Option<Vec<Spanned>>),
    /// Beginning of a group's sparse-array save chain (`restore_sa`,
    /// etex.ch:5967): the main stack entry remembers where the enclosing
    /// chain ended and the level it belonged to.
    SparseStart { prev_len: usize, prev_level: u16 },
    Toks(u16, Vec<Spanned>, u32, u16),
    Skip(u16, Glue, u32, u16),
    MuSkip(u16, Glue, u32, u16),
    DimenPar(DimenPar, i32, u16),
    GluePar(GluePar, Glue, u32),
    ToksPar(ToksPar, Vec<Spanned>),
    /// `\parshape` (tex.web:23285): the shape is a pointer in TeX, so the
    /// assignment saves the old one and a group restores it.
    ParShape(Vec<(Scaled, Scaled)>),
    /// One of e-TeX's penalty arrays, and the old one.
    PenaltyArray(PenaltyArray, Vec<i32>),
    MathFont(MathSize, u8, i32),
    CurFont(u16),
    Box(u16, Option<Node>, u16),
}

/// Which eqtb slot a save stack entry belongs to, without the value.
///
/// `end_group` reports one of these per slot it touches, so that the
/// interpreter can print `{restoring \x=...}` when `\tracingrestores`
/// is positive (`restore_trace`, tex.web:6095).  A save entry is what TeX
/// prints, and TeX makes at most one save entry per slot per group
/// (`eq_save`, tex.web:5995); this port pushes one per assignment, so the
/// reporter collapses repeats to the slot's first entry in the group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SaveKey {
    Meaning(Cs),
    Catcode(u32),
    Endlinechar,
    Count(u16),
    Dimen(u16),
    IntPar(IntPar),
    Code(Code, u8),
    Toks(u16),
    Skip(u16),
    MuSkip(u16),
    DimenPar(DimenPar),
    GluePar(GluePar),
    ToksPar(ToksPar),
    ParShape,
    PenaltyArray(PenaltyArray),
    MathFont(MathSize, u8),
    CurFont,
    Box(u16),
}

/// One `{restoring ...}` or `{retaining ...}` line, waiting for the
/// interpreter to render it with the restored value.
#[derive(Clone, Debug)]
pub struct RestoreEvent {
    pub key: SaveKey,
    /// `retaining`: a global assignment after the save kept its value, so
    /// the save gives way instead of being restored (`restore_trace(p,
    /// "retaining")`, tex.web:6080).
    pub retained: bool,
}

/// A value captured while an assignment is being made, in the shape
/// `show_eqtb` needs.  The eqtb keeps this so the interpreter can print
/// `{changing ...}` with the *old* value after the table already holds the
/// new one (`assign_trace`, etex.ch:6017).
#[derive(Clone, Debug)]
pub enum AssignValue {
    /// The meaning, plus a copy of the macro body when the meaning is a
    /// macro: the old body is released by the assignment and its slot may be
    /// reused before the transcript is written.
    Meaning(Meaning, Option<Macro>),
    Catcode(u32),
    Endlinechar(i32),
    Count(i32),
    Dimen(i32),
    IntPar(i32),
    Code(i32),
    Toks(Vec<Spanned>),
    Skip(Glue),
    MuSkip(Glue),
    DimenPar(i32),
    GluePar(Glue),
    ToksPar(Vec<Spanned>),
    /// `show_eqtb` prints only how many lines the shape has.
    ParShape(usize),
    /// A penalty array and how many entries it has.
    PenaltyArray(PenaltyArray, usize, i32),
    MathFont(u16),
    CurFont(u16),
    Box(Option<Node>),
}

/// The word an assignment puts in front of the slot: `changing`,
/// `globally changing`, `into`, or `reassigning` (`show_sa`, etex.ch:5365).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AssignVerb {
    Changing,
    GloballyChanging,
    Into,
    Reassigning,
}

/// One `{changing ...}`/`{into ...}` line, waiting for the interpreter to
/// render it.  The eqtb reports what happened rather than printing, because
/// the names and token lists can only be printed with the lexer.
#[derive(Clone, Debug)]
pub struct AssignEvent {
    pub key: SaveKey,
    pub verb: AssignVerb,
    pub value: AssignValue,
}

impl Save {
    /// The slot this entry would restore.
    fn key(&self) -> Option<SaveKey> {
        Some(match self {
            Save::Nothing(key) => *key,
            Save::Meaning(cs, _, _) => SaveKey::Meaning(*cs),
            Save::Catcode(ch, _) => SaveKey::Catcode(*ch),
            Save::Endlinechar(_) => SaveKey::Endlinechar,
            Save::Count(i, ..) => SaveKey::Count(*i),
            Save::Dimen(i, _, _) => SaveKey::Dimen(*i),
            Save::IntPar(p, ..) => SaveKey::IntPar(*p),
            Save::Code(kind, ch, _) => SaveKey::Code(*kind, *ch),
            // The wide tables have no print_cmd_chr spelling yet, so they are
            // not reported by tracingrestores.
            Save::WideMath(..) | Save::WideDelimiter(..) | Save::WideCode(..) => return None,
            Save::InterCharToks(..) => return None,
            Save::SparseStart { .. } => return None,
            Save::Toks(i, ..) => SaveKey::Toks(*i),
            Save::Skip(i, ..) => SaveKey::Skip(*i),
            Save::MuSkip(i, ..) => SaveKey::MuSkip(*i),
            Save::DimenPar(p, ..) => SaveKey::DimenPar(*p),
            Save::GluePar(p, ..) => SaveKey::GluePar(*p),
            Save::ToksPar(p, _) => SaveKey::ToksPar(*p),
            Save::ParShape(_) => SaveKey::ParShape,
            Save::PenaltyArray(w, _) => SaveKey::PenaltyArray(*w),
            Save::MathFont(size, family, _) => SaveKey::MathFont(*size, *family),
            Save::CurFont(_) => SaveKey::CurFont,
            Save::Box(i, ..) => SaveKey::Box(*i),
        })
    }
}

/// How many registers of each kind exist (`tex.web:4091`).
///
/// iniTeX has 256 of each, but e-TeX widens the *accepted code* to 32767
/// when it runs in extended mode (`max_reg_num`, pdftex.web:39416).  LaTeX
/// depends on that: its allocation scheme starts at register 256
/// (`\e@alloc` keeps its counter in `\count256`), so a 256-slot table would
/// reject `\newmarks` and everything allocated after it.  The tables are
/// sparse enough in practice — a register costs one slot whether it is used
/// or not — that allocating the full e-TeX range is the simpler reading of
/// the format.
pub const REGISTERS: usize = 32768;

/// The first slot of the LuaTeX attribute registers.
pub const ATTRIBUTE_BASE: u16 = REGISTERS as u16;

/// The value an unset LuaTeX attribute has.
pub const UNUSED_ATTRIBUTE: i32 = -0x7FFF_FFFF;

/// The metrics a font identifier holds.
///
/// An enum rather than `Box<dyn Metrics>` because the save stack needs
/// [`Clone`] (a `\font` inside a group must be undoable) and this table derives
/// [`PartialEq`] (docs/12 4.1).  The TFM arm is inline rather than boxed:
/// a font table is a handful of records and an allocation per font would be
/// paid on every clone the save stack makes.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum FontMetrics {
    /// A metric file.
    Tfm(prelum_font::Tfm),
    /// An OpenType font used at one size.
    OpenType(std::sync::Arc<prelum_font_otf::OtfFont>),
}

impl FontMetrics {
    /// The metrics, as the trait `prelum-math` sees.
    #[must_use]
    pub fn metrics(&self) -> &dyn prelum_font::Metrics {
        match self {
            FontMetrics::Tfm(tfm) => tfm,
            FontMetrics::OpenType(font) => font.as_ref(),
        }
    }

    /// The metric file, when this is a TFM.
    #[must_use]
    pub fn tfm(&self) -> Option<&prelum_font::Tfm> {
        match self {
            FontMetrics::Tfm(tfm) => Some(tfm),
            FontMetrics::OpenType(_) => None,
        }
    }

    /// The OpenType font, when this is one.
    #[must_use]
    pub fn open_type(&self) -> Option<&prelum_font_otf::OtfFont> {
        match self {
            FontMetrics::OpenType(font) => Some(font.as_ref()),
            FontMetrics::Tfm(_) => None,
        }
    }

    /// Every parameter, in order.
    #[must_use]
    pub fn params(&self) -> Vec<Scaled> {
        self.metrics().params()
    }

    /// The design size.
    #[must_use]
    pub fn design_size(&self) -> Scaled {
        self.metrics().design_size()
    }

    /// The size the font is used at.
    #[must_use]
    pub fn size(&self) -> Scaled {
        self.metrics().size()
    }

    /// The TFM checksum, or zero for a font that has no TFM.
    ///
    /// The DVI writer asks this of every font it defines; a native font has
    /// no checksum and is written by the XDV writer instead.
    #[must_use]
    pub fn checksum(&self) -> u32 {
        match self {
            FontMetrics::Tfm(tfm) => tfm.checksum(),
            FontMetrics::OpenType(_) => 0,
        }
    }
}

impl PartialEq for FontMetrics {
    /// Two metrics are equal when they are the same program at the same
    /// size.  The OpenType arm compares the parsed font's identity, because
    /// `\ifx` on two font identifiers asks *which font*, not whether two
    /// copies of a file have equal bytes.
    fn eq(&self, other: &FontMetrics) -> bool {
        match (self, other) {
            (FontMetrics::Tfm(a), FontMetrics::Tfm(b)) => a == b,
            (FontMetrics::OpenType(a), FontMetrics::OpenType(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for FontMetrics {}

/// A font, as far as L1 needs one.
///
/// Metrics — character widths, ligatures, kerns — belong to L2
/// (`prelum-font`).  What L1 needs is the parameter list that
/// `\fontdimen` reads and writes, and an identity that `\ifx` can compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    /// The identifier `\font` defined, which is what `\the\textfont2`
    /// inserts (`font_id_text`, `tex.web:5507`).  `None` is the null font,
    /// whose identifier is `\nullfont`.
    pub id: Option<Cs>,
    /// The name `\fontname` and diagnostics print: a letterspaced font's
    /// name carries its `+100ls` suffix.
    pub name: Box<[u8]>,
    /// The metric file's own name, which is what the writers look a program
    /// up by (the suffix is not part of a file name).
    pub base_name: Box<[u8]>,
    /// The `\fontdimen` values, in scaled points.  A font starts with seven;
    /// `\fontdimen` may add more to the last font loaded (`tex.web:11286`).
    pub params: Vec<i32>,
    /// `\hyphenchar`: the character that enables hyphenation, or -1.
    pub hyphen_char: i32,
    /// `\skewchar`: the character that carries an accent, or -1.
    pub skew_char: i32,
    /// The per-character integers `\efcode` and its relatives.  A font is
    /// shared by every `\font` that names the same file at the same size,
    /// so these live on the font, not in the eqtb, and a group does not
    /// restore them (pdftex web, assign_font_int).
    pub char_codes: BTreeMap<(u8, u32), i32>,
    /// The size the font is used at, in scaled points.
    pub size: i32,
    /// The metric file or native font, already scaled to `size`.
    pub metrics: Option<FontMetrics>,
    /// How far a letterspaced font widens its characters and shifts their
    /// ink, or `None` for an ordinary font.
    pub letterspace: Option<Letterspace>,
}

/// pdfTeX's letterspace amounts, in scaled points (`pdftex.web:17724-17780`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Letterspace {
    /// How much wider every character is: `round_xn_over_d(quad, e, 1000)`.
    pub delta: i32,
    /// How far each glyph is shifted right inside its box:
    /// `round_xn_over_d(quad, e, 2000)`.
    pub shift: i32,
}

/// Which per-character font integer a primitive reads or writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharCodeKind {
    /// `\efcode`: the expansion factor, 1000 by default.
    Ef,
    /// `\lpcode` / `\rpcode`: left and right protrusion.
    Lp,
    Rp,
    /// The four kerning codes: accent, before/after a character, before a
    /// space.
    Knac,
    Knbc,
    Knbs,
    /// The three spacing codes: before/after a space, and the tag code.
    Shbs,
    Stbs,
    Tag,
}

impl CharCodeKind {
    /// What the reference returns for a character the document never set.
    #[must_use]
    pub const fn default_value(self) -> i32 {
        match self {
            Self::Ef => 1000,
            Self::Tag => 1,
            _ => 0,
        }
    }

    /// The kind a primitive reads, or `None` for the other primitives.
    #[must_use]
    pub const fn of(p: Primitive) -> Option<Self> {
        match p {
            Primitive::Efcode => Some(Self::Ef),
            Primitive::Lpcode => Some(Self::Lp),
            Primitive::Rpcode => Some(Self::Rp),
            Primitive::Knaccode => Some(Self::Knac),
            Primitive::Knbccode => Some(Self::Knbc),
            Primitive::Knbscode => Some(Self::Knbs),
            Primitive::Shbscode => Some(Self::Shbs),
            Primitive::Stbscode => Some(Self::Stbs),
            Primitive::Tagcode => Some(Self::Tag),
            _ => None,
        }
    }
}

impl Font {
    /// The value of a per-character integer, or its default.
    #[must_use]
    pub fn char_code(&self, kind: CharCodeKind, ch: u32) -> i32 {
        self.char_codes
            .get(&(kind as u8, ch))
            .copied()
            .unwrap_or_else(|| kind.default_value())
    }

    /// Set a per-character integer.  The reference deletes the record when
    /// the value is the default, but the value is what is read, so keeping
    /// the entry is enough.
    pub fn set_char_code(&mut self, kind: CharCodeKind, ch: u32, value: i32) {
        self.char_codes.insert((kind as u8, ch), value);
    }
}

impl Font {
    /// The null font (`tex.web:10784`): seven zero parameters, no characters,
    /// and the hyphen character TeX gives it.
    #[must_use]
    pub fn null() -> Self {
        Self {
            id: None,
            base_name: Box::from(&b"nullfont"[..]),
            name: Box::from(&b"nullfont"[..]),
            params: vec![0; 7],
            hyphen_char: i32::from(b'-'),
            skew_char: -1,
            char_codes: BTreeMap::new(),
            size: 0,
            metrics: None,
            letterspace: None,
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

/// `trap_zero_glue`: an all-zero specification becomes the shared
/// `zero_glue`, whose pointer identity is 0.
fn canonical_glue_id(value: Glue, id: u32) -> (Glue, u32) {
    if value.width == 0 && value.stretch == 0 && value.shrink == 0 {
        (Glue::default(), 0)
    } else {
        (value, id)
    }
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
    /// `output_active`: an \output routine is running on the last fired page
    /// (tex.web:1009).  While it runs, reading the page totals still returns
    /// the values the fired page had (tex.web:8497).
    pub output_active: bool,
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
            output_active: false,
            max_depth: 0,
            least_cost: 1_073_741_823,
            best_break: None,
            best_size: 0,
        }
    }
}

impl PageSoFar {
    /// One of the eight quantities, by the index `Primitive::page_dimen`
    /// gives it (tex.web:19258).
    #[must_use]
    pub fn value(&self, which: usize) -> i32 {
        // set_page_dimen (tex.web:8497): an empty page reads as goal
        // max_dimen and zero totals, except inside an \output routine,
        // which must still see the totals that fired it.
        if self.contents.is_empty() && !self.output_active {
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

    /// `<Start a new current page>` (tex.web:19373): start \page_contents on
    /// an empty page.  The totals and goal stay readable until the next box
    /// or insertion freezes them again, because an \output routine reads
    /// them while it runs.
    pub fn start_new_page(&mut self) {
        self.contents = PageContents::Empty;
        self.depth = 0;
        self.max_depth = 0;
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

/// The configuration of one pdfTeX color stack (`newcolorstack`).
#[derive(Clone, Debug)]
pub struct PdfColorStackSpec {
    pub init: Vec<u8>,
    pub literal_mode: u8,
    pub page_start: bool,
}

/// pdfTeX's `\pdffontexpand` parameters for one font.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct FontExpansion {
    pub stretch: i32,
    pub shrink: i32,
    pub step: i32,
    pub auto: bool,
}

/// pdfTeX's PDF-backend runtime state that the expander and interpreter
/// share: color stacks and the `\pdflast*` counters.
#[derive(Clone, Debug)]
pub struct PdfState {
    pub color_stacks: Vec<PdfColorStackSpec>,
    pub last_obj: i32,
    pub last_xform: i32,
    pub last_ximage: i32,
    pub last_ximage_pages: i32,
    pub last_ximage_colordepth: i32,
    pub last_annot: i32,
    pub last_link: i32,
    pub retval: i32,
    pub next_obj: i32,
    pub last_page: i32,
    pub objects: BTreeMap<i32, Vec<u8>>,
    /// Object numbers whose body came from `\pdfobj stream`; the value is
    /// the optional raw `attr` token text.
    pub stream_objects: BTreeMap<i32, Vec<u8>>,
    pub catalog: Vec<u8>,
    pub info: Vec<u8>,
    /// Map lines added by `\pdfmapfile`/`\pdfmapline`, in run order.
    pub map_lines: Vec<String>,
    pub trailer_id: Vec<u8>,
    pub font_expansion: BTreeMap<u16, FontExpansion>,
    pub no_ligatures: BTreeMap<u16, bool>,
    pub ximages: BTreeMap<i32, PdfXImage>,
    /// Boxes saved by LuaTeX's `\saveboxresource` and pdfTeX's `\pdfxform`,
    /// keyed by object number.
    pub box_resources: BTreeMap<i32, Node>,
    /// The xform identifier `\pdfxformname` prints, keyed by object number.
    pub xform_names: BTreeMap<i32, i32>,
    /// The next identifier `\pdfxform` hands a form.
    pub xform_count: i32,
    /// PDF object numbers handed to fonts for `\pdffeedback fontname` and
    /// `fontobjnum`.
    pub font_objects: BTreeMap<u16, i32>,
    /// Page object numbers handed out by `\pdffeedback pageref`.
    pub page_objects: BTreeMap<i32, i32>,
    /// Token text from `\pdfextension names` and `trailer`.
    pub names: Vec<u8>,
    pub trailer: Vec<u8>,
    /// Font attributes from `\pdfextension fontattr`.
    pub font_attrs: BTreeMap<u16, Vec<u8>>,
    /// Glyph-code and Unicode string pairs from `\pdfglyphtounicode`.
    pub glyph_to_unicode: Vec<(Vec<u8>, Vec<u8>)>,
    /// Characters `\pdfincludechars` asked to include, per font.
    pub included_chars: BTreeMap<u16, Vec<u8>>,
    /// Fonts whose built-in ToUnicode map `\pdfnobuiltintounicode` turned off.
    pub no_builtin_tounicode: BTreeMap<u16, bool>,
    /// The font name set by `\pdfspacefont`.
    pub space_font_name: Vec<u8>,
}

/// Metadata recorded by `\pdfximage` for later reference.
#[derive(Clone, Debug)]
pub struct PdfXImage {
    pub name: Vec<u8>,
    pub width: i32,
    pub height: i32,
    pub depth: i32,
    pub page: i32,
    /// The image file's bytes as `\pdfximage` read them.
    pub data: Vec<u8>,
    /// The image kind as a media type (`image/png`, `image/jpeg`,
    /// `application/pdf`).
    pub mime: &'static str,
    /// The source's page count, or 1 for a bitmap.
    pub pages: i32,
    /// Bits per colour component reported by `\pdflastximagecolordepth`.
    pub colordepth: i32,
    /// The source page's box in scaled points for a PDF image, zero
    /// otherwise.
    pub bbox: [i32; 4],
}

impl Default for PdfState {
    fn default() -> Self {
        Self {
            color_stacks: vec![PdfColorStackSpec {
                init: b"0 g 0 G".to_vec(),
                literal_mode: 2,
                page_start: true,
            }],
            last_obj: 0,
            last_xform: 0,
            last_ximage: 0,
            last_ximage_pages: 0,
            last_ximage_colordepth: 0,
            last_annot: 0,
            last_link: 0,
            retval: 0,
            next_obj: 0,
            last_page: 0,
            objects: BTreeMap::new(),
            stream_objects: BTreeMap::new(),
            catalog: Vec::new(),
            info: Vec::new(),
            map_lines: Vec::new(),
            trailer_id: Vec::new(),
            font_expansion: BTreeMap::new(),
            no_ligatures: BTreeMap::new(),
            ximages: BTreeMap::new(),
            box_resources: BTreeMap::new(),
            xform_names: BTreeMap::new(),
            xform_count: 0,
            font_objects: BTreeMap::new(),
            page_objects: BTreeMap::new(),
            names: Vec::new(),
            trailer: Vec::new(),
            font_attrs: BTreeMap::new(),
            glyph_to_unicode: Vec::new(),
            included_chars: BTreeMap::new(),
            no_builtin_tounicode: BTreeMap::new(),
            space_font_name: Vec::new(),
        }
    }
}

impl PdfState {
    pub fn new_obj(&mut self) -> i32 {
        self.next_obj += 1;
        self.next_obj
    }
}

pub struct Eqtb {
    meanings: Vec<Meaning>,
    /// Bumped whenever a meaning slot is written or restored, so a Lua
    /// host snapshot can reuse its unchanged meaning table.
    meaning_epoch: u64,
    save: Vec<Save>,
    /// `PRELUM_TIMING` counters: assignments made, and save entries walked.
    assigns: u64,
    scanned: u64,
    boundaries: Vec<usize>,
    macros: Vec<Macro>,
    /// `token_ref_count` (tex.web:5962): how many eqtb slots and save entries
    /// point at each macro.  A macro whose count falls to zero is freed, so
    /// the arena holds the live definitions rather than every definition the
    /// run ever made.
    macro_refs: Vec<u32>,
    /// The macro slots whose last reference went away, ready to be reused.
    free_macros: Vec<MacroId>,
    /// `eq_level` (tex.web:5993): the group level each meaning slot was set
    /// at.  `eq_define` needs it to tell "already saved at this level" from
    /// "set in an outer group".
    levels: Vec<u16>,
    counts: Vec<i32>,
    /// One past the highest integer register written to a non-zero value,
    /// so a Lua host snapshot scans the used prefix, not all 32768 slots.
    count_high: usize,
    /// One past the highest attribute slot written to a used value.
    attribute_high: usize,
    /// One past the highest dimension register written to a non-zero value.
    dimen_high: usize,
    /// One past the highest nonzero glue register.
    skip_high: usize,
    /// One past the highest nonzero muglue register.
    mu_skip_high: usize,
    /// One past the highest non-empty token register.
    toks_high: usize,
    /// The level each integer register was saved at (`xeq_level`,
    /// tex.web:5975): `\advance` goes through `word_define`, which is
    /// `eq_word_define` locally (tex.web:22774), so a second `\advance` in
    /// the same group pushes nothing.
    count_levels: Vec<u16>,
    dimens: Vec<i32>,
    /// The level each dimension was saved at (`xeq_level`, tex.web:5975),
    /// so a second assignment in the same group need not look for its save.
    dimen_levels: Vec<u16>,
    /// The level each integer and dimension parameter was saved at
    /// (`xeq_level`, tex.web:5975), so a second assignment in the same group
    /// need not push a second save -- `eq_word_define` saves only while
    /// `xeq_level[p]<>cur_level` (tex.web:6004).
    int_par_levels: Vec<u16>,
    dimen_par_levels: Vec<u16>,
    int_pars: [i32; INT_PARS],
    dimen_pars: [i32; DIMEN_PARS],
    glue_pars: [Glue; GLUE_PARS],
    /// Pointer-identity tokens for the glue specifications, used to
    /// reproduce TeX's `reassigning` test (`equiv(p)=e`).
    glue_par_ids: [u32; GLUE_PARS],
    toks_pars: Vec<Vec<Spanned>>,
    /// e-TeX's current marks for the non-zero mark classes
    /// (etex.ch:5807).  Class 0 lives in the `ToksPar` mark slots; the
    /// non-zero classes are sparse, as e-TeX's `sa_mark` tree is.
    mark_classes: BTreeMap<u16, MarkClassState>,
    codes: [[i32; 256]; CODES],
    /// XeTeX's math and delimiter codes are indexed by the scalar, not by an
    /// eight-bit slot (xetex.web:5654).  A sparse map above the 256 dense
    /// entries is what docs/08 F11 chose for catcodes, for the same reason:
    /// the dense table keeps the pdftex path unchanged and the map holds what
    /// a document actually writes.
    wide_math: BTreeMap<u32, u32>,
    wide_del: BTreeMap<u32, u32>,
    /// The scalar-keyed part of `\lccode`, `\uccode` and `\sfcode`, which
    /// xetex keeps over the whole scalar range (`xetex.web:5654`).  The dense
    /// table stays the pdftex table and xetex's fast path below 256; this is
    /// `docs/08` F11's shape one table further, for the same reason.
    wide_codes: [BTreeMap<u32, i32>; WIDE_CODES],
    /// XeTeX's inter-character token lists, keyed by before<<8 | after.
    inter_char_toks: BTreeMap<u32, Vec<Spanned>>,
    toks: Vec<Vec<Spanned>>,
    skips: Vec<Glue>,
    skip_ids: Vec<u32>,
    skip_levels: Vec<u16>,
    mu_skips: Vec<Glue>,
    mu_skip_ids: Vec<u32>,
    mu_skip_levels: Vec<u16>,
    toks_levels: Vec<u16>,
    toks_ids: Vec<u32>,
    box_levels: Vec<u16>,
    next_glue_id: u32,
    next_toks_id: u32,
    /// e-TeX's `sa_chain` and `sa_level` (etex.ch:5945): registers 256 and
    /// above save into a separate chain, restored when the `SparseStart`
    /// marker on the main stack is reached.
    sparse_saves: Vec<Save>,
    sparse_level: u16,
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
    /// `last_penalty` (tex.web:19235): the value of the penalty node that
    /// was appended last, or zero.  It is kept with `last_kern` because both
    /// describe the tail node (tex.web:8543).
    last_penalty: i32,
    /// `last_glue` (tex.web:8543): the glue at the tail of the current list,
    /// or zero.  It is kept beside `last_kern` because both describe the
    /// tail, and it is a whole glue specification because `\lastskip` is one:
    /// `\@tempskipa\lastskip` keeps the stretch and the shrink.
    last_skip: Glue,
    last_skip_id: u32,
    /// `\parshape` (tex.web:4732): the indent and width of each line of the
    /// paragraph, in order.  An empty shape is the normal one, where every
    /// line is `\hsize` wide.
    par_shape: Vec<(Scaled, Scaled)>,
    /// e-TeX's four penalty arrays (etex.ch:6336), in `PenaltyArray` order.
    penalty_arrays: [Vec<i32>; 4],
    /// `last_node_type` (pdftex.web:10057): the type of the tail node, in
    /// e-TeX's numbering, and -1 when the list is empty.  It is kept up to
    /// date with `last_kern` and `last_skip`, because all three describe the
    /// same node.
    last_node_type: i32,
    /// The `\tracingassigns` lines whose values have not been rendered yet.
    assign_events: Vec<AssignEvent>,
    pdf: PdfState,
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
        }
        // Only a capital is 999, so that `U.S.A.` does not widen the spaces
        // (tex.web:4850).  A lowercase letter keeps the ordinary 1000.
        codes[Code::SpaceFactor.index()][usize::from(k)] = 999;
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
    pub fn pdf(&self) -> &PdfState {
        &self.pdf
    }

    pub fn pdf_mut(&mut self) -> &mut PdfState {
        &mut self.pdf
    }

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
        let mut glue_par_ids = [0u32; GLUE_PARS];
        let mut next_glue_id = 1u32;
        for &p in GluePar::ALL {
            let g = p.initial();
            glue_pars[p.index()] = g;
            if g.width != 0 || g.stretch != 0 || g.shrink != 0 {
                glue_par_ids[p.index()] = next_glue_id;
                next_glue_id += 1;
            }
        }
        Self {
            meanings: Vec::new(),
            meaning_epoch: 0,
            save: Vec::new(),
            assigns: 0,
            scanned: 0,
            boundaries: Vec::new(),
            macros: Vec::new(),
            macro_refs: Vec::new(),
            free_macros: Vec::new(),
            levels: Vec::new(),
            counts: {
                let mut counts = vec![0; REGISTERS * 2];
                for value in &mut counts[REGISTERS..] {
                    *value = UNUSED_ATTRIBUTE;
                }
                counts
            },
            count_high: 0,
            attribute_high: 0,
            dimen_high: 0,
            skip_high: 0,
            mu_skip_high: 0,
            toks_high: 0,
            count_levels: vec![0; REGISTERS * 2],
            dimens: vec![0; REGISTERS],
            dimen_levels: vec![0; REGISTERS],
            int_par_levels: vec![0; INT_PARS],
            dimen_par_levels: vec![0; DIMEN_PARS],
            int_pars,
            dimen_pars,
            glue_pars,
            glue_par_ids,
            toks_pars: vec![Vec::new(); TOKS_PARS],
            mark_classes: BTreeMap::new(),
            last_kern: 0,
            last_penalty: 0,
            par_shape: Vec::new(),
            penalty_arrays: Default::default(),
            last_skip: Glue::default(),
            last_skip_id: 0,
            last_node_type: -1,
            pdf: PdfState::default(),
            codes: initial_codes(),
            wide_math: BTreeMap::new(),
            wide_del: BTreeMap::new(),
            wide_codes: [BTreeMap::new(), BTreeMap::new(), BTreeMap::new()],
            inter_char_toks: BTreeMap::new(),
            // 256 token registers, all undefined: an undefined list and an
            // empty one read the same, which is why one Vec is enough.
            toks: vec![Vec::new(); REGISTERS],
            skips: vec![Glue::default(); REGISTERS],
            skip_ids: vec![0; REGISTERS],
            skip_levels: vec![0; REGISTERS],
            mu_skips: vec![Glue::default(); REGISTERS],
            mu_skip_ids: vec![0; REGISTERS],
            mu_skip_levels: vec![0; REGISTERS],
            toks_levels: vec![0; REGISTERS],
            toks_ids: vec![0; REGISTERS],
            box_levels: vec![0; REGISTERS],
            next_glue_id,
            next_toks_id: 1,
            sparse_saves: Vec::new(),
            sparse_level: 0,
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
            assign_events: Vec::new(),
        }
    }

    /// Fill the read side of the Lua host boundary from the eqtb.
    pub(crate) fn fill_lua_host_snapshot(&self, snapshot: &mut crate::interp::LuaHostSnapshot) {
        let count_high = self.count_high.min(REGISTERS);
        for (index, &value) in self.counts[..count_high].iter().enumerate() {
            if value != 0 {
                snapshot.counts.push((index as u16, value));
            }
        }
        let attribute_high = self.attribute_high.min(REGISTERS);
        for (index, &value) in self.counts[REGISTERS..REGISTERS + attribute_high]
            .iter()
            .enumerate()
        {
            if value != UNUSED_ATTRIBUTE {
                snapshot.attributes.push((index as u16, value));
            }
        }
        let dimen_high = self.dimen_high.min(REGISTERS);
        for (index, &value) in self.dimens[..dimen_high].iter().enumerate() {
            if value != 0 {
                snapshot.dimens.push((index as u16, value));
            }
        }
        let skip_high = self.skip_high.min(REGISTERS);
        for (index, &value) in self.skips[..skip_high].iter().enumerate() {
            if value != Glue::default() {
                snapshot.skips.push((index as u16, value));
            }
        }
        let mu_skip_high = self.mu_skip_high.min(REGISTERS);
        for (index, &value) in self.mu_skips[..mu_skip_high].iter().enumerate() {
            if value != Glue::default() {
                snapshot.mu_skips.push((index as u16, value));
            }
        }
        let mut lower = Vec::with_capacity(256);
        let mut upper = Vec::with_capacity(256);
        let mut sfcode = Vec::with_capacity(256);
        let mut mathcode = Vec::with_capacity(256);
        let mut delcode = Vec::with_capacity(256);
        for ch in 0..=255u8 {
            lower.push(self.code(Code::Lower, ch));
            upper.push(self.code(Code::Upper, ch));
            sfcode.push(self.code(Code::SpaceFactor, ch));
            mathcode.push(self.code(Code::Math, ch));
            delcode.push(self.code(Code::Delimiter, ch));
        }
        snapshot.lower = lower;
        snapshot.upper = upper;
        snapshot.sfcode = sfcode;
        snapshot.mathcode = mathcode;
        snapshot.delcode = delcode;
    }

    /// The meaning of `cs`, or `Undefined` if the slot has never been written.
    #[must_use]
    pub fn meaning_epoch(&self) -> u64 {
        self.meaning_epoch
    }

    pub fn get(&self, cs: Cs) -> Meaning {
        self.meanings
            .get(cs.index() as usize)
            .copied()
            .unwrap_or(Meaning::Undefined)
    }

    /// A global assignment takes the entry away from the save stack.
    ///
    /// "A global definition ... will not be undone by |unsave|" (tex.web:6070):
    /// `@<Store \(s)|save_stack[save_ptr]| in |eqtb[p]|@>` keeps a value whose
    /// level is `level_one` and only restores a saved one below that
    /// (tex.web:6078), so a global definition survives every group it was made
    /// in.  Voiding the pending entries of that one eqtb slot when the global
    /// assignment happens is the same rule seen from the other end: a later
    /// `\endgroup` has nothing left to restore for it.
    ///
    /// *Every* pending entry is voided, not only the ones of the innermost
    /// group.  The level the assignment gives the slot is `level_one` whatever
    /// the group depth, so `\begingroup \csname x\endcsname \begingroup
    /// \global\def\x{q} \endgroup \endgroup` leaves `\x` defined -- the
    /// `\csname` of the outer group saved it as undefined, and pdftex prints
    /// `macro:->q`.  This is also what keeps a name that expl3 builds with
    /// `\csname` inside a group from losing its global definition when the
    /// group ends.
    ///
    /// The entries are voided rather than removed because `boundaries` holds
    /// save-stack indices: dropping one below a boundary would make
    /// `end_group` pop past the group's own entries.
    fn supersede(&mut self, same: impl Fn(&Save) -> bool) {
        let mut dropped = Vec::new();
        self.scanned += self.save.len() as u64;
        for entry in &mut self.save {
            if same(entry) {
                if let Save::Meaning(_, old, _) = entry {
                    dropped.push(*old);
                }
                let key = entry.key().expect("a voided entry has a slot");
                *entry = Save::Nothing(key);
            }
        }
        // The values that were waiting to be restored owned their references;
        // voiding the entry hands them back.
        for meaning in dropped {
            self.release(meaning);
        }
        // Voided entries have to be discarded, or every later supersede walks
        // them again: a document that assigns globally in a long group made
        // the stack grow without bound and the scan quadratic.  Entries
        // above the innermost boundary are thrown away by `end_group`
        // anyway, so dropping them here changes nothing but the cost.
        //
        // Not while `\tracingrestores` is on: TeX keeps the voided entry
        // and prints `{retaining ...}` when the group ends (tex.web:6080),
        // so the entry has to survive to `end_group` for that line to
        // exist.  The cost the pruning avoids only matters without tracing.
        if self.int_par(IntPar::TracingRestores) <= 0 {
            let floor = self.boundaries.last().copied().unwrap_or(0);
            while self.save.len() > floor && matches!(self.save.last(), Some(Save::Nothing(_))) {
                self.save.pop();
            }
        }
    }

    /// Whether an assignment has to be saved on the stack.
    ///
    /// `eq_define` saves only when `cur_level>level_one` (tex.web:5995), so a
    /// top-level assignment is never undone: there is no group to end.  A save
    /// entry pushed there would also make every later group boundary one index
    /// too high, so the group's own entries would never be popped.
    /// How deep the save stack and the group nesting are, for
    /// `PRELUM_TIMING`.
    #[must_use]
    pub fn depths(&self) -> (usize, usize) {
        (self.save.len(), self.boundaries.len())
    }

    /// How much work the save stack has been asked to do, for
    /// `PRELUM_TIMING`: assignments, and entries walked looking for one to
    /// supersede.
    #[must_use]
    pub fn save_work(&self) -> (u64, u64) {
        (self.assigns, self.scanned)
    }

    fn saves_locally(&self, global: bool) -> bool {
        !global && !self.boundaries.is_empty()
    }

    /// Whether a register lives in e-TeX's sparse array (`sa_level`).
    const fn is_sparse_register(i: u16) -> bool {
        i >= 256
    }

    /// Push a saved sparse register onto the current group's `sa_chain`,
    /// inserting the `restore_sa` marker on the main stack when a new group
    /// level first touches the chain (`sa_save`, etex.ch:5961).
    fn save_sparse(&mut self, entry: Save) {
        let level = self.current_level();
        if self.sparse_level != level {
            let prev_len = self.sparse_saves.len();
            let prev_level = self.sparse_level;
            self.save.push(Save::SparseStart {
                prev_len,
                prev_level,
            });
            self.sparse_level = level;
        }
        self.sparse_saves.push(entry);
    }

    /// The level of the group being defined in: `cur_level` (tex.web:5993),
    /// which is 1 at top level and one more for every open group.
    fn current_level(&self) -> u16 {
        u16::try_from(self.boundaries.len())
            .unwrap_or(u16::MAX - 1)
            .saturating_add(1)
    }

    /// Whether `\tracingassigns` asks for `{changing ...}` lines
    /// (etex.ch:6017).
    fn tracing_assigns(&self) -> bool {
        self.int_par(IntPar::TracingAssigns) > 0
    }

    /// Take the assignment lines recorded since the last call, for the
    /// interpreter to render with the lexer.
    pub fn take_assign_events(&mut self) -> Vec<AssignEvent> {
        std::mem::take(&mut self.assign_events)
    }

    /// Snapshot a meaning for a trace line, copying the macro body so the
    /// value survives the assignment that releases it.
    fn snapshot_meaning(&self, meaning: Meaning) -> AssignValue {
        let body = match meaning {
            Meaning::Macro(id) => Some(self.macro_(id).clone()),
            _ => None,
        };
        AssignValue::Meaning(meaning, body)
    }

    /// The `{changing ...}` or `{reassigning ...}` line an assignment
    /// prints before it happens.  Returns `true` when the line was
    /// `reassigning`, which stands in place of `{into ...}`
    /// (etex.ch:6017).
    fn assign_before(
        &mut self,
        key: SaveKey,
        global: bool,
        same: bool,
        old: AssignValue,
    ) -> bool {
        if !self.tracing_assigns() {
            return !global && same;
        }
        if !global && same {
            self.assign_events.push(AssignEvent {
                key,
                verb: AssignVerb::Reassigning,
                value: old,
            });
            return true;
        }
        let verb = if global {
            AssignVerb::GloballyChanging
        } else {
            AssignVerb::Changing
        };
        self.assign_events.push(AssignEvent {
            key,
            verb,
            value: old,
        });
        false
    }

    /// The `{into ...}` line.  Whether it prints is decided after the
    /// assignment, because `\tracingassigns=1` turns itself on.
    fn assign_after(&mut self, key: SaveKey, new: AssignValue) {
        if self.tracing_assigns() {
            self.assign_events.push(AssignEvent {
                key,
                verb: AssignVerb::Into,
                value: new,
            });
        }
    }

    /// Assign a meaning.  A local assignment saves the old value, which is what
    /// `\endgroup` restores.
    ///
    /// This is `eq_define` (tex.web:5992): the old value is destroyed only
    /// when it is not already on the save stack, which is why the level each
    /// slot was set at has to be remembered.  Redefining the same control
    /// sequence again and again inside one group therefore keeps one save
    /// entry and one live macro, not one of each per definition -- the
    /// difference between a format that loads in a few megabytes and one that
    /// does not.
    ///
    /// The meaning passed in is *shared*, not transferred: the eqtb takes its
    /// own reference, and a caller that made the value (a `\def`, a `\read`)
    /// releases its reference after the call, as `delete_token_ref(def_ref)`
    /// does (tex.web:22824).
    pub fn set(&mut self, cs: Cs, meaning: Meaning, global: bool) {
        self.meaning_epoch = self.meaning_epoch.wrapping_add(1);
        let slot = cs.index() as usize;
        if slot >= self.meanings.len() {
            self.meanings.resize(slot + 1, Meaning::Undefined);
            self.levels.resize(slot + 1, 0);
        }
        // A macro is compared by pointer in TeX, and a fresh `\def` makes
        // a new one even when the body prints the same, so only the same
        // identifier reassigns (etex.ch:6017).
        let old_meaning = self.get(cs);
        let same = old_meaning == meaning;
        let skip_into = if self.tracing_assigns() {
            let old = self.snapshot_meaning(old_meaning);
            self.assign_before(SaveKey::Meaning(cs), global, same, old)
        } else {
            !global && same
        };
        if skip_into {
            if let Meaning::Macro(id) = meaning {
                self.macro_refs[id.0 as usize] += 1;
            }
            let old = std::mem::replace(&mut self.meanings[slot], meaning);
            self.release(old);
            return;
        }
        if let Meaning::Macro(id) = meaning {
            self.macro_refs[id.0 as usize] += 1;
        }
        let level = self.current_level();
        if global {
            // `geq_define` (tex.web:6015) does not look at the save stack;
            // it sets `eq_level:=level_one` and lets the restore at the end
            // of the group notice.
            let old = std::mem::replace(&mut self.meanings[slot], Meaning::Undefined);
            self.release(old);
            self.levels[slot] = 1;
        } else if self.levels[slot] == level {
            let old = std::mem::replace(&mut self.meanings[slot], Meaning::Undefined);
            self.release(old);
        } else if level > 1 {
            let old = std::mem::replace(&mut self.meanings[slot], Meaning::Undefined);
            let old_level = self.levels[slot];
            self.save.push(Save::Meaning(cs, old, old_level));
            self.levels[slot] = level;
        } else {
            // Level one with a slot that was never set: nothing to destroy
            // and nothing to save.
            self.levels[slot] = 1;
        }
        self.meanings[slot] = meaning;
        if !skip_into && self.tracing_assigns() {
            let new = self.snapshot_meaning(meaning);
            self.assign_after(SaveKey::Meaning(cs), new);
        }
    }

    /// Drop one reference to a meaning.  A macro whose last reference goes
    /// away returns to the free list, which is `delete_token_ref`
    /// (tex.web:5962).
    fn release(&mut self, meaning: Meaning) {
        let Meaning::Macro(id) = meaning else {
            return;
        };
        let at = id.0 as usize;
        let Some(refs) = self.macro_refs.get_mut(at) else {
            return;
        };
        *refs = refs.saturating_sub(1);
        if *refs == 0 {
            self.macros[at] = Macro::empty();
            self.free_macros.push(id);
        }
    }

    /// Record a `\catcode` assignment.  The caller writes the table; this only
    /// remembers the old value so that `end_group` can put it back.
    pub fn assign_catcode(&mut self, ch: u32, old: Catcode, new: Catcode, global: bool) {
        let skip_into = self.assign_before(
            SaveKey::Catcode(ch),
            global,
            old == new,
            AssignValue::Catcode(u32::from(old.as_u8())),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::Catcode(other, _) if *other == ch));
        } else if self.saves_locally(global) {
            self.save.push(Save::Catcode(ch, old));
        }
        if !skip_into {
            self.assign_after(SaveKey::Catcode(ch), AssignValue::Catcode(u32::from(new.as_u8())));
        }
    }

    /// Record an `\endlinechar` assignment.
    pub fn assign_endlinechar(&mut self, old: Option<u8>, new: Option<u8>, global: bool) {
        let old_value = old.map_or(-1, i32::from);
        let new_value = new.map_or(-1, i32::from);
        let skip_into = self.assign_before(
            SaveKey::Endlinechar,
            global,
            old_value == new_value,
            AssignValue::Endlinechar(old_value),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::Endlinechar(_)));
        } else if self.saves_locally(global) {
            self.save.push(Save::Endlinechar(old));
        }
        if !skip_into {
            self.assign_after(SaveKey::Endlinechar, AssignValue::Endlinechar(new_value));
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
        let old = self.counts[slot];
        let skip_into = self.assign_before(
            SaveKey::Count(i),
            global,
            old == value,
            AssignValue::Count(old),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::Count(other, ..) if *other == i));
            self.count_levels[slot] = 1;
        } else if self.saves_locally(global) {
            // `word_define` is `eq_word_define` locally (tex.web:22774), so a
            // second assignment at the same level replaces the register and
            // pushes nothing: `\advance\count15` twice in a group is one
            // save, which is what fixes the restore order at trip.tex:57.
            let level = self.current_level();
            if self.count_levels[slot] != level {
                let entry =
                    Save::Count(i, self.counts[slot], self.count_levels[slot]);
                if Self::is_sparse_register(i) {
                    self.save_sparse(entry);
                } else {
                    self.save.push(entry);
                }
                self.count_levels[slot] = level;
            }
        }
        self.counts[slot] = value;
        if slot < REGISTERS {
            if value != 0 {
                self.count_high = self.count_high.max(slot + 1);
            }
        } else if value != UNUSED_ATTRIBUTE {
            self.attribute_high = self.attribute_high.max(slot - REGISTERS + 1);
        }
        if !skip_into {
            self.assign_after(SaveKey::Count(i), AssignValue::Count(value));
        }
    }

    /// Assign a dimension register, in scaled points.
    pub fn set_dimen(&mut self, i: u16, value: i32, global: bool) {
        let slot = usize::from(i);
        let old = self.dimens[slot];
        let skip_into = self.assign_before(
            SaveKey::Dimen(i),
            global,
            old == value,
            AssignValue::Dimen(old),
        );
        if skip_into {
            return;
        }
        if global {
            // `geq_word_define` sets `xeq_level:=level_one` and does not
            // look at the save stack at all (tex.web:6021); the restore at
            // the end of the group is what has to notice.
            self.dimen_levels[slot] = 1;
        } else if self.saves_locally(global) {
            // `eq_define` saves a value once per group: a second assignment
            // at the same level only replaces the register, and the level
            // it was saved at is what says so (tex.web:5995).  Without the
            // level a document that assigns a register a million times in
            // one group makes a million entries, and every `\global`
            // assignment afterwards walks all of them.
            let level = self.current_level();
            if self.dimen_levels[slot] != level {
                let entry =
                    Save::Dimen(i, self.dimens[slot], self.dimen_levels[slot]);
                if Self::is_sparse_register(i) {
                    self.save_sparse(entry);
                } else {
                    self.save.push(entry);
                }
                self.dimen_levels[slot] = level;
            }
        }
        self.assigns += 1;
        self.dimens[slot] = value;
        if value != 0 {
            self.dimen_high = self.dimen_high.max(slot + 1);
        }
        if !skip_into {
            self.assign_after(SaveKey::Dimen(i), AssignValue::Dimen(value));
        }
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

    /// One past the highest token register that has ever held a list.
    #[must_use]
    pub(crate) fn toks_high(&self) -> usize {
        self.toks_high.min(self.toks.len())
    }

    /// The pointer-identity token of a token register, 0 for the shared
    /// empty list (`null`).
    #[must_use]
    pub fn toks_id(&self, i: u16) -> u32 {
        self.toks_ids[usize::from(i)]
    }

    /// Allocate a fresh token-list pointer identity (`get_avail`).
    pub fn fresh_toks_id(&mut self) -> u32 {
        let id = self.next_toks_id;
        self.next_toks_id = self.next_toks_id.wrapping_add(1);
        if self.next_toks_id == 0 {
            self.next_toks_id = 1;
        }
        id
    }

    /// Assign a token register, saving the old list unless the assignment is
    /// global.
    pub fn set_toks(&mut self, i: u16, value: Vec<Spanned>, global: bool) {
        let id = self.fresh_toks_id();
        self.set_toks_with_id(i, value, id, global);
    }

    /// Assign a token register carrying the identity of the scanned list.
    /// An empty list is TeX's shared `null` pointer (identity 0); two
    /// references to the same non-empty list are the same pointer, which is
    /// what makes `{reassigning \toks...}` appear (etex.ch:6017).
    pub fn set_toks_with_id(
        &mut self,
        i: u16,
        value: Vec<Spanned>,
        id: u32,
        global: bool,
    ) {
        let slot = usize::from(i);
        let (value, id) = if value.is_empty() {
            (Vec::new(), 0)
        } else if id == 0 {
            (value, self.fresh_toks_id())
        } else {
            (value, id)
        };
        let old_id = self.toks_ids[slot];
        let same = old_id == id;
        let skip_into = if self.tracing_assigns() {
            self.assign_before(
                SaveKey::Toks(i),
                global,
                same,
                AssignValue::Toks(self.toks[slot].clone()),
            )
        } else {
            !global && same
        };
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::Toks(other, ..) if *other == i));
            self.toks_levels[slot] = 1;
        } else if self.saves_locally(global) {
            let level = self.current_level();
            if self.toks_levels[slot] != level {
                let old = std::mem::take(&mut self.toks[slot]);
                let old_level = self.toks_levels[slot];
                let entry = Save::Toks(i, old, old_id, old_level);
                if Self::is_sparse_register(i) {
                    self.save_sparse(entry);
                } else {
                    self.save.push(entry);
                }
                self.toks_levels[slot] = level;
            }
        }
        if !value.is_empty() {
            self.toks_high = self.toks_high.max(slot + 1);
        }
        self.toks[slot] = value;
        self.toks_ids[slot] = id;
        if self.tracing_assigns() {
            self.assign_after(
                SaveKey::Toks(i),
                AssignValue::Toks(self.toks[slot].clone()),
            );
        }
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

    /// Allocate a fresh glue specification identity, as `new_spec` does.
    pub fn fresh_glue_id(&mut self) -> u32 {
        let id = self.next_glue_id;
        self.next_glue_id = self.next_glue_id.wrapping_add(1);
        if self.next_glue_id == 0 {
            self.next_glue_id = 1;
        }
        id
    }

    /// The pointer-identity token of a glue register.
    #[must_use]
    pub fn skip_id(&self, i: u16) -> u32 {
        self.skip_ids[usize::from(i)]
    }

    /// Assign a glue register with a fresh specification pointer.
    pub fn set_skip(&mut self, i: u16, value: Glue, global: bool) {
        let id = self.fresh_glue_id();
        self.set_skip_with_id(i, value, id, global);
    }

    /// Assign a glue register carrying the identity of the scanned
    /// specification.  TeX compares the pointer (`equiv(p)=e`), so the same
    /// pointer is `{reassigning ...}` even when it prints the same
    /// (`etex.ch:6017`).
    pub fn set_skip_with_id(&mut self, i: u16, value: Glue, id: u32, global: bool) {
        let slot = usize::from(i);
        let (value, id) = canonical_glue_id(value, id);
        let old = self.skips[slot];
        let old_id = self.skip_ids[slot];
        let skip_into = self.assign_before(
            SaveKey::Skip(i),
            global,
            old_id == id,
            AssignValue::Skip(old),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::Skip(other, ..) if *other == i));
            self.skip_levels[slot] = 1;
        } else if self.saves_locally(global) {
            let level = self.current_level();
            if self.skip_levels[slot] != level {
                let entry = Save::Skip(i, old, old_id, self.skip_levels[slot]);
                if Self::is_sparse_register(i) {
                    self.save_sparse(entry);
                } else {
                    self.save.push(entry);
                }
                self.skip_levels[slot] = level;
            }
        }
        self.skips[slot] = value;
        self.skip_ids[slot] = id;
        if value != Glue::default() {
            self.skip_high = self.skip_high.max(slot + 1);
        }
        self.assign_after(SaveKey::Skip(i), AssignValue::Skip(value));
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

    /// A box register for in-place modification, as `alter_box_dimen`
    /// (tex.web:23264) writes the node's dimensions without saving it.
    pub fn box_register_mut(&mut self, i: u16) -> Option<&mut Node> {
        self.boxes[usize::from(i)].as_mut()
    }

    /// Store a box in a box register, saving the old contents unless the
    /// assignment is global.
    pub fn set_box_register(&mut self, i: u16, value: Option<Node>, global: bool) {
        let slot = usize::from(i);
        // A box is a pointer in TeX; every \setbox is "changing".
        let skip_into = if self.tracing_assigns() {
            self.assign_before(
                SaveKey::Box(i),
                global,
                false,
                AssignValue::Box(self.boxes[slot].clone()),
            )
        } else {
            false
        };
        if global {
            self.supersede(|entry| matches!(entry, Save::Box(other, ..) if *other == i));
            self.box_levels[slot] = 1;
        } else if self.saves_locally(global) {
            let level = self.current_level();
            if self.box_levels[slot] != level {
                let entry = Save::Box(
                    i,
                    self.boxes[slot].clone(),
                    self.box_levels[slot],
                );
                if Self::is_sparse_register(i) {
                    self.save_sparse(entry);
                } else {
                    self.save.push(entry);
                }
                self.box_levels[slot] = level;
            }
        }
        self.boxes[slot] = value;
        if !skip_into && self.tracing_assigns() {
            self.assign_after(
                SaveKey::Box(i),
                AssignValue::Box(self.boxes[slot].clone()),
            );
        }
    }

    /// Empty a box register without saving it: `\box` takes the box "at the
    /// same level" (tex.web:20945), so a group does not put it back.
    pub fn take_box_register(&mut self, i: u16) -> Option<Node> {
        self.boxes[usize::from(i)].take()
    }

    /// Replace a box register without saving it: `\vsplit` keeps the box's
    /// `eq_level` (tex.web:19063), so a group neither puts the old box back
    /// nor is an earlier `\setbox`'s saved value superseded.
    pub fn replace_box_register(&mut self, i: u16, value: Option<Node>) {
        self.boxes[usize::from(i)] = value;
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
        // `\deadcycles` and `\insertpenalties` are page quantities, not
        // eqtb words with a saved value: `alter_integer` (tex.web:23255)
        // assigns the global directly, so a group neither saves nor
        // restores them.  `\badness` is TeX's `last_badness` global
        // (`tex.web:13044`), written by hpack/vpackage and never restored
        // by a group either.
        if matches!(
            p,
            IntPar::DeadCycles | IntPar::InsertPenalties | IntPar::Badness
        ) {
            self.int_pars[slot] = value;
            return;
        }
        // \prevgraf lives in the current list in TeX (set_prev_graf,
        // tex.web:5722), not in the eqtb, so its assignment is not traced.
        let traced = p != IntPar::PrevGraf;
        let skip_into = if traced {
            self.assign_before(
                SaveKey::IntPar(p),
                global,
                self.int_pars[slot] == value,
                AssignValue::IntPar(self.int_pars[slot]),
            )
        } else {
            false
        };
        if skip_into {
            return;
        }
        if global {
            // `geq_word_define` sets `xeq_level:=level_one` and does not look
            // at the save stack (tex.web:6021); the restore at the end of the
            // group is what has to notice.
            self.supersede(|entry| matches!(entry, Save::IntPar(other, ..) if *other == p));
            self.int_par_levels[slot] = 1;
        } else if self.saves_locally(global) {
            // One save per slot per group: `eq_word_define` saves only while
            // `xeq_level[p]<>cur_level` (tex.web:6004).  Pushing on every
            // assignment made a paragraph parameter that `normal_paragraph`
            // clears save a second time, which is what put its `{restoring}`
            // line in the wrong place.
            let level = self.current_level();
            if self.int_par_levels[slot] != level {
                self.save.push(Save::IntPar(p, self.int_pars[slot], self.int_par_levels[slot]));
                self.int_par_levels[slot] = level;
            }
        }
        self.int_pars[slot] = value;
        if traced && !skip_into {
            self.assign_after(SaveKey::IntPar(p), AssignValue::IntPar(value));
        }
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
        // `\prevdepth` is not a parameter but the current list's `aux` field
        // (`alter_aux`, tex.web:23227): the assignment writes `cur_list.aux`
        // and nothing goes on the save stack, so a group neither saves nor
        // restores it.  That is what lets plain.tex's
        // `\noalign{\kern-\p@\nointerlineskip}` silence the interline glue
        // of the row that follows it.  The per-level value is stacked by
        // `push_level`/`pop_level` instead, like `push_nest`/`pop_nest`.
        if p == DimenPar::Prevdepth {
            self.dimen_pars[slot] = value;
            return;
        }
        let skip_into = self.assign_before(
            SaveKey::DimenPar(p),
            global,
            self.dimen_pars[slot] == value,
            AssignValue::DimenPar(self.dimen_pars[slot]),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::DimenPar(other, ..) if *other == p));
            self.dimen_par_levels[slot] = 1;
        } else if self.saves_locally(global) {
            let level = self.current_level();
            if self.dimen_par_levels[slot] != level {
                self.save.push(Save::DimenPar(p, self.dimen_pars[slot], self.dimen_par_levels[slot]));
                self.dimen_par_levels[slot] = level;
            }
        }
        self.dimen_pars[slot] = value;
        if !skip_into {
            self.assign_after(SaveKey::DimenPar(p), AssignValue::DimenPar(value));
        }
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

    /// The pointer-identity token of a muglue register.
    #[must_use]
    pub fn mu_skip_id(&self, i: u16) -> u32 {
        self.mu_skip_ids[usize::from(i)]
    }

    /// Assign a muglue register with a fresh specification pointer.
    pub fn set_mu_skip(&mut self, i: u16, value: Glue, global: bool) {
        let id = self.fresh_glue_id();
        self.set_mu_skip_with_id(i, value, id, global);
    }

    /// Assign a muglue register carrying the scanned specification identity.
    pub fn set_mu_skip_with_id(&mut self, i: u16, value: Glue, id: u32, global: bool) {
        let slot = usize::from(i);
        let (value, id) = canonical_glue_id(value, id);
        let old = self.mu_skips[slot];
        let old_id = self.mu_skip_ids[slot];
        let skip_into = self.assign_before(
            SaveKey::MuSkip(i),
            global,
            old_id == id,
            AssignValue::MuSkip(old),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::MuSkip(other, ..) if *other == i));
            self.mu_skip_levels[slot] = 1;
        } else if self.saves_locally(global) {
            let level = self.current_level();
            if self.mu_skip_levels[slot] != level {
                let entry =
                    Save::MuSkip(i, old, old_id, self.mu_skip_levels[slot]);
                if Self::is_sparse_register(i) {
                    self.save_sparse(entry);
                } else {
                    self.save.push(entry);
                }
                self.mu_skip_levels[slot] = level;
            }
        }
        self.mu_skips[slot] = value;
        self.mu_skip_ids[slot] = id;
        if value != Glue::default() {
            self.mu_skip_high = self.mu_skip_high.max(slot + 1);
        }
        self.assign_after(SaveKey::MuSkip(i), AssignValue::MuSkip(value));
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

    /// The paragraph's shape (`\parshape`), empty when there is none.
    #[must_use]
    pub fn par_shape(&self) -> &[(Scaled, Scaled)] {
        &self.par_shape
    }

    /// Assign `\parshape`.  The old shape is saved, because a list
    /// environment sets one inside a group and expects the paragraph after
    /// it to be full width again (tex.web:23285).
    pub fn set_par_shape(&mut self, value: Vec<(Scaled, Scaled)>, global: bool) {
        // The shape is a pointer in TeX; two lists with the same lines are
        // still different pointers, so only the null shape reassigns.
        let same = self.par_shape.is_empty() && value.is_empty();
        let old_len = self.par_shape.len();
        let new_len = value.len();
        let skip_into = self.assign_before(
            SaveKey::ParShape,
            global,
            same,
            AssignValue::ParShape(old_len),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::ParShape(_)));
        } else if self.saves_locally(global) {
            self.save
                .push(Save::ParShape(std::mem::take(&mut self.par_shape)));
        }
        self.par_shape = value;
        if !skip_into {
            self.assign_after(SaveKey::ParShape, AssignValue::ParShape(new_len));
        }
    }

    /// One of e-TeX's penalty arrays (`\clubpenalties` and friends).
    #[must_use]
    pub fn penalty_array(&self, which: PenaltyArray) -> &[i32] {
        &self.penalty_arrays[which.index()]
    }

    /// Assign a penalty array.  Like `\parshape`, the array is a pointer in
    /// TeX, so only the null array reassigns without touching the stack.
    pub fn set_penalty_array(&mut self, which: PenaltyArray, value: Vec<i32>, global: bool) {
        let slot = which.index();
        let same = self.penalty_arrays[slot].is_empty() && value.is_empty();
        let old_len = self.penalty_arrays[slot].len();
        let old_first = self.penalty_arrays[slot].first().copied().unwrap_or(0);
        let new_len = value.len();
        let new_first = value.first().copied().unwrap_or(0);
        let skip_into = self.assign_before(
            SaveKey::PenaltyArray(which),
            global,
            same,
            AssignValue::PenaltyArray(which, old_len, old_first),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::PenaltyArray(w, _) if *w == which));
        } else if self.saves_locally(global) {
            self.save.push(Save::PenaltyArray(
                which,
                std::mem::take(&mut self.penalty_arrays[slot]),
            ));
        }
        self.penalty_arrays[slot] = value;
        if !skip_into {
            self.assign_after(
                SaveKey::PenaltyArray(which),
                AssignValue::PenaltyArray(which, new_len, new_first),
            );
        }
    }

    /// The value of the penalty node appended last (`\lastpenalty`).
    pub fn last_penalty(&self) -> i32 {
        self.last_penalty
    }

    /// Remember the tail penalty, or forget it when something else is
    /// appended.
    pub fn set_last_penalty(&mut self, value: i32) {
        self.last_penalty = value;
    }

    /// The glue node at the tail (`\lastskip`), or zero glue.
    #[must_use]
    pub fn last_skip(&self) -> Glue {
        self.last_skip
    }

    /// The pointer-identity token of the tail glue, for `\lastskip`.
    #[must_use]
    pub fn last_skip_id(&self) -> u32 {
        self.last_skip_id
    }

    /// Remember the tail glue, or forget it when something else is appended.
    pub fn set_last_skip(&mut self, value: Glue) {
        self.last_skip = value;
        self.last_skip_id = self.fresh_glue_id();
    }

    /// The type of the tail node (`\lastnodetype`), or -1 when the list is
    /// empty.
    #[must_use]
    pub fn last_node_type(&self) -> i32 {
        self.last_node_type
    }

    /// Remember the type of the node that just joined the list, or -1 when
    /// the list became empty.
    pub fn set_last_node_type(&mut self, value: i32) {
        self.last_node_type = value;
    }

    /// The pointer-identity token of a glue parameter.
    #[must_use]
    pub fn glue_par_id(&self, p: GluePar) -> u32 {
        self.glue_par_ids[p.index()]
    }

    /// Assign a glue parameter with a fresh specification pointer.
    pub fn set_glue_par(&mut self, p: GluePar, value: Glue, global: bool) {
        let id = self.fresh_glue_id();
        self.set_glue_par_with_id(p, value, id, global);
    }

    /// Assign a glue parameter carrying the scanned specification identity.
    pub fn set_glue_par_with_id(&mut self, p: GluePar, value: Glue, id: u32, global: bool) {
        self.set_glue_par_impl(p, value, id, global, true);
    }

    /// Assign a glue parameter without `trap_zero_glue`, as the alignment
    /// preamble's `\tabskip` does (`tex.web:15436`).
    pub fn set_glue_par_raw(&mut self, p: GluePar, value: Glue, id: u32, global: bool) {
        self.set_glue_par_impl(p, value, id, global, false);
    }

    fn set_glue_par_impl(
        &mut self,
        p: GluePar,
        value: Glue,
        id: u32,
        global: bool,
        trap_zero: bool,
    ) {
        let slot = p.index();
        let (value, id) = if trap_zero {
            canonical_glue_id(value, id)
        } else {
            (value, id)
        };
        let old = self.glue_pars[slot];
        let old_id = self.glue_par_ids[slot];
        let skip_into = self.assign_before(
            SaveKey::GluePar(p),
            global,
            old_id == id,
            AssignValue::GluePar(old),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::GluePar(other, ..) if *other == p));
        } else if self.saves_locally(global) {
            self.save.push(Save::GluePar(p, old, old_id));
        }
        self.glue_pars[slot] = value;
        self.glue_par_ids[slot] = id;
        self.assign_after(SaveKey::GluePar(p), AssignValue::GluePar(value));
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
        let skip_into = if self.tracing_assigns() {
            self.assign_before(
                SaveKey::ToksPar(p),
                global,
                false,
                AssignValue::ToksPar(self.toks_pars[slot].clone()),
            )
        } else {
            false
        };
        if global {
            self.supersede(|entry| matches!(entry, Save::ToksPar(other, _) if *other == p));
        } else if self.saves_locally(global) {
            self.save
                .push(Save::ToksPar(p, std::mem::take(&mut self.toks_pars[slot])));
        }
        self.toks_pars[slot] = value;
        if !skip_into && self.tracing_assigns() {
            self.assign_after(
                SaveKey::ToksPar(p),
                AssignValue::ToksPar(self.toks_pars[slot].clone()),
            );
        }
    }

    /// The current text of one mark value for `class` (etex.ch:7908).
    ///
    /// Class 0 reads e-TeX's `cur_mark` slots, stored in the token
    /// parameters; every other class reads the sparse mark-class state.  A
    /// missing mark and an empty token list both read as an empty slice,
    /// which is what the expander inserts.
    #[must_use]
    pub fn mark(&self, class: u16, kind: MarkKind) -> &[Spanned] {
        if class == 0 {
            return self.toks_par(kind.toks_par());
        }
        self.mark_classes
            .get(&class)
            .and_then(|state| state.value(kind).as_deref())
            .unwrap_or(&[])
    }

    /// The stored sparse state of the non-zero mark classes, in class
    /// order, for the format writer.
    pub fn mark_class_states(&self) -> impl Iterator<Item = (u16, &MarkClassState)> {
        self.mark_classes.iter().map(|(&class, state)| (class, state))
    }

    /// Restore one mark class from a format image.
    pub fn set_mark_class_state(&mut self, class: u16, state: MarkClassState) {
        if class == 0 || state.is_empty() {
            self.mark_classes.remove(&class);
        } else {
            self.mark_classes.insert(class, state);
        }
    }

    /// `fire_up_init`/`fire_up_done` and the page scan of `fire_up`, for
    /// every mark class (etex.ch:5859, 5867, 5878, 5883).
    ///
    /// `page` holds the first and last mark each class contributed to the
    /// page about to be shipped, collected from the vlist nodes before the
    /// break.  Class 0 and the sparse classes follow e-TeX's slightly
    /// different rules: class 0 keeps an empty `\botmark` as a non-null
    /// token list, while a non-zero class discards an empty one when it
    /// becomes the new `\topmark` (etex.ch:5867).
    pub(crate) fn apply_fire_up_marks(&mut self, page: &PageMarkMap) {
        // Class 0: tex.web:19719, 19727, 19764.
        let old_bot = self.toks_par(ToksPar::BotMark).to_vec();
        self.set_toks_par(ToksPar::TopMark, old_bot.clone(), true);
        if let Some((first, bot)) = page.get(&0) {
            if let Some(first) = first {
                self.set_toks_par(ToksPar::FirstMark, first.clone(), true);
            }
            if let Some(bot) = bot {
                self.set_toks_par(ToksPar::BotMark, bot.clone(), true);
            }
        } else {
            // A page with no marks keeps the previous otmark for both
            // irstmark and otmark (tex.web:19730).
            self.set_toks_par(ToksPar::FirstMark, old_bot, true);
        }

        // Non-zero classes: e-TeX's sa_mark tree, walked for every class
        // that already has state or contributes a mark to this page.
        let mut classes: Vec<u16> = self.mark_classes.keys().copied().collect();
        for &class in page.keys() {
            if class != 0 && !self.mark_classes.contains_key(&class) {
                classes.push(class);
            }
        }
        classes.sort_unstable();
        classes.dedup();
        for class in classes {
            let old = self.mark_classes.get(&class).cloned().unwrap_or_default();
            let mut state = old.clone();
            if let Some(bot) = old.bot {
                state.first = None;
                if bot.is_empty() {
                    state.top = None;
                    state.bot = None;
                } else {
                    state.top = Some(bot.clone());
                    state.bot = Some(bot);
                }
            }
            if let Some((first, bot)) = page.get(&class) {
                if state.first.is_none() {
                    state.first = first.clone();
                }
                if let Some(bot) = bot {
                    state.bot = Some(bot.clone());
                }
            }
            if state.top.is_some() && state.first.is_none() {
                state.first = state.top.clone();
            }
            if state.is_empty() {
                self.mark_classes.remove(&class);
            } else {
                self.mark_classes.insert(class, state);
            }
        }
    }

    /// LuaTeX's `\clearmarks<n>`: wipe all five mark values of a class.
    pub fn clear_marks(&mut self, class: u16) {
        if class == 0 {
            for kind in [MarkKind::Top, MarkKind::First, MarkKind::Bot, MarkKind::SplitFirst, MarkKind::SplitBot] {
                self.set_toks_par(kind.toks_par(), Vec::new(), true);
            }
        } else {
            self.mark_classes.remove(&class);
        }
    }

    /// `vsplit_init` (etex.ch:5840): discard the split marks of every class
    /// before a new `\vsplit`, freeing classes that then hold no mark.
    pub(crate) fn clear_split_marks(&mut self) {
        self.set_toks_par(ToksPar::SplitFirstMark, Vec::new(), true);
        self.set_toks_par(ToksPar::SplitBotMark, Vec::new(), true);
        self.mark_classes.retain(|_, state| {
            state.split_first = None;
            state.split_bot = None;
            !state.is_empty()
        });
    }

    /// Record the first and last mark of every class in a `\vsplit` head
    /// (etex.ch:5849).  The caller has already run [`Self::clear_split_marks`].
    pub(crate) fn set_split_marks(&mut self, marks: &SplitMarkMap) {
        for (&class, (first, last)) in marks {
            if class == 0 {
                self.set_toks_par(ToksPar::SplitFirstMark, first.clone(), true);
                self.set_toks_par(ToksPar::SplitBotMark, last.clone(), true);
            } else {
                let state = self.mark_classes.entry(class).or_default();
                state.split_first = Some(first.clone());
                state.split_bot = Some(last.clone());
            }
        }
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
        let old = self.codes[slot][usize::from(ch)];
        let skip_into = self.assign_before(
            SaveKey::Code(kind, ch),
            global,
            old == value,
            AssignValue::Code(old),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(
                |entry| matches!(entry, Save::Code(other, ch2, _) if *other == kind && *ch2 == ch),
            );
        } else if self.saves_locally(global) {
            self.save
                .push(Save::Code(kind, ch, self.codes[slot][usize::from(ch)]));
        }
        self.codes[slot][usize::from(ch)] = value;
        if !skip_into {
            self.assign_after(SaveKey::Code(kind, ch), AssignValue::Code(value));
        }
    }

    /// A character code from one of the five tables, keyed by scalar.
    ///
    /// Under xetex the three tables that have a sparse part look there first;
    /// a scalar below 256 and the pdftex tables read the dense array, so the
    /// common path is one index as before.  A scalar above 255 with no entry
    /// reads `wide_default`.
    #[must_use]
    pub fn code_at(&self, kind: Code, ch: u32) -> i32 {
        if let Some(slot) = kind.wide_index() {
            if let Some(&value) = self.wide_codes[slot].get(&ch) {
                return value;
            }
        }
        match u8::try_from(ch) {
            Ok(narrow) => self.codes[kind.index()][usize::from(narrow)],
            Err(_) => kind.wide_default(),
        }
    }

    /// Assign a character code, keyed by scalar.  A scalar below 256 goes to
    /// the dense table through `set_code`; above it, the sparse part takes the
    /// entry and the save stack restores it like any other assignment.
    ///
    /// The math tables keep their scalar-keyed entries in `wide_math` and
    /// `wide_del`, so they are not handled here; `do_code` routes them first.
    pub fn set_code_at(&mut self, kind: Code, ch: u32, value: i32, global: bool) {
        if let Ok(narrow) = u8::try_from(ch) {
            self.set_code(kind, narrow, value, global);
            return;
        }
        let Some(slot) = kind.wide_index() else {
            return;
        };
        if global {
            self.supersede(
                |entry| matches!(entry, Save::WideCode(other, ch2, _) if *other == kind && *ch2 == ch),
            );
        } else if self.saves_locally(global) {
            let old = self.wide_codes[slot].get(&ch).copied();
            self.save.push(Save::WideCode(kind, ch, old));
        }
        self.wide_codes[slot].insert(ch, value);
    }

    /// The sparse part of a code table, empty for the two math tables, whose
    /// entries live in `wide_math_codes` and `wide_del_codes`.
    #[must_use]
    pub fn wide_codes(&self, kind: Code) -> &BTreeMap<u32, i32> {
        static EMPTY: BTreeMap<u32, i32> = BTreeMap::new();
        match kind.wide_index() {
            Some(slot) => &self.wide_codes[slot],
            None => &EMPTY,
        }
    }

    /// Put one sparse entry back when a format is loaded.
    pub fn restore_wide_code(&mut self, kind: Code, ch: u32, value: i32) {
        if let Some(slot) = kind.wide_index() {
            self.wide_codes[slot].insert(ch, value);
        }
    }
    /// The wide math code of a scalar (XeTeX's math_code table).
    ///
    /// A scalar with no entry falls back to the dense table's initial value
    /// packed into XeTeX's layout: class in bits 21..23, family in 24..31 and
    /// the scalar in 0..20.  For a scalar above 255 the initial value is the
    /// scalar in family and class zero, as xetex.web:5748 sets it.
    #[must_use]
    pub fn wide_math_code(&self, ch: u32) -> u32 {
        if let Some(&value) = self.wide_math.get(&ch) {
            return value;
        }
        if let Ok(narrow) = u8::try_from(ch) {
            return pack_math_code(self.codes[Code::Math.index()][usize::from(narrow)]);
        }
        ch & CHAR_FIELD
    }

    /// Assign the wide math code of a scalar.
    pub fn set_wide_math_code(&mut self, ch: u32, value: u32, global: bool) {
        if global {
            self.supersede(|entry| matches!(entry, Save::WideMath(c, _) if *c == ch));
        } else if self.saves_locally(global) {
            let old = self.wide_math.get(&ch).copied();
            self.save.push(Save::WideMath(ch, old));
        }
        self.wide_math.insert(ch, value);
    }

    /// The wide delimiter code of a scalar.
    #[must_use]
    pub fn wide_del_code(&self, ch: u32) -> u32 {
        if let Some(&value) = self.wide_del.get(&ch) {
            return value;
        }
        match u8::try_from(ch) {
            Ok(narrow) => self.codes[Code::Delimiter.index()][usize::from(narrow)] as u32,
            // del_code starts at -1, "no delimiter" (xetex.web:6194).
            Err(_) => u32::MAX,
        }
    }

    /// Assign the wide delimiter code of a scalar.
    pub fn set_wide_del_code(&mut self, ch: u32, value: u32, global: bool) {
        if global {
            self.supersede(|entry| matches!(entry, Save::WideDelimiter(c, _) if *c == ch));
        } else if self.saves_locally(global) {
            let old = self.wide_del.get(&ch).copied();
            self.save.push(Save::WideDelimiter(ch, old));
        }
        self.wide_del.insert(ch, value);
    }

    /// The wide math table, for the format writer.
    #[must_use]
    pub fn wide_math_codes(&self) -> &BTreeMap<u32, u32> {
        &self.wide_math
    }

    /// The wide delimiter table, for the format writer.
    #[must_use]
    pub fn wide_del_codes(&self) -> &BTreeMap<u32, u32> {
        &self.wide_del
    }

    /// Put one entry back when a format is loaded.
    pub fn restore_wide_math(&mut self, ch: u32, value: u32) {
        self.wide_math.insert(ch, value);
    }

    /// Put one delimiter entry back when a format is loaded.
    pub fn restore_wide_del(&mut self, ch: u32, value: u32) {
        self.wide_del.insert(ch, value);
    }

    /// The token list between two character classes, empty when unset.
    #[must_use]
    pub fn inter_char_toks(&self, key: u32) -> &[Spanned] {
        self.inter_char_toks
            .get(&key)
            .map_or(&[], Vec::as_slice)
    }

    /// Assign the token list between two character classes.
    pub fn set_inter_char_toks(&mut self, key: u32, value: Vec<Spanned>, global: bool) {
        if global {
            self.supersede(|entry| matches!(entry, Save::InterCharToks(k, _) if *k == key));
        } else if self.saves_locally(global) {
            let old = self.inter_char_toks.get(&key).cloned();
            self.save.push(Save::InterCharToks(key, old));
        }
        self.inter_char_toks.insert(key, value);
    }

    /// The sparse table, for the format writer.
    #[must_use]
    pub fn inter_char_toks_map(&self) -> &BTreeMap<u32, Vec<Spanned>> {
        &self.inter_char_toks
    }

    /// Put one list back when a format is loaded.
    pub fn restore_inter_char_toks(&mut self, key: u32, value: Vec<Spanned>) {
        self.inter_char_toks.insert(key, value);
    }

    /// Open a group: everything assigned from now on is undone by `end_group`.
    pub fn begin_group(&mut self) {
        self.boundaries.push(self.save.len());
    }

    /// Close a group.  Returns the restorations the caller must apply, or
    /// `None` if no group was open.
    pub fn end_group(&mut self) -> Option<Vec<Undo>> {
        self.end_group_with_restores().map(|(undos, _)| undos)
    }

    /// Close a group, reporting what was restored so that the interpreter
    /// can print `{restoring ...}` lines when `\tracingrestores` is
    /// positive (`restore_trace`, tex.web:6095).
    ///
    /// TeX keeps one save entry per slot per group (`eq_save`,
    /// tex.web:5995) and prints one line for it; this port pushes an entry
    /// for every local assignment, so the reporter keeps only the first
    /// entry of each slot in the group.  That entry holds the value from
    /// before the group, which is what `show_eqtb` prints when the group
    /// ends.
    pub fn end_group_with_restores(&mut self) -> Option<(Vec<Undo>, Vec<RestoreEvent>)> {
        let boundary = self.boundaries.pop()?;
        let mut tracing = self.int_par(IntPar::TracingRestores) > 0;
        // A slot's first save in this group is the one TeX would have
        // written; later saves of the same slot restore intermediate values
        // and print nothing.
        let span = self.save.len() - boundary;
        let mut reported = if tracing {
            vec![false; span]
        } else {
            Vec::new()
        };
        if tracing {
            let mut seen: Vec<SaveKey> = Vec::new();
            for pos in (boundary..self.save.len()).rev() {
                let Some(key) = self.save[pos].key() else {
                    continue;
                };
                if !seen.contains(&key) {
                    seen.push(key);
                    reported[pos - boundary] = true;
                }
            }
        }
        let mut undos = Vec::new();
        let mut events = Vec::new();
        let mut pos = self.save.len();
        while pos > boundary {
            pos -= 1;
            let report = tracing && reported[pos - boundary];
            match self.save.pop().expect("length checked") {
                Save::SparseStart {
                    prev_len,
                    prev_level,
                } => {
                    self.restore_sparse_chain(prev_len, prev_level, tracing, &mut events);
                }
                Save::Nothing(key) => {
                    if report {
                        events.push(RestoreEvent {
                            key,
                            retained: true,
                        });
                    }
                }
                Save::Meaning(cs, old, level) => {
                    let slot = cs.index() as usize;
                    let mut retained = false;
                    if slot >= self.meanings.len() {
                    } else if self.levels[slot] == 1 {
                        // Set globally after the save: the save gives way.
                        self.release(old);
                        retained = true;
                    } else {
                        let current = std::mem::replace(&mut self.meanings[slot], old);
                        self.release(current);
                        self.levels[slot] = level;
                        self.meaning_epoch = self.meaning_epoch.wrapping_add(1);
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Meaning(cs),
                            retained,
                        });
                    }
                }
                Save::Catcode(ch, old) => {
                    undos.push(Undo::Catcode(ch, old));
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Catcode(ch),
                            retained: false,
                        });
                    }
                }
                Save::Endlinechar(old) => {
                    undos.push(Undo::Endlinechar(old));
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Endlinechar,
                            retained: false,
                        });
                    }
                }
                Save::Count(i, old, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.count_levels.get(slot).copied() != Some(1) {
                        self.counts[slot] = old;
                        if let Some(at) = self.count_levels.get_mut(slot) {
                            *at = level;
                        }
                    } else {
                        retained = true;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Count(i),
                            retained,
                        });
                    }
                }
                Save::Dimen(i, old, level) => {
                    // A value set `\global` after the save is at level one
                    // and stays: the save is what has to give way.
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.dimen_levels.get(slot).copied() != Some(1) {
                        self.dimens[slot] = old;
                        if let Some(at) = self.dimen_levels.get_mut(slot) {
                            *at = level;
                        }
                    } else {
                        retained = true;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Dimen(i),
                            retained,
                        });
                    }
                }
                Save::IntPar(p, old, level) => {
                    // A value set `\global` after the save is at level one
                    // and stays: the save is what has to give way.
                    let slot = p.index();
                    let mut retained = false;
                    if self.int_par_levels.get(slot).copied() != Some(1) {
                        self.int_pars[slot] = old;
                        if let Some(at) = self.int_par_levels.get_mut(slot) {
                            *at = level;
                        }
                    } else {
                        retained = true;
                    }
                    if p == IntPar::TracingRestores {
                        tracing = self.int_pars[slot] > 0;
                    }
                    if report && tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::IntPar(p),
                            retained,
                        });
                    }
                }
                Save::Code(kind, ch, old) => {
                    self.codes[kind.index()][usize::from(ch)] = old;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Code(kind, ch),
                            retained: false,
                        });
                    }
                }
                Save::WideMath(ch, old) => match old {
                    Some(value) => {
                        self.wide_math.insert(ch, value);
                    }
                    None => {
                        self.wide_math.remove(&ch);
                    }
                },
                Save::WideDelimiter(ch, old) => match old {
                    Some(value) => {
                        self.wide_del.insert(ch, value);
                    }
                    None => {
                        self.wide_del.remove(&ch);
                    }
                },
                Save::WideCode(kind, ch, old) => {
                    if let Some(slot) = kind.wide_index() {
                        match old {
                            Some(value) => {
                                self.wide_codes[slot].insert(ch, value);
                            }
                            None => {
                                self.wide_codes[slot].remove(&ch);
                            }
                        }
                    }
                }
                Save::InterCharToks(key, old) => match old {
                    Some(value) => {
                        self.inter_char_toks.insert(key, value);
                    }
                    None => {
                        self.inter_char_toks.remove(&key);
                    }
                },
                Save::Toks(i, old, old_id, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.toks_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.toks[slot] = old;
                        self.toks_ids[slot] = old_id;
                        self.toks_levels[slot] = level;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Toks(i),
                            retained,
                        });
                    }
                }
                Save::Skip(i, old, old_id, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.skip_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.skips[slot] = old;
                        self.skip_ids[slot] = old_id;
                        self.skip_levels[slot] = level;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Skip(i),
                            retained,
                        });
                    }
                }
                Save::MuSkip(i, old, old_id, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.mu_skip_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.mu_skips[slot] = old;
                        self.mu_skip_ids[slot] = old_id;
                        self.mu_skip_levels[slot] = level;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::MuSkip(i),
                            retained,
                        });
                    }
                }
                Save::DimenPar(p, old, level) => {
                    let slot = p.index();
                    let mut retained = false;
                    if self.dimen_par_levels.get(slot).copied() != Some(1) {
                        self.dimen_pars[slot] = old;
                        if let Some(at) = self.dimen_par_levels.get_mut(slot) {
                            *at = level;
                        }
                    } else {
                        retained = true;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::DimenPar(p),
                            retained,
                        });
                    }
                }
                Save::GluePar(p, old, old_id) => {
                    self.glue_pars[p.index()] = old;
                    self.glue_par_ids[p.index()] = old_id;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::GluePar(p),
                            retained: false,
                        });
                    }
                }
                Save::ToksPar(p, old) => {
                    self.toks_pars[p.index()] = old;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::ToksPar(p),
                            retained: false,
                        });
                    }
                }
                Save::ParShape(old) => {
                    self.par_shape = old;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::ParShape,
                            retained: false,
                        });
                    }
                }
                Save::PenaltyArray(which, old) => {
                    self.penalty_arrays[which.index()] = old;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::PenaltyArray(which),
                            retained: false,
                        });
                    }
                }
                Save::MathFont(size, family, old) => {
                    self.math_fonts[size.index()][usize::from(family)] = old;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::MathFont(size, family),
                            retained: false,
                        });
                    }
                }
                Save::CurFont(old) => {
                    self.cur_font = old;
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::CurFont,
                            retained: false,
                        });
                    }
                }
                Save::Box(i, old, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.box_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.boxes[slot] = old;
                        self.box_levels[slot] = level;
                    }
                    if report {
                        events.push(RestoreEvent {
                            key: SaveKey::Box(i),
                            retained,
                        });
                    }
                }
            }
        }
        Some((undos, events))
    }

    /// `sa_restore` (etex.ch:6067): restore the sparse-array chain entries
    /// saved since `prev_len`, most recent first, then the enclosing chain
    /// level.
    fn restore_sparse_chain(
        &mut self,
        prev_len: usize,
        prev_level: u16,
        tracing: bool,
        events: &mut Vec<RestoreEvent>,
    ) {
        while self.sparse_saves.len() > prev_len {
            let entry = self.sparse_saves.pop().expect("length checked");
            match entry {
                Save::Count(i, old, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.count_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.counts[slot] = old;
                        self.count_levels[slot] = level;
                    }
                    if tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::Count(i),
                            retained,
                        });
                    }
                }
                Save::Dimen(i, old, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.dimen_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.dimens[slot] = old;
                        self.dimen_levels[slot] = level;
                    }
                    if tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::Dimen(i),
                            retained,
                        });
                    }
                }
                Save::Skip(i, old, old_id, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.skip_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.skips[slot] = old;
                        self.skip_ids[slot] = old_id;
                        self.skip_levels[slot] = level;
                    }
                    if tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::Skip(i),
                            retained,
                        });
                    }
                }
                Save::MuSkip(i, old, old_id, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.mu_skip_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.mu_skips[slot] = old;
                        self.mu_skip_ids[slot] = old_id;
                        self.mu_skip_levels[slot] = level;
                    }
                    if tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::MuSkip(i),
                            retained,
                        });
                    }
                }
                Save::Toks(i, old, old_id, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.toks_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.toks[slot] = old;
                        self.toks_ids[slot] = old_id;
                        self.toks_levels[slot] = level;
                    }
                    if tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::Toks(i),
                            retained,
                        });
                    }
                }
                Save::Box(i, old, level) => {
                    let slot = usize::from(i);
                    let mut retained = false;
                    if self.box_levels[slot] == 1 {
                        retained = true;
                    } else {
                        self.boxes[slot] = old;
                        self.box_levels[slot] = level;
                    }
                    if tracing {
                        events.push(RestoreEvent {
                            key: SaveKey::Box(i),
                            retained,
                        });
                    }
                }
                _ => {}
            }
        }
        self.sparse_level = prev_level;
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
        self.math_fonts
            .get(size.index())
            .and_then(|slots| slots.get(usize::from(family)))
            .map_or(0, |font| *font as u16)
    }

    /// Assign a math font slot.  Like every eqtb entry, a group restores it.
    pub fn set_math_font(&mut self, size: MathSize, family: u8, font: u16, global: bool) {
        let old = self.math_fonts[size.index()][usize::from(family)];
        let skip_into = self.assign_before(
            SaveKey::MathFont(size, family),
            global,
            old == i32::from(font),
            AssignValue::MathFont(old as u16),
        );
        if skip_into {
            return;
        }
        if global {
            self.supersede(
                |entry| matches!(entry, Save::MathFont(s, f, _) if *s == size && *f == family),
            );
        } else if self.saves_locally(global) {
            self.save.push(Save::MathFont(size, family, old));
        }
        self.math_fonts[size.index()][usize::from(family)] = i32::from(font);
        if !skip_into {
            self.assign_after(
                SaveKey::MathFont(size, family),
                AssignValue::MathFont(font),
            );
        }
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
        let old = self.cur_font;
        let skip_into = self.assign_before(
            SaveKey::CurFont,
            false,
            old == font,
            AssignValue::CurFont(old),
        );
        if skip_into {
            return;
        }
        if !self.boundaries.is_empty() {
            self.save.push(Save::CurFont(self.cur_font));
        }
        self.cur_font = font;
        if !skip_into {
            self.assign_after(SaveKey::CurFont, AssignValue::CurFont(font));
        }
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

    /// How many slots the macro arena has, freed ones included.  This is the
    /// high-water mark of live definitions, and the range of ids a meaning can
    /// name.
    #[must_use]
    pub fn macro_count(&self) -> usize {
        self.macros.len()
    }

    pub fn add_macro(&mut self, m: Macro) -> MacroId {
        if let Some(id) = self.free_macros.pop() {
            self.macros[id.0 as usize] = m;
            self.macro_refs[id.0 as usize] = 1;
            return id;
        }
        let id = MacroId(u32::try_from(self.macros.len()).expect("macro arena overflow"));
        self.macros.push(m);
        self.macro_refs.push(1);
        id
    }

    /// Give up the reference `add_macro` returned.  The caller of `set` owns
    /// one reference of its own, and `\def` drops it right after the
    /// assignment, as `\def` does with `def_ref` (tex.web:22824).
    pub fn release_macro(&mut self, id: MacroId) {
        self.release(Meaning::Macro(id));
    }

    /// How many macros are live.  Definitions are freed when the last
    /// reference goes away, so this is the size of the live set, not of the
    /// arena.
    #[must_use]
    pub fn live_macro_count(&self) -> usize {
        self.macro_refs.iter().filter(|refs| **refs > 0).count()
    }

    /// # Panics
    ///
    /// Only if `id` did not come from this table.
    #[must_use]
    pub fn macro_(&self, id: MacroId) -> &Macro {
        &self.macros[id.0 as usize]
    }
}

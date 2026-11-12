//! The equivalence table.
//!
//! TeX keeps one dense array of meanings indexed by a control-sequence id, plus
//! a *save stack*: every local assignment pushes the old value, and leaving a
//! group pops back to the group's boundary.  That is the whole of `\begingroup`
//! and `\endgroup`, and it is why groups cost nothing when nothing is assigned.
//!
//! Spec §7.3: slots are dense and numeric, never a name-keyed map, because the
//! hot path must not hash.

use prelum_box::{Node, Scaled, MAX_DIMEN};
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

prelum_macros::named_enum! {
    /// A primitive.
    ///
    /// TeX enters every primitive into the eqtb when it starts (`primitive`,
    /// `tex.web:12480`), so `\let`, `\ifx` and `\show` all see one meaning per
    /// name.  This enum is that meaning: `\let\x=\count` copies a value, not a
    /// name, and `\ifx\count\dimen` is false because the two values differ.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Primitive {
        /// Expansion: acted on by `Expander::next_expanded`.
        Expandafter => b"expandafter",
        Noexpand => b"noexpand",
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
        Pdfshellescape => b"pdfshellescape",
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
        Dimen => b"dimen",
        Countdef => b"countdef",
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
        Font => b"font",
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
        /// `\mark{...}` (tex.web:21245).
        Mark => b"mark",
        /// `\marks<n>{...}` (etex.ch): `\mark` for mark class `n`.
        Marks => b"marks",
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
        Wd => b"wd",
        Ht => b"ht",
        Dp => b"dp",
        Hrule => b"hrule",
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
        Noindent => b"noindent",
        /// Conditionals.
        If => b"if",
        Ifcat => b"ifcat",
        Ifx => b"ifx",
        /// `\ifdefined`: is the next token a defined control sequence?
        Ifdefined => b"ifdefined",
        /// `\ifcsname`: is the name built up to `\endcsname` defined?
        Ifcsname => b"ifcsname",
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
        Pdftexversion => b"pdftexversion",
        Pdftexrevision => b"pdftexrevision",
        /// pdfTeX's `\pdfcreationdate` (pdftex.web:10883): the PDF creation
        /// timestamp as characters.  The engine must not read the host clock,
        /// so the value is the same fixed date the parameters use -- noon on
        /// 4 July 1776, UTC -- in pdfTeX's `D:YYYYMMDDHHmmSS+HH'MM'` form.
        Pdfcreationdate => b"pdfcreationdate",
        /// pdfTeX's `\pdfsavepos` (pdftex.web:35229): a whatsit that records
        /// where it sits when the page is shipped.
        Pdfsavepos => b"pdfsavepos",
        /// `\pdflastxpos` and `\pdflastypos` (pdftex.web:9879): `last_item`s,
        /// so they are read as values and do not expand.  The number is in
        /// scaled points from the page's top-left corner.
        Pdflastxpos => b"pdflastxpos",
        Pdflastypos => b"pdflastypos",
        /// pdfTeX's `\pdfstrcmp` (pdftex.web:34169): two general texts,
        /// compared byte by byte, as `-1`, `0` or `1`.
        Pdfstrcmp => b"pdfstrcmp",
        /// pdfTeX's `\pdffilesize` (pdftex.web:11144): the size of a file in
        /// bytes, or nothing when there is no such file.
        Pdffilesize => b"pdffilesize",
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
        Directlua => b"directlua",
        /// LuaTeX's `\luaescapestring` (luatex: `lua_escape_string_code`):
        /// a general text as characters, with what Lua reads specially
        /// inside a string literal escaped, ready to sit between quotes in
        /// a chunk.
        Luaescapestring => b"luaescapestring",
        /// LuaTeX's identity: `\luatexversion` is 122 for LuaTeX 1.22, and
        /// `\luatexrevision` is the character `0`.  Like `\directlua`,
        /// they exist only where a Lua does -- a pdfTeX run leaves them
        /// undefined, and packages probe for exactly that.
        Luatexversion => b"luatexversion",
        Luatexrevision => b"luatexrevision",
        /// LuaTeX's `\outputmode`: 0 for DVI, 1 for PDF.  The format is
        /// asked for it before any drawing, and pgf's drivers branch on it.
        Outputmode => b"outputmode",
        /// LuaTeX's `\initcatcodetable` and `\savecatcodetable`
        /// (`maincontrol.c:636`): table `n` becomes the initial one, or a
        /// copy of the one in force.
        Initcatcodetable => b"initcatcodetable",
        Savecatcodetable => b"savecatcodetable",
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
    pub param_text: Vec<Token>,
    pub body: Vec<Spanned>,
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
            param_text: Vec::new(),
            body: Vec::new(),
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

prelum_macros::named_enum! {
    /// An integer parameter: the `int_par` region of the eqtb, which unlike a
    /// register has a fixed, named slot (`tex.web:5029`).
    ///
    /// The order is the order of `int_base+code` in `tex.web:4985`, so a slot
    /// number is a section of the source, not an accident of this file.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
        Pdfoutput => b"pdfoutput",
        /// e-TeX's tracing switches (`etex.ch:3140`).  The engine performs no
        /// tracing of its own for these, but they are `assign_int`
        /// primitives that LaTeX and expl3 probe for, so they must exist and
        /// keep their value: `\tracingassigns` is 0 unless a document sets
        /// it, and nothing reads it here.
        TracingAssigns => b"tracingassigns",
        TracingGroups => b"tracinggroups",
        TracingIfs => b"tracingifs",
        TracingNesting => b"tracingnesting",
        TracingScanTokens => b"tracingscantokens",        /// LuaTeX's `\catcodetable`: an integer parameter that names the
        /// table in force (`assign_int_cmd`, `int_base+cat_code_table_code`).
        /// Assigning it switches; a group that restores it switches back,
        /// because the value is what the scanner reads.
        Catcodetable => b"catcodetable",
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
        PdfPageWidth => b"pdfpagewidth",
        PdfPageHeight => b"pdfpageheight",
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
            _ => 0,
        }
    }
}

/// How many dimension parameters exist (`dimen_pars`, `tex.web:5323`).
pub const DIMEN_PARS: usize = 24;

prelum_macros::named_enum! {
    /// A glue parameter: the `glue_par` region (`tex.web:4600`), in the order of
    /// `glue_base+code`.  The last three hold muglue, whose numbers are in mu
    /// rather than points (spec/muglue.allium).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
pub const GLUE_PARS: usize = 18;

prelum_macros::named_enum! {
    /// A token parameter: the ten fixed token-list slots of region 4
    /// (`local_base`..`toks_base-1`, `tex.web:4720`).  They are assigned like
    /// `\toks` registers but have a name instead of a number, and the paragraph
    /// builder and the page builder read them.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

/// One entry on the save stack.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Save {
    /// A save a later global assignment made void (`supersede`).  The entry
    /// stays on the stack so that the indices in `boundaries` keep pointing
    /// at the right places, but `end_group` has nothing to restore for it.
    Nothing,
    /// The meaning, and the level it was set at (`eq_level`, tex.web:5975).
    Meaning(Cs, Meaning, u16),
    Catcode(u8, Catcode),
    Endlinechar(Option<u8>),
    Count(u16, i32),
    Dimen(u16, i32, u16),
    IntPar(IntPar, i32),
    Code(Code, u8, i32),
    Toks(u16, Vec<Spanned>),
    Skip(u16, Glue),
    MuSkip(u16, Glue),
    DimenPar(DimenPar, i32),
    GluePar(GluePar, Glue),
    ToksPar(ToksPar, Vec<Spanned>),
    /// `\parshape` (tex.web:23285): the shape is a pointer in TeX, so the
    /// assignment saves the old one and a group restores it.
    ParShape(Vec<(Scaled, Scaled)>),
    MathFont(MathSize, u8, i32),
    CurFont(u16),
    Box(u16, Option<Node>),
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
    dimens: Vec<i32>,
    /// The level each dimension was saved at (`xeq_level`, tex.web:5975),
    /// so a second assignment in the same group need not look for its save.
    dimen_levels: Vec<u16>,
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
    /// `last_penalty` (tex.web:19235): the value of the penalty node that
    /// was appended last, or zero.  It is kept with `last_kern` because both
    /// describe the tail node (tex.web:8543).
    last_penalty: i32,
    /// `last_glue` (tex.web:8543): the glue at the tail of the current list,
    /// or zero.  It is kept beside `last_kern` because both describe the
    /// tail, and it is a whole glue specification because `\lastskip` is one:
    /// `\@tempskipa\lastskip` keeps the stretch and the shrink.
    last_skip: Glue,
    /// `\parshape` (tex.web:4732): the indent and width of each line of the
    /// paragraph, in order.  An empty shape is the normal one, where every
    /// line is `\hsize` wide.
    par_shape: Vec<(Scaled, Scaled)>,
    /// `last_node_type` (pdftex.web:10057): the type of the tail node, in
    /// e-TeX's numbering, and -1 when the list is empty.  It is kept up to
    /// date with `last_kern` and `last_skip`, because all three describe the
    /// same node.
    last_node_type: i32,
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
            assigns: 0,
            scanned: 0,
            boundaries: Vec::new(),
            macros: Vec::new(),
            macro_refs: Vec::new(),
            free_macros: Vec::new(),
            levels: Vec::new(),
            counts: vec![0; REGISTERS],
            dimens: vec![0; REGISTERS],
            dimen_levels: vec![0; REGISTERS],
            int_pars,
            dimen_pars,
            glue_pars,
            toks_pars: vec![Vec::new(); TOKS_PARS],
            last_kern: 0,
            last_penalty: 0,
            par_shape: Vec::new(),
            last_skip: Glue::default(),
            last_node_type: -1,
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
                *entry = Save::Nothing;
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
        let floor = self.boundaries.last().copied().unwrap_or(0);
        while self.save.len() > floor && matches!(self.save.last(), Some(Save::Nothing)) {
            self.save.pop();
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

    /// The level of the group being defined in: `cur_level` (tex.web:5993),
    /// which is 1 at top level and one more for every open group.
    fn current_level(&self) -> u16 {
        u16::try_from(self.boundaries.len())
            .unwrap_or(u16::MAX - 1)
            .saturating_add(1)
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
        let slot = cs.index() as usize;
        if slot >= self.meanings.len() {
            self.meanings.resize(slot + 1, Meaning::Undefined);
            self.levels.resize(slot + 1, 0);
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
    pub fn assign_catcode(&mut self, ch: u8, old: Catcode, global: bool) {
        if global {
            self.supersede(|entry| matches!(entry, Save::Catcode(other, _) if *other == ch));
        } else if self.saves_locally(global) {
            self.save.push(Save::Catcode(ch, old));
        }
    }

    /// Record an `\endlinechar` assignment.
    pub fn assign_endlinechar(&mut self, old: Option<u8>, global: bool) {
        if global {
            self.supersede(|entry| matches!(entry, Save::Endlinechar(_)));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(|entry| matches!(entry, Save::Count(other, _) if *other == i));
        } else if self.saves_locally(global) {
            self.save.push(Save::Count(i, self.counts[slot]));
        }
        self.counts[slot] = value;
    }

    /// Assign a dimension register, in scaled points.
    pub fn set_dimen(&mut self, i: u16, value: i32, global: bool) {
        let slot = usize::from(i);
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
                self.save.push(Save::Dimen(i, self.dimens[slot], self.dimen_levels[slot]));
                self.dimen_levels[slot] = level;
            }
        }
        self.assigns += 1;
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
        if global {
            self.supersede(|entry| matches!(entry, Save::Toks(other, _) if *other == i));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(|entry| matches!(entry, Save::Skip(other, _) if *other == i));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(|entry| matches!(entry, Save::Box(other, _) if *other == i));
        } else if self.saves_locally(global) {
            self.save.push(Save::Box(i, self.boxes[slot].clone()));
        }
        self.boxes[slot] = value;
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
        // restores them.
        if matches!(p, IntPar::DeadCycles | IntPar::InsertPenalties) {
            self.int_pars[slot] = value;
            return;
        }
        if global {
            self.supersede(|entry| matches!(entry, Save::IntPar(other, _) if *other == p));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(|entry| matches!(entry, Save::DimenPar(other, _) if *other == p));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(|entry| matches!(entry, Save::MuSkip(other, _) if *other == i));
        } else if self.saves_locally(global) {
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

    /// The paragraph's shape (`\parshape`), empty when there is none.
    #[must_use]
    pub fn par_shape(&self) -> &[(Scaled, Scaled)] {
        &self.par_shape
    }

    /// Assign `\parshape`.  The old shape is saved, because a list
    /// environment sets one inside a group and expects the paragraph after
    /// it to be full width again (tex.web:23285).
    pub fn set_par_shape(&mut self, value: Vec<(Scaled, Scaled)>, global: bool) {
        if global {
            self.supersede(|entry| matches!(entry, Save::ParShape(_)));
        } else if self.saves_locally(global) {
            self.save
                .push(Save::ParShape(std::mem::take(&mut self.par_shape)));
        }
        self.par_shape = value;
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

    /// Remember the tail glue, or forget it when something else is appended.
    pub fn set_last_skip(&mut self, value: Glue) {
        self.last_skip = value;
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

    /// Assign a glue parameter.
    pub fn set_glue_par(&mut self, p: GluePar, value: Glue, global: bool) {
        let slot = p.index();
        if global {
            self.supersede(|entry| matches!(entry, Save::GluePar(other, _) if *other == p));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(|entry| matches!(entry, Save::ToksPar(other, _) if *other == p));
        } else if self.saves_locally(global) {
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
        if global {
            self.supersede(
                |entry| matches!(entry, Save::Code(other, ch2, _) if *other == kind && *ch2 == ch),
            );
        } else if self.saves_locally(global) {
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
                Save::Nothing => {}
                Save::Meaning(cs, old, level) => {
                    let slot = cs.index() as usize;
                    if slot >= self.meanings.len() {
                    } else if self.levels[slot] == 1 {
                        // Set globally after the save: the save gives way.
                        self.release(old);
                    } else {
                        let current = std::mem::replace(&mut self.meanings[slot], old);
                        self.release(current);
                        self.levels[slot] = level;
                    }
                }
                Save::Catcode(ch, old) => undos.push(Undo::Catcode(ch, old)),
                Save::Endlinechar(old) => undos.push(Undo::Endlinechar(old)),
                Save::Count(i, old) => self.counts[usize::from(i)] = old,
                Save::Dimen(i, old, level) => {
                    // A value set `\global` after the save is at level one
                    // and stays: the save is what has to give way.
                    let slot = usize::from(i);
                    if self.dimen_levels.get(slot).copied() != Some(1) {
                        self.dimens[slot] = old;
                        if let Some(at) = self.dimen_levels.get_mut(slot) {
                            *at = level;
                        }
                    }
                }
                Save::IntPar(p, old) => self.int_pars[p.index()] = old,
                Save::Code(kind, ch, old) => self.codes[kind.index()][usize::from(ch)] = old,
                Save::Toks(i, old) => self.toks[usize::from(i)] = old,
                Save::Skip(i, old) => self.skips[usize::from(i)] = old,
                Save::MuSkip(i, old) => self.mu_skips[usize::from(i)] = old,
                Save::DimenPar(p, old) => self.dimen_pars[p.index()] = old,
                Save::GluePar(p, old) => self.glue_pars[p.index()] = old,
                Save::ToksPar(p, old) => self.toks_pars[p.index()] = old,
                Save::ParShape(old) => self.par_shape = old,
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
        if global {
            self.supersede(
                |entry| matches!(entry, Save::MathFont(s, f, _) if *s == size && *f == family),
            );
        } else if self.saves_locally(global) {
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
        if !self.boundaries.is_empty() {
            self.save.push(Save::CurFont(self.cur_font));
        }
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

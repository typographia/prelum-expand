//! The main loop.
//!
//! `main_control` (`tex.web:20034`): read an expanded token, and if it is a
//! primitive, execute it.  This is the top of L1 and it will grow upwards — the
//! mode stack, the paragraph builder and `\shipout` all attach here — but what
//! it does now is what trip.tex needs: assignments, definitions, conditionals,
//! registers, fonts, printing, and the list builder that fills boxes.
//!
//! Dispatch is by *meaning*, not by name: every primitive is a value in the
//! eqtb, so `\let\x=\count` gives `\x` the behaviour of `\count`, and
//! `\ifx\count\dimen` is false because the two meanings differ.
//!
//! A primitive that is not implemented **stops the run** rather than being
//! skipped.  Skipping would mean guessing its arity, and a wrong guess corrupts
//! the stream silently; stopping makes the frontier a fact instead of a guess.

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use crate::diag::{Diagnostic, DiagnosticKind};
use crate::eqtb::{
    AssignVerb, CharCodeKind, Code, DimenPar, Eqtb, Font, FontMetrics, Glue, GluePar, IntPar,
    Interaction, Letterspace, MathSize, Meaning, PenaltyArray, Primitive, ToksPar, Undo,
    ACTIVE_MATH_CHAR, CHAR_FIELD,
};
use crate::image::{self, Kind};
use crate::expand::{
    add_glue, div_glue, mul_glue, mult_and_add, trap_zero_glue, x_over_n, DefKind, Expander, Value,
};
use crate::print;
use crate::show;
use prelum_box::pdf_whatsit::{self, ColorStackCommand, LiteralMode, PdfExtension};
use prelum_box::{
    badness, hlist_totals, print_scaled, visit_positions_with_context, vlist_totals, Dimensions,
    DirKind, Glue as BoxGlue,
    GlueSetting, HList, LeaderKind, Node, Order, Sign, Target, VList, MAX_DIMEN, NULL_DIMEN,
};
use prelum_hyphen::{Hyphenation, MAX_PATTERN};
use prelum_input::{
    BytesSource, Catcode, CatcodeTable, ContextFrame, Cs, LexerNotice, NameKind,
    Personality, Source, SourceSpan, Spanned, Token,
};
use prelum_math::{Atom, Class, Item, Nucleus};

mod align;
mod lig;
mod math;
mod page;

use page::{PageInsert, END_PENALTY};

/// Where `\font` finds a metric file.
///
/// The engine does no I/O of its own: the host supplies the bytes, so the same
/// core runs in a browser and in a test without a file system.
pub trait FontSource {
    /// The bytes of a TFM file, or `None` when there is no such file.
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>>;
    /// The bytes of an installed OpenType font named by family and style
    /// (`name:TeX Gyre Termes`, `name:TeXGyreHeros/B`), as luaotfload's
    /// name lookup resolves it.  Hosts without a name database decline.
    fn read_named_font(&mut self, family: &str, style: Option<&str>) -> Option<Vec<u8>> {
        let _ = (family, style);
        None
    }
}

/// Where `\input` finds a file.
///
/// The host resolves the name: this engine adds no extension and does no I/O
/// of its own, so a browser can answer from a virtual file system.
pub trait FileSource {
    /// The bytes of `name`, or `None` when there is no such file.
    fn read(&mut self, name: &str) -> Option<Vec<u8>>;
    /// The bytes of `name` and the name the file was found under, for a host
    /// that searches alternative spellings (kpathsea tries a name with and
    /// without `.tex`).  The transcript prints the resolved name
    /// (tex.web:10392).  A source with exact names keeps the name TeX asked
    /// for, with `.tex` added for display when it has no extension.
    fn read_resolved(&mut self, name: &str) -> Option<(String, Vec<u8>)> {
        let bytes = self.read(name)?;
        Some((crate::expand::tex_file_name(name), bytes))
    }
    /// Read the standard output of a shell command for `\input{|command}`
    /// (web2c's `open_in` pipe).  The engine does no I/O or process work
    /// itself; a host that does not offer pipes returns `None`.
    fn pipe(&mut self, _command: &str) -> Option<Vec<u8>> {
        None
    }
    /// The modification time of `name`, when the source can supply it.
    /// `\pdffilemoddate` and `\filemoddate` use it; a virtual source that
    /// only holds bytes leaves it `None`.
    fn modified(&mut self, _name: &str) -> Option<std::time::SystemTime> {
        None
    }
}

/// Where a write stream's file goes.
///
/// The interpreter holds a stream's text until it is closed and then hands
/// over the whole file, so that the engine stays a library: it never touches
/// the file system itself, and a test can read back exactly what was written.
pub trait FileSink {
    /// Write `text` as `name`; `false` when it could not be written.
    fn write(&mut self, name: &str, text: &str) -> bool;
}

/// Every interned name with its meaning at a Lua host snapshot.
///
/// The table is shared and refreshed in place before each Lua call: names are
/// append-only and only the newest slots are copied, and the meanings are
/// refreshed in one contiguous pass.  Cloning this handle is O(1), which is
/// what keeps the per-call snapshot cost off the token table's size.
#[derive(Clone, Debug, Default)]
pub struct LuaTokenSnapshot {
    table: Rc<std::cell::RefCell<LuaTokenTable>>,
}

#[derive(Debug, Default)]
struct LuaTokenTable {
    names: Vec<Rc<[u8]>>,
    css: Vec<Cs>,
    meanings: Vec<Meaning>,
    epoch: u64,
}

impl LuaTokenSnapshot {
    /// Refresh the shared table from the interner and eqtb.
    pub(crate) fn refresh(&self, interner: &prelum_input::Interner, eqtb: &Eqtb) {
        let mut table = self.table.borrow_mut();
        let total = interner.len();
        while table.css.len() < total {
            let index = u32::try_from(table.css.len()).unwrap_or(u32::MAX);
            let Some(cs) = interner.cs(index) else {
                break;
            };
            let name = interner.name(cs);
            let shared: Rc<[u8]> = Rc::from(name);
            table.css.push(cs);
            table.names.push(shared);
            table.meanings.push(eqtb.get(cs));
        }
        let epoch = eqtb.meaning_epoch();
        if table.epoch != epoch {
            for index in 0..table.css.len() {
                let cs = table.css[index];
                table.meanings[index] = eqtb.get(cs);
            }
            table.epoch = epoch;
        }
    }

    /// The meaning of `name`, or `None` when no such name is interned.
    #[must_use]
    pub fn lookup(&self, name: &[u8]) -> Option<Meaning> {
        let table = self.table.borrow();
        table
            .names
            .iter()
            .position(|entry| entry.as_ref() == name)
            .map(|index| table.meanings[index])
    }

    /// Every non-empty interned name as text, for `tex.hashtokens`.
    #[must_use]
    pub fn hashtokens(&self) -> Vec<String> {
        let table = self.table.borrow();
        table
            .names
            .iter()
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect()
    }

    /// Every non-empty name with its meaning, for tests.
    #[must_use]
    pub fn iter(&self) -> std::vec::IntoIter<(Rc<[u8]>, Meaning)> {
        let table = self.table.borrow();
        table
            .names
            .iter()
            .zip(table.meanings.iter())
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, meaning)| (Rc::clone(name), *meaning))
            .collect::<Vec<_>>()
            .into_iter()
    }
}

/// The engine state a Lua chunk may read, taken before it runs.
///
/// LuaTeX's `tex.*` and `token.*` libraries read the eqtb while a chunk is
/// executing, and a write is visible to the rest of that chunk.  A `LuaSource`
/// is a separate crate and holds no reference to the expander, so the
/// expander hands over a snapshot of the state the libraries may read; what
/// they changed comes back in [`LuaHostChanges`] after the chunk.
#[derive(Clone, Debug, Default)]
pub struct LuaHostSnapshot {
    /// Every interned name with its meaning at the snapshot, refreshed in
    /// place so a snapshot is O(1) to hand over.
    pub tokens: LuaTokenSnapshot,
    /// Integer registers below the attribute base that are not zero.
    pub counts: Vec<(u16, i32)>,
    /// Attribute registers that are not unset.
    pub attributes: Vec<(u16, i32)>,
    /// Dimension registers that are not zero.
    pub dimens: Vec<(u16, i32)>,
    /// Glue registers that are not zero.
    pub skips: Vec<(u16, Glue)>,
    /// Muglue registers that are not zero.
    pub mu_skips: Vec<(u16, Glue)>,
    /// Catcodes 0..=255, in numeric order.
    pub catcodes: Vec<u8>,
    /// The current font id.
    pub cur_font: u16,
    /// The current list mode in LuaTeX's numbering.
    pub mode: i64,
    /// Numbers of the catcode tables that exist.
    pub catcode_tables: Vec<u16>,
    /// Lowercase codes 0..=255.
    pub lower: Vec<i32>,
    /// Uppercase codes 0..=255.
    pub upper: Vec<i32>,
    /// Space factors 0..=255.
    pub sfcode: Vec<i32>,
    /// Math codes 0..=255.
    pub mathcode: Vec<i32>,
    /// Delimiter codes 0..=255.
    pub delcode: Vec<i32>,
    /// Integer parameters by eqtb name.
    pub int_pars: Vec<(String, i32)>,
    /// Dimension parameters by eqtb name.
    pub dimen_pars: Vec<(String, i32)>,
    /// Glue parameters by eqtb name.
    pub glue_pars: Vec<(String, Glue)>,
}

/// What a Lua chunk asked the engine to change, applied after the chunk.
#[derive(Clone, Debug, Default)]
pub struct LuaHostChanges {
    pub counts: Vec<(u16, i32, bool)>,
    pub attributes: Vec<(u16, i32, bool)>,
    pub dimens: Vec<(u16, i32, bool)>,
    pub skips: Vec<(u16, Glue, bool)>,
    pub mu_skips: Vec<(u16, Glue, bool)>,
    pub catcodes: Vec<(u32, u8, bool)>,
    pub codes: Vec<(Code, u32, i32, bool)>,
    pub int_pars: Vec<(String, i32, bool)>,
    pub dimen_pars: Vec<(String, i32, bool)>,
    pub glue_pars: Vec<(String, Glue, bool)>,
    /// New or changed control-sequence meanings.
    pub tokens: Vec<(String, Meaning, bool)>,
    /// Token batches pushed with `token.put_next`, in call order.  Each
    /// batch is read in order; later calls are read before earlier ones.
    pub pushed_tokens: Vec<Vec<LuaPushToken>>,
    /// Macros defined by `token.set_macro`, tokenized and installed when
    /// the chunk returns.
    pub macros: Vec<LuaMacroBody>,
}

/// A macro body assigned by `token.set_macro`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LuaMacroBody {
    /// The catcode table number to tokenize with, when one was named.
    pub table: Option<i32>,
    /// The control sequence name, without the escape character.
    pub name: String,
    /// The source text of the body.
    pub text: String,
    /// Whether the assignment is global.
    pub global: bool,
}

/// A token pushed back into the TeX input from Lua.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LuaPushToken {
    Char { ch: char, cat: u8 },
    CharGiven(char),
    Cs { name: String, active: bool },
    Param(u8),
    DontExpand,
}

/// A request from a Lua function to scan the TeX input.
///
/// `token.scan_*` and `token.get_next` run synchronously, so the engine
/// answers while the chunk is suspended; the crates stay separate by
/// carrying this engine-side spelling of the request and its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LuaScanRequest {
    /// `token.scan_keyword`: match `text` against the next letters.
    Keyword { text: String, case_sensitive: bool },
    /// `token.scan_int`: an integer.
    Int,
    /// `token.scan_string`: a braced group or a run of letters/others.
    String,
    /// `token.scan_argument`: one braced argument, expanded when asked.
    Argument { expand: bool },
    /// `token.get_next`: the next token without expansion.
    Next,
    /// `token.scan_token`: the next token after expansion.
    Token,
    /// `token.scan_word`: a run of letters/others.
    Word,
    /// `token.scan_csname`: the name of a control sequence.
    CsName,
    /// `token.put_next` tokens to insert into the input before scanning.
    Insert(Vec<Vec<LuaPushToken>>),
}

/// What the TeX scanner answered for a [`LuaScanRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LuaScanValue {
    Nil,
    Bool(bool),
    Int(i64),
    String(Vec<u8>),
    Token(LuaScannedToken),
}

/// A scanned token in engine terms; the host maps it to its token table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LuaScannedToken {
    Char { ch: char, cat: u8 },
    Cs { name: String, meaning: Meaning },
    Param(u8),
    DontExpand,
}

/// Where `\directlua` runs its chunk.
///
/// LuaTeX is TeX with an embedded interpreter, and the engine has none of
/// its own: a host that wants one hands over this, and the chunks it runs
/// put their `tex.print` output back into the input.  Without a source the
/// primitive still exists -- it is LuaTeX's, and a document may test for
/// it -- and reports that Lua is not available.
pub trait LuaSource {
    /// Hand the interpreter the state a chunk may read but not change: the
    /// token registers, as `\the\toks<n>` prints them.
    ///
    /// A read cannot be deferred -- `tex.toks[0]` is a value inside the
    /// chunk -- so the engine takes a snapshot before running, and the chunk
    /// writes through the report like everything else.
    fn prime(&self, _input: &LuaInput) {}

    /// Hand the interpreter the eqtb snapshot host libraries read from.
    fn prime_host(&self, _snapshot: LuaHostSnapshot) {}

    /// Take back what the host libraries changed during the chunk.
    fn take_host_changes(&self) -> LuaHostChanges {
        LuaHostChanges::default()
    }

    /// Run `code` and return what it wrote and what it asked for.  The
    /// message is what the document is told when it raised.
    ///
    /// # Errors
    ///
    /// When the chunk raised, or when the host has no interpreter.
    fn run(&self, code: &[u8]) -> Result<LuaOutput, String>;

    /// Run `code` with a scanner the interpreter may call for `token.scan_*`.
    /// The default ignores the scanner and lowers to [`Self::run`].
    fn run_with_scan(
        &self,
        code: &[u8],
        scanner: &mut dyn FnMut(&LuaScanRequest) -> Result<LuaScanValue, String>,
    ) -> Result<LuaOutput, String> {
        let _ = scanner;
        self.run(code)
    }

    /// Call a registered function with a scanner for `token.scan_*`.
    fn run_function_with_scan(
        &self,
        id: i32,
        bytecode: bool,
        scanner: &mut dyn FnMut(&LuaScanRequest) -> Result<LuaScanValue, String>,
    ) -> Result<LuaOutput, String> {
        let _ = scanner;
        self.run_function(id, bytecode)
    }

    /// Call the Lua function registered in the LuaTeX function table at
    /// `id` (or the bytecode table when `bytecode` is true).  The default
    /// lowers to a chunk, so hosts that only implement [`Self::run`] get
    /// callbacks through the same path.
    fn run_function(&self, id: i32, bytecode: bool) -> Result<LuaOutput, String> {
        let code = if bytecode {
            format!(
                "local f = lua.bytecode[{id}]; if type(f) == 'string' then f = load(f) end; if type(f) == 'function' then f({id}) end"
            )
        } else {
            format!(
                "local t = lua.get_functions_table(); local f = t[{id}]; if type(f) == 'function' then f({id}) end"
            )
        };
        self.run(code.as_bytes())
    }
}

/// What the engine hands the interpreter before a chunk runs: the state a
/// chunk may read but not change.
///
/// This is the read side of the boundary `LuaOutput` is the write side of.  A
/// read cannot be deferred -- the value is used inside the chunk -- so the
/// engine takes a snapshot first.  The snapshot is also how a run is
/// replayed: the same struct carries the values a previous run recorded, and
/// a chunk that asks for the clock gets what the recording said.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct LuaInput {
    /// Token registers, as `\the\toks<n>` prints them, by number.
    pub toks: Vec<(u16, String)>,
    /// Machine facts a previous run recorded, by name (`os.clock`,
    /// `os.time`, `os.getenv:NAME`).  `None` is a recorded absence.
    pub reads: Vec<(String, Option<String>)>,
}

/// What a chunk wrote, and what it asked the engine to do.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct LuaOutput {
    /// What the chunk wrote, in order.
    pub chunks: Vec<LuaChunk>,
    /// The primitives `tex.enableprimitives` asked for, as `(prefix, name)`.
    /// LuaTeX defines `\<prefix><name>`; the engine does that once the
    /// chunk is done, because a chunk cannot hold the eqtb.
    pub primitives: Vec<(String, String)>,
    /// The box registers the chunk moved, in the order it moved them.
    ///
    /// A chunk cannot hold the eqtb either, so `tex.box[n]` hands out a
    /// second-class handle and the engine resolves it here.  pgf's graph
    /// drawing needs exactly this and nothing more: it copies a node's
    /// typeset box out, keeps it in a Lua table, and puts it back when the
    /// node is shipped.
    pub boxes: Vec<BoxMove>,
    /// The token registers the chunk set, as `(register, text)`.  The engine
    /// reads each text the way `\toks<n>={text}` would, with the catcodes in
    /// force when the chunk ran.
    pub toks: Vec<(u16, String)>,
    /// The machine facts the chunk read -- the clock, the time, the
    /// environment -- as `(name, value)`, in the order it read them.  The
    /// engine writes one line per read into the transcript, so a run that
    /// depended on the machine says on what.
    pub reads: Vec<(String, Option<String>)>,
    /// Nodes `node.write` asked the engine to append to the current list.
    pub node_writes: Vec<LuaWrittenNode>,
}

/// One node a Lua chunk wrote with `node.write`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LuaWrittenNode {
    /// A glyph node for `font` at character code `ch`.
    Glyph { font: u16, ch: u32 },
}

/// One move of a box register a chunk asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxMove {
    /// `tex.box[n]` was read; the register's contents belong to `handle`.
    Read { register: u16, handle: u32 },
    /// `node.copy_list(h)`; `to` is a copy of `from`.
    Copy { from: u32, to: u32 },
    /// `tex.box[n] = h`; the register takes the handle's contents.
    Write { register: u16, handle: u32 },
    /// `tex.box[n] = nil`; the register is emptied.
    Clear { register: u16 },
}

/// Where the bytes a chunk wrote go.
///
/// `tex.print`, `tex.sprint` and `tex.write` write the input, which TeX reads
/// back next.  `texio.write`, `texio.write_nl`, `io.write` and Lua's `print`
/// write the transcript, the log and the terminal -- logging is a report, not
/// source.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChunkDestination {
    /// The bytes are read back by TeX.
    Input,
    /// The bytes go to the log and the terminal.
    Transcript,
}

/// One thing a chunk wrote and how it is read back.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LuaChunk {
    /// The bytes written.
    pub text: Vec<u8>,
    /// Whether they are other characters: `tex.write` writes them, and
    /// LuaTeX turns each into one, while `tex.print` writes a line of TeX.
    pub other: bool,
    /// The catcode `tex.cprint` asked for each character, when it named one.
    pub catcode: Option<u8>,
    /// The positive catcode table `tex.print(table, ...)` selected.
    pub catcode_table: Option<u16>,
    /// Where the bytes go: the input or the transcript.
    pub destination: ChunkDestination,
}

/// One open write stream: the file it will become and the lines so far.
struct Stream {
    name: String,
    text: String,
}

/// The index of a write stream, if `number` names one: only 0 to 15 are files
/// (tex.web:24930).
fn stream_index(number: i32) -> Option<usize> {
    match number {
        0..=15 => usize::try_from(number).ok(),
        _ => None,
    }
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

/// The mode a list is being built in (`tex.web:20320`).
///
/// TeX also has the two math modes; they arrive with math lists.  The vertical
/// mode is the page, the internal vertical mode is the inside of a `\vbox`,
/// and the restricted horizontal mode is the inside of an `\hbox`.  There is
/// no unrestricted horizontal mode yet, because that is a paragraph.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// The page, or a `\vbox` that has already been packed.
    Vertical,
    /// The inside of a `\vbox` or `\vtop`.
    InternalVertical,
    /// A paragraph: the horizontal list the line breaker will cut.
    Horizontal,
    /// The inside of an `\hbox`.
    RestrictedHorizontal,
    /// A formula.  The list a math level holds is an mlist, not a list of
    /// nodes: `Level::math` carries it (see `docs/notes/math-architecture.md`).
    Math,
}

impl Mode {
    /// Whether nodes are appended horizontally.
    #[must_use]
    pub const fn is_horizontal(self) -> bool {
        matches!(self, Mode::Horizontal | Mode::RestrictedHorizontal)
    }

    /// Whether the list is vertical, inside a `\vbox` or not.  `\prevdepth`
    /// and `\prevgraf` are `abs(mode)=vmode` tests (tex.web:8465), and both
    /// vertical modes answer.
    #[must_use]
    pub const fn is_vertical(self) -> bool {
        matches!(self, Mode::Vertical | Mode::InternalVertical)
    }
}

/// Which dimension of a box `\wd`, `\ht` and `\dp` write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BoxDim {
    Width,
    Height,
    Depth,
}

/// The type `\lastnodetype` reports for a node (pdftex.web:10057): TeX's
/// node type plus one, with a character node as zero.
fn node_type(node: &Node) -> i32 {
    match node {
        Node::Glyph(_) | Node::Word(_) => 0,
        Node::HList(_) => 1,
        Node::VList(_) => 2,
        Node::Rule(_) => 3,
        Node::Ins(_) => 4,
        Node::Mark(_) => 5,
        Node::Adjust(_) => 6,
        Node::Ligature(_) => 7,
        Node::Discretionary(_) => 8,
        Node::Special(_) | Node::Write(_) | Node::SavePos | Node::Tag(_) => 9,
        Node::Math(_) => 10,
        // A direction directive is a math node with an LR subtype in e-TeX
        // (etex.ch:3880), so it reports the math number as well.
        Node::Dir(_) => 10,
        // A leaders node is a glue node with the leaders subtype in TeX, so
        // both report 11.
        Node::Glue(_) | Node::Leaders(_) => 11,
        Node::Kern(_) => 12,
        Node::Penalty(_) => 13,
    }
}

/// The kern width, the glue specification and the node type at the tail of a
/// list: what `\lastkern`, `\lastskip` and `\lastnodetype` read
/// (`tex.web:8543`, pdftex.web:10057).  An empty list has no tail, so the
/// type is -1 and the other two are zero.
/// What `\lastkern`, `\lastskip` and `\lastpenalty` read off the tail.
fn tail_measure(tail: Option<&Node>) -> (i32, Glue, i32, i32) {
    match tail {
        Some(node) => {
            let (kern, skip, penalty) = match node {
                Node::Kern(w) => (*w, Glue::default(), 0),
                Node::Glue(g) => (0, eqtb_glue(g), 0),
                Node::Penalty(p) => (0, Glue::default(), *p),
                _ => (0, Glue::default(), 0),
            };
            (kern, skip, penalty, node_type(node))
        }
        None => (0, Glue::default(), 0, -1),
    }
}

/// The eqtb's glue, from the box crate's.
fn eqtb_glue(g: &BoxGlue) -> Glue {
    Glue {
        width: g.width,
        stretch: g.stretch,
        shrink: g.shrink,
        stretch_order: g.stretch_order.index() as u8,
        shrink_order: g.shrink_order.index() as u8,
    }
}

/// The box crate's glue, from the eqtb's.
fn box_glue(g: Glue) -> BoxGlue {
    BoxGlue {
        width: g.width,
        stretch: g.stretch,
        shrink: g.shrink,
        stretch_order: order_of(g.stretch_order),
        shrink_order: order_of(g.shrink_order),
        // The name belongs to the node, not to the eqtb's value: a caller
        // that read a parameter adds it with `named`.
        name: None,
    }
}

/// The glue `\hfil` and its seven relatives append (tex.web:3359): one
/// point of stretch, and the order that says how infinite it is.
fn infinite_glue(p: Primitive) -> (bool, prelum_box::Glue) {
    /// One point, in scaled points.
    const UNITY: i32 = 65_536;
    let (vskip, stretch, order, shrink) = match p {
        Primitive::Hfil => (false, UNITY, Order::Fil, 0),
        Primitive::Hfill => (false, UNITY, Order::Fill, 0),
        Primitive::Hss => (false, UNITY, Order::Fil, UNITY),
        Primitive::Hfilneg => (false, -UNITY, Order::Fil, 0),
        Primitive::Vfil => (true, UNITY, Order::Fil, 0),
        Primitive::Vfill => (true, UNITY, Order::Fill, 0),
        Primitive::Vss => (true, UNITY, Order::Fil, UNITY),
        // \vfilneg, the only one left.
        _ => (true, -UNITY, Order::Fil, 0),
    };
    let glue = prelum_box::Glue {
        width: 0,
        stretch,
        shrink,
        stretch_order: order,
        shrink_order: if shrink == 0 {
            Order::Normal
        } else {
            Order::Fil
        },
        name: None,
    };
    (vskip, glue)
}

/// `norm_min` (tex.web:21113): \lefthyphenmin and \righthyphenmin are
/// clamped to 1..=63 before hyphenation sees them.
fn norm_min(h: i32) -> u8 {
    h.clamp(1, 63) as u8
}

/// A name with no extension gets `.tex`, as TeX's `open_write_file` does
/// (tex.web:24930); the whatsit prints the name as written.
fn open_name(name: String) -> String {
    if crate::expand::has_file_extension(&name) {
        name
    } else {
        format!("{name}.tex")
    }
}

/// One step of the page-output walk, in node order: a deferred `\write` or
/// the `\pdfsavepos` marker that updates `\pdflastxpos` before later writes
/// are expanded.
enum ShipWrite {
    OpenOut { number: i32, name: Vec<Token> },
    Write { stream: i32, tokens: Vec<Token> },
    CloseOut { number: i32 },
    SavePos { x: i32, y: i32 },
    Special { text: Vec<u8> },
    LateLua { tokens: Vec<Token> },
    LateLuaFunction { id: i32 },
}

/// Whether a node may stand in a discretionary list (tex.web:21465): boxes,
/// rules, kerns, characters and ligatures, and nothing else.  Glue and
/// penalties are refused.
fn discretionary_item(node: &Node) -> bool {
    matches!(
        node,
        Node::HList(_)
            | Node::VList(_)
            | Node::Rule(_)
            | Node::Glyph(_)
            | Node::Ligature(_)
            // A native word is a run of characters, so it may stand in a
            // discretionary list as a character may; `pro\-gramming` under
            // `xetex` is what put one there and read as improper.
            | Node::Word(_)
            | Node::Kern(_)
            | Node::Tag(crate::show::KERN_TAG_EXPLICIT | crate::show::KERN_TAG_ACCENT)
    )
}

fn order_of(o: u8) -> Order {
    match o {
        0 => Order::Normal,
        1 => Order::Fil,
        2 => Order::Fill,
        _ => Order::Filll,
    }
}

/// Which box command is building a level.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BoxKind {
    Hbox,
    Vbox,
    Vtop,
}

/// Which e-TeX saved-discard list an unbox takes (etex.ch:6315).
#[derive(Clone, Copy)]
enum SavedDiscards {
    /// The page builder's, taken by `\pagediscards`.
    Page,
    /// The last `\vsplit`'s, taken by `\splitdiscards`.
    Split,
}

/// Where a finished box goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BoxTarget {
    /// Append it to the enclosing list, packed to this size and moved by
    /// `shift`.  The shift is part of the box context, not a property of the
    /// list: `box_end` stores it in the box it is about to append
    /// (tex.web:20882).
    Append { spec: Target, shift: i32 },
    /// Store it in a box register, packed to this size.
    Register {
        index: u16,
        global: bool,
        spec: Target,
    },
    /// Ship it out: it becomes a page (tex.web:1275).
    Ship { spec: Target },
    /// The material of an `\insert`: it becomes an insertion node for this
    /// class rather than a box (tex.web:21220).  The three parameters the
    /// node carries are read at the closing brace, before the group is
    /// unsaved, so an assignment inside the material applies
    /// (tex.web:21214).
    Insert {
        class: u8,
        spec: Target,
        split_top: prelum_box::Glue,
        split_depth: i32,
        float_cost: i32,
    },
    /// The box a `\leaders` repeats: it waits for the skip that says how
    /// much room it fills (tex.web:20915).
    Leader { kind: LeaderKind, spec: Target },
    /// The material of a `\vadjust`: vertical material that joins the
    /// list after the line it was written in (tex.web:21191).
    Vadjust { spec: Target },
    /// The body of a `\vcenter` (tex.web:22112): a vertical list that
    /// becomes a box centered on the axis of the formula.
    Vcenter { spec: Target },
}

impl BoxTarget {
    /// A box that joins the current list where it stands.
    fn append() -> BoxTarget {
        BoxTarget::Append {
            spec: Target::Natural,
            shift: 0,
        }
    }

    fn spec(self) -> Target {
        match self {
            BoxTarget::Append { spec, .. }
            | BoxTarget::Register { spec, .. }
            | BoxTarget::Ship { spec }
            | BoxTarget::Insert { spec, .. }
            | BoxTarget::Leader { spec, .. }
            | BoxTarget::Vadjust { spec }
            | BoxTarget::Vcenter { spec } => spec,
        }
    }

    fn with_spec(self, spec: Target) -> BoxTarget {
        match self {
            BoxTarget::Append { shift, .. } => BoxTarget::Append { spec, shift },
            BoxTarget::Register { index, global, .. } => BoxTarget::Register {
                index,
                global,
                spec,
            },
            BoxTarget::Ship { .. } => BoxTarget::Ship { spec },
            BoxTarget::Insert {
                class,
                split_top,
                split_depth,
                float_cost,
                ..
            } => BoxTarget::Insert {
                class,
                spec,
                split_top,
                split_depth,
                float_cost,
            },
            BoxTarget::Leader { kind, .. } => BoxTarget::Leader { kind, spec },
            BoxTarget::Vadjust { .. } => BoxTarget::Vadjust { spec },
            BoxTarget::Vcenter { .. } => BoxTarget::Vcenter { spec },
        }
    }
}

/// The depth TeX records for "nothing here yet" (tex.web:4321).
pub(crate) const IGNORE_DEPTH: i32 = -65_536_000;

/// One open list, with the mode that says what may be appended to it.
struct Level {
    mode: Mode,
    list: Vec<Node>,
    /// The formula a math level builds.  `Some` exactly when `mode` is
    /// `Mode::Math`: the mlist lives on the level, as `cur_list` does in TeX,
    /// so a subformula is a level of the same nest as a box (see
    /// `docs/notes/math-architecture.md`).
    math: Option<math::MathState>,
    /// The input line the level was entered on, which `\showlists` prints.
    line: i32,
    /// The `\prevdepth` of the enclosing list, which comes back when this
    /// one is popped (`push_nest`, tex.web:4335).
    saved_prevdepth: i32,
    /// The `\prevgraf` of the enclosing list, saved the same way.
    saved_prev_graf: i32,
    /// `\spacefactor` (`cur_list.aux`, tex.web:4336): the space factor of
    /// this horizontal list.  `push_nest` carries it over (tex.web:4378) and
    /// the callers set it -- 1000 for a paragraph, a box or an accent, 0 for
    /// a row.  `\spacefactor` itself is a global assignment, so a group does
    /// not restore it.
    space_factor: i32,
    /// Paragraph language state, saved with the level like TeX's `prev_graf`
    /// and `clang` (`cur_list.aux`, tex.web:4336): a box inside a paragraph
    /// has its own paragraph and must not disturb the outer one.
    para_lang: u8,
    para_lhm: u8,
    para_rhm: u8,
    clang: u8,
}

/// One open group, in step with the eqtb's save stack.
///
/// A plain brace and a box both open a group, but only the box has a list to
/// pack when the matching brace arrives.
#[derive(Debug)]
enum Group {
    /// A `{` in the input.
    Plain,
    /// `\begingroup`: like a `{`, but a `}` cannot close it and
    /// `\currentgrouptype` reports 2 rather than 1.
    SemiSimple,
    /// A formula group: a braced subformula, a `\left` body or the `$`
    /// level itself.  `dest` says what its list becomes (tex.web:22331).
    Math { dest: math::MathDest },
    /// The four branches of a `\mathchoice` (math_choice_group,
    /// tex.web:22160).  Each branch is a `Group::Math` above this one.
    MathChoice { which: u8, choices: [Vec<Item>; 4] },
    /// The body of a box command.  A formula the box interrupts stays on its
    /// own level below, so nothing has to be set aside here
    /// (tex.web:21883).
    Box { target: BoxTarget, kind: BoxKind },
    /// The material `\noalign` contributes between two rows (tex.web:15514).
    AlignNoAlign,
    /// One of the three lists of a `\discretionary` (disc_group,
    /// tex.web:21388).  `which` says which one this group is building; the
    /// two already finished lists wait here until the third closes.
    Disc {
        which: u8,
        pre: Vec<Node>,
        post: Vec<Node>,
    },
    /// The body of LuaTeX's `\localleftbox`/`\localrightbox`.
    LocalBox { right: bool },
    /// The body of `\halign` or `\valign` (tex.web:15345).  The rows are not
    /// math, and the packed alignment becomes one atom of the formula that
    /// stands on its own level below.
    Align,
    /// The `\output` routine, which TeX runs in a nest of its own
    /// (output_group, tex.web:19926).  What the routine leaves behind is
    /// discarded when the group ends.
    Output,
}

/// Which kind of formula a `$`/`$$` math shift group is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MathShiftKind {
    Inline,
    Display,
}

/// The context a box group was opened with, for `\showgroups`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BoxContext {
    Plain,
    /// `amount` is TeX's `box_context` shift (positive is down or right),
    /// and `vertical` says whether the enclosing mode was vertical, which
    /// selects `\moveright`/`\moveleft` over `\lower`/`\raise`.
    Shift { amount: i32, vertical: bool },
    SetBox { index: u16, global: bool },
    Ship,
    Leader(LeaderKind),
}

/// What `\showgroups` prints after a group's kind (etex.ch:3519).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GroupShow {
    Simple,
    Begingroup,
    Output,
    Math,
    MathShift(MathShiftKind),
    MathLeft { middle: bool },
    MathChoice { which: u8 },
    Disc { which: u8 },
    Insert { class: u8 },
    Vcenter { spec: Target },
    Box {
        context: BoxContext,
        spec: Target,
        kind: BoxKind,
        adjusted: bool,
    },
    AlignOuter { halign: bool, spec: Target },
    AlignInner,
    NoAlign,
}

/// The metadata of one open group, mirroring the words e-TeX keeps on its
/// save stack for a level boundary: the group code (`\currentgrouptype`),
/// the line it was entered on, and the context `\tracinggroups` and
/// `\showgroups` print.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct GroupInfo {
    code: u8,
    line: u32,
    show: GroupShow,
}

/// `print_group`'s name for a group code (etex.ch:3304).
pub(crate) fn group_code_name(code: u8) -> &'static str {
    match code {
        1 => "simple",
        2 => "hbox",
        3 => "adjusted hbox",
        4 => "vbox",
        5 => "vtop",
        6 => "align",
        7 => "no align",
        8 => "output",
        9 => "math",
        10 => "disc",
        11 => "insert",
        12 => "vcenter",
        13 => "math choice",
        14 => "semi simple",
        15 => "math shift",
        16 => "math left",
        _ => "bottom level",
    }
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

/// `xn_over_d(value, n, d)` (tex.web:9016): `value*n/d`, rounded to the
/// nearest integer.  Used for the space factor's stretch and shrink.
/// `xn_over_d` (tex.web:2299): `value * n / d`, truncated toward zero.
///
/// The space factor scales a space's stretch and shrink with this, and TeX
/// truncates rather than rounds: a sentence space's stretch is
/// `xn_over_d(109226, 1250, 1000)`, which is 136532 and not 136533.  One
/// scaled point here changes a justified line's stretch total, and with it
/// every space after the second in the line.
fn scale_by(value: i32, n: i32, d: i32) -> i32 {
    (i64::from(value) * i64::from(n) / i64::from(d)) as i32
}

/// XeTeX's `snap_zone` (`XeTeX_ext.c`): snap a metric to a known zone
/// (baseline, x-height, cap-height) when within 4% of the em.
fn snap_zone_metric(value: i32, zone: i32, fuzz: i32) -> i32 {
    let difference = value - zone;
    if difference <= fuzz && difference >= -fuzz {
        zone
    } else {
        value
    }
}

/// One channel of the `rg ... RG` colour command l3color/luaotfload builds.
fn format_color_channel(value: f64) -> String {
    if (value - 0.0).abs() < 1e-9 {
        String::from("0.0")
    } else if (value - 1.0).abs() < 1e-9 {
        String::from("1.0")
    } else {
        let text = format!("{value:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn color_command(rgb: [f64; 3]) -> String {
    let r = format_color_channel(rgb[0]);
    let g = format_color_channel(rgb[1]);
    let b = format_color_channel(rgb[2]);
    format!("{r} {g} {b} rg {r} {g} {b} RG")
}

/// TeX's `round`: the nearest integer, halfway cases away from zero.
fn round_half_away(num: i64, den: i64) -> i32 {
    let rounded = if num >= 0 {
        (num + den / 2) / den
    } else {
        (num - den / 2) / den
    };
    rounded as i32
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
    /// `\dump`: the run ended so that the host can write the tables
    /// (tex.web:20471).  Nothing is written by the interpreter.
    Dumped,
    /// The first control sequence this engine does not implement.
    Unsupported(Cs),
    /// A fatal error: the run cannot go on (`fatal_error`, tex.web:93).
    Fatal,
}

/// Which font integer \hyphenchar and \skewchar write.
#[derive(Clone, Copy)]
enum FontInt {
    Hyphen,
    Skew,
}

/// The engine, as far as it exists.
fn fatal_input_context(name: &str) -> Vec<crate::expand::ContextEntry> {
    vec![crate::expand::ContextEntry {
        description: "<*> ".to_string(),
        before: format!("\\input {name}^^M"),
        after: String::new(),
        bottom: true,
        top: true,
    }]
}

pub struct Interpreter {
    ex: Expander,
    /// The control sequence being dispatched, for scanner error messages
    /// that name the command (`\tokens`, ...).
    command_cs: Option<Cs>,
    tokens: Vec<Token>,
    capture_tokens: bool,
    /// A token the expander has already read and that the main loop must
    /// execute next without reading it again: `\ignorespaces` stops on it
    /// with `get_x_token`, so putting it back would turn a macro-body token
    /// into `<recently read>` (tex.web:20384).
    pending_token: Option<Spanned>,
    diags: Vec<Diagnostic>,
    /// The `!` lines of the run, in order, with TeX's trailing period left
    /// off.  Besides the diagnostics this includes the "OK" that `\showbox`
    /// and `\showlists` print (tex.web:23729); those are not errors, so they
    /// stay out of `diags` and out of the CLI's failure decision.  Comparing
    /// this list with trip.log's `!` lines is the transcript frontier.
    complaints: Vec<String>,
    /// What `\message` and `\show` have written, in order.  TeX writes to a
    /// terminal and a transcript file; one string is both, because the order is
    /// the only thing a test can check.
    transcript: String,
    /// The number of characters on the transcript's last line, which
    /// `\message` needs for `max_print_line` (tex.web:23556).  Kept as the
    /// text is written, because counting it each time is quadratic.
    column: usize,
    /// The terminal's line offset, separate from the transcript's.  A write
    /// to the log-only pseudo-stream ends the transcript line but leaves the
    /// terminal where it was, and `\message` separates its text when either
    /// offset is non-zero (tex.web:1469, 1499, 23556).
    term_column: usize,
    stop: Option<Stop>,
    /// Whether `main_control` has been entered.  `\everyjob` is read there
    /// (tex.web:20041), which a process reaches once; a test that feeds the
    /// engine a second source does not start a second job.
    started: bool,
    /// `long_help_seen` (tex.web:23570): the long `\errmessage` help is
    /// printed only once outside `\errorstopmode`.
    long_help_seen: bool,
    /// The name of the document source pushed first, for the `<*>` context
    /// line TeX shows when the terminal input runs out.
    main_input: Option<String>,
    /// e-TeX's LR stack: the direction runs still open, outermost first.  A
    /// display interrupts a paragraph and resumes it (etex.ch:3916-3952), so
    /// the stack crosses the display; `new_graf` clears it.
    lr_stack: Vec<DirKind>,
    /// `\noboundary` saw a character: the next character appended ignores
    /// the font's left-boundary program (tex.web:20049).
    cancel_boundary: bool,
    /// Glue and kerns on the page that wait for the next box before they are
    /// measured (tex.web:19496).
    page_pending: Vec<Node>,
    /// The pages that have been fired, oldest first.
    pages: Vec<Node>,
    /// The ten counters each page recorded when it was shipped, in step with
    /// `pages` (tex.web:12650).
    page_counts: Vec<[i32; 10]>,
    /// `set_box_allowed` (tex.web:1798): a `\setbox` is refused while
    /// `do_assignments` is executing another prefixed command.
    set_box_allowed: bool,
    /// What the page builder has still to contribute when the routine ends:
    /// the remainder of a fired page, ahead of anything an earlier fire left
    /// (tex.web:19937).
    resume: VecDeque<Node>,
    /// Contributions sitting on the vertical list that `build_page` has not
    /// examined yet (tex.web:19409): TeX appends with `tail_append` and only
    /// measures the page when a command calls `build_page`.
    pending_contrib: VecDeque<Node>,
    /// The e-TeX subtype tag of the next outer-list kern while contributions
    /// move to the page (`Node::Tag` stands in for TeX's kern subtype).
    page_kern_tag: Option<u32>,
    /// The insertions the fired page could not hold.  They are contributed
    /// again before the remainder once the output routine ends
    /// (tex.web:19766).
    held: Vec<Node>,
    /// `page_disc` (etex.ch:6305): the glue, kerns and penalties the page
    /// builder removed from the top of the page while `\savingvdiscards`
    /// was positive, until `\pagediscards` takes them.
    page_discards: Vec<Node>,
    /// `split_disc` (etex.ch:6307): the same for the last `\vsplit`.
    split_discards: Vec<Node>,
    /// A contribution is being appended without driving the page builder,
    /// the way `tail_append` does (tex.web:21120).  The breakpoint it leaves
    /// behind waits in `deferred_break` until the caller builds the page.
    defer_page: bool,
    /// The index of that breakpoint in the page list, once it is costed.
    deferred_break: Option<usize>,
    /// Set while a display is being appended to the page: a break is costed
    /// and remembered, but the page may not fire in the middle of the
    /// sequence.  TeX appends the display with `tail_append` and builds the
    /// page only after `resume_after_display` (tex.web:22622), so an eject
    /// there would put the output routine's nest in the middle of the
    /// display.
    hold_page: bool,
    /// The `\prelum@endoutput` sentinel that ends an output routine.
    end_output: Cs,
    /// The one token saved by `\afterassignment` (tex.web:23464).  It is a
    /// single halfword, not a list, so a second `\afterassignment` replaces it.
    after_token: Option<Spanned>,
    /// The open lists, innermost last.  The first level is the page.
    levels: Vec<Level>,
    /// The open groups, in step with the eqtb's save stack.
    groups: Vec<Group>,
    /// One `GroupInfo` per open group, in step with `groups`.
    group_infos: Vec<GroupInfo>,
    /// The info of the group `pop_group` just removed, waiting for
    /// `close_group` to print its `{leaving ...}` line after the eqtb is
    /// restored (etex.ch:775).
    closing_info: Option<GroupInfo>,
    /// The hyphenation tables.  TeX keeps them in globals rather than the
    /// eqtb, because `\patterns` is an INITEX command (tex.web:18837).
    hyphen: Hyphenation,
    /// `trie_not_ready` (tex.web:18584): true while iniTeX is still building
    /// the format.  e-TeX's `\hyphenation` reads a language's saved codes
    /// only after the trie is packed (etex.ch:2079).
    trie_not_ready: bool,
    /// This interpreter is the iniTeX run that builds a format, not the
    /// document run of a loaded one.  TeX reports errors in both, but our
    /// host exits nonzero on any diagnostic, so the ini-only `\patterns`
    /// test's expected "Not a letter" must stay out of `diags`.
    ini_build: bool,
    /// Where `\font` reads metric files.
    font_source: Option<Box<dyn FontSource>>,
    /// Whether the luaotfload colour-handler callback messages were written.
    lua_color_handler_logged: bool,
    /// The open write streams, by number: a `\write` to a stream that is
    /// open goes to its file, not to the transcript (tex.web:24930).
    streams: [Option<Stream>; 16],
    /// Where a closed stream's file goes.
    sink: Option<Box<dyn FileSink>>,
    /// `\immediate` was seen: the next command is not deferred.
    immediate: bool,
    /// The insertion classes the current page has taken, and how full each
    /// one is (tex.web:19199).
    page_inserts: Vec<PageInsert>,
    /// Nesting depth of LuaTeX scanner local control blocks.
    local_control_level: u32,
    /// LuaTeX's current paragraph local boxes.
    local_left_box: Option<Node>,
    local_right_box: Option<Node>,
    /// Group saves for the local boxes, oldest first: `(depth, old value)`.
    local_left_box_saves: Vec<(usize, Option<Node>)>,
    local_right_box_saves: Vec<(usize, Option<Node>)>,
    /// The box a `\leaders` repeats, waiting for the skip that follows it
    /// (tex.web:20915).
    pending_leader: Option<(LeaderKind, Node)>,
    /// The open alignments, innermost last (tex.web:15306).
    aligns: Vec<align::Alignment>,
    /// `\endtemplate`, interned once.
    end_template_cs: Cs,
    /// Where the last shipped `\pdfsavepos` sat, in scaled points from the
    /// page's top-left corner (`\pdflastxpos`, `\pdflastypos`).
    last_x_pos: i32,
    last_y_pos: i32,
}

/// The metrics the paragraph builder reads when a hyphen falls inside a
/// ligature and the word has to be set again.
struct ParagraphMetrics<'a>(&'a Eqtb);

impl prelum_par::FontMetrics for ParagraphMetrics<'_> {
    fn tfm(&self, font: u16) -> Option<&prelum_font_tfm::Tfm> {
        self.0.font(font).metrics.as_ref()?.tfm()
    }

    fn hyphen_char(&self, font: u16) -> Option<u32> {
        let ch = self.0.font(font).hyphen_char;
        (0..=255).contains(&ch).then_some(ch as u32)
    }
}

impl prelum_par::Reshape for ParagraphMetrics<'_> {
    /// Set a native word again after a hyphen breaks it.
    fn reshape(&self, font: u16, chars: &[u32]) -> Option<Node> {
        match self.0.font(font).metrics.as_ref()? {
            FontMetrics::OpenType(otf) => Some(lig::native_word(font, otf, chars)),
            FontMetrics::Tfm(_) => None,
        }
    }
}

/// pdfTeX's per-character protrusion widths (`char_pw`, pdftex.web:20866):
/// `round_xn_over_d(quad, lp_code/rp_code, 1000)`, with the codes stored on
/// the character's font.
struct FontProtrusion<'a> {
    eqtb: &'a Eqtb,
    line_breaking: bool,
}

impl FontProtrusion<'_> {
    fn char_pw(&self, node: &Node, kind: CharCodeKind) -> i32 {
        let (font, ch) = match node {
            Node::Glyph(glyph) => (glyph.font, glyph.ch),
            Node::Ligature(ligature) => (ligature.font, ligature.ch),
            _ => return 0,
        };
        let font_data = self.eqtb.font(font);
        let code = font_data.char_code(kind, ch);
        if code == 0 {
            return 0;
        }
        let quad = font_data.params.get(5).copied().unwrap_or(0);
        round_xn_over_d(quad, code, 1000)
    }
}

impl prelum_par::Protrusion for FontProtrusion<'_> {
    fn left_width(&self, node: &Node) -> i32 {
        self.char_pw(node, CharCodeKind::Lp)
    }

    fn right_width(&self, node: &Node) -> i32 {
        self.char_pw(node, CharCodeKind::Rp)
    }

    fn affects_line_breaking(&self) -> bool {
        self.line_breaking
    }
}

impl Interpreter {
    /// An iniTeX engine under the pdfTeX personality.
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        Self::with_personality(Personality::PdfTeX, catcodes)
    }

    /// An iniTeX engine under `personality`, chosen once (docs/08 F1).
    #[must_use]
    pub fn with_personality(personality: Personality, catcodes: CatcodeTable) -> Self {
        let mut ex = Expander::with_personality(personality, catcodes);
        if personality == Personality::LuaTeX {
            ex.eqtb_mut().set_int_par(IntPar::Outputmode, 1, true);
            ex.eqtb_mut().set_dimen_par(DimenPar::Pagewidth, 39_158_276, true);
            ex.eqtb_mut().set_dimen_par(DimenPar::Pageheight, 55_380_990, true);
        }
        // \nullfont exists before any \font runs (tex.web:10784).
        let nullfont = ex.lexer_mut().interner_mut().intern_multi(b"nullfont");
        ex.eqtb_mut().set(nullfont, Meaning::Font(0), true);
        let ex_end_template = ex.lexer_mut().interner_mut().intern_multi(b"endtemplate");
        let end_output = ex
            .lexer_mut()
            .interner_mut()
            .intern_multi(b"prelum@endoutput");
        Self {
            ex,
            command_cs: None,
            tokens: Vec::new(),
            capture_tokens: false,
            pending_token: None,
            diags: Vec::new(),
            complaints: Vec::new(),
            transcript: String::new(),
            column: 0,
            term_column: 0,
            stop: None,
            started: false,
            long_help_seen: false,
            main_input: None,
            lr_stack: Vec::new(),
            cancel_boundary: false,
            page_pending: Vec::new(),
            pages: Vec::new(),
            page_counts: Vec::new(),
            set_box_allowed: true,
            resume: VecDeque::new(),
            pending_contrib: VecDeque::new(),
            page_kern_tag: None,
            held: Vec::new(),
            page_discards: Vec::new(),
            split_discards: Vec::new(),
            defer_page: false,
            deferred_break: None,
            hold_page: false,
            end_output,
            after_token: None,
            font_source: None,
            lua_color_handler_logged: false,
            streams: Default::default(),
            sink: None,
            immediate: false,
            pending_leader: None,
            page_inserts: Vec::new(),
            local_control_level: 0,
            local_left_box: None,
            local_right_box: None,
            local_left_box_saves: Vec::new(),
            local_right_box_saves: Vec::new(),
            levels: vec![Level {
                mode: Mode::Vertical,
                list: Vec::new(),
                math: None,
                line: 0,
                saved_prevdepth: IGNORE_DEPTH,
                saved_prev_graf: 0,
                space_factor: 1000,
                para_lang: 0,
                para_lhm: 2,
                para_rhm: 2,
                clang: 0,
            }],
            groups: Vec::new(),
            group_infos: Vec::new(),
            closing_info: None,
            hyphen: Hyphenation::new(),
            trie_not_ready: true,
            ini_build: true,
            aligns: Vec::new(),
            end_template_cs: ex_end_template,
            last_x_pos: 0,
            last_y_pos: 0,
        }
    }

    /// A loaded format has its hyphenation trie packed, so e-TeX's saved
    /// codes are in force and `\patterns` is too late (tex.web:18736,
    /// etex.ch:2079).
    pub fn mark_format_loaded(&mut self) {
        self.trie_not_ready = false;
        self.ini_build = false;
    }

    /// An engine in the state plain.tex leaves it in.
    ///
    /// iniTeX starts with every parameter at zero: it fills the tables and
    /// nothing else.  The values a document expects — `\baselineskip` 12pt,
    /// `\parfillskip` 0pt plus 1fil, `\maxdepth` 4pt — are plain.tex's.
    /// Until there is a format to load, this constructor stands in for it:
    /// [`Interpreter::new`] plus the parameters plain.tex assigns.
    ///
    /// The values are the ones the engine has always started with, plus the
    /// math parameters plain.tex assigns: `\delimiterfactor=901`, the three
    /// `mu` skips, and the display skips.
    #[must_use]
    pub fn plain(catcodes: CatcodeTable) -> Self {
        Self::plain_with_personality(Personality::PdfTeX, catcodes)
    }

    /// The state plain.tex leaves behind, under `personality`.
    #[must_use]
    pub fn plain_with_personality(personality: Personality, catcodes: CatcodeTable) -> Self {
        /// One point, in scaled points.
        const UNITY: i32 = 65_536;
        let mut it = Self::with_personality(personality, catcodes);
        it.trie_not_ready = false;
        it.ini_build = false;
        {
            let eqtb = it.ex.eqtb_mut();
            for (parameter, value) in [
                // plain.tex:339, 352.  A paragraph with neither of these is
                // set at width zero and unindented, which is what the engine
                // had until it mattered.  hsize is 6.5in, and an inch is
                // 72.27pt, so 469.755pt -- 30,785,863 scaled points, which is
                // what tex prints as 469.75499pt.
                (DimenPar::HSize, 30_785_863),
                // plain.tex:340: \vsize=8.9in, which tex prints as 643.20255pt.
                (DimenPar::VSize, 42_152_922),
                (DimenPar::ParIndent, 20 * UNITY),
                (DimenPar::MaxDepth, 4 * UNITY),
                (DimenPar::SplitMaxDepth, prelum_box::MAX_DIMEN),
                (DimenPar::BoxMaxDepth, prelum_box::MAX_DIMEN),
                (DimenPar::DelimiterShortfall, 5 * UNITY),
                // 1.2pt, which is 12/10 of a point.
                (DimenPar::NullDelimiterSpace, 12 * UNITY / 10),
                (DimenPar::ScriptSpace, UNITY / 2),
                // 0.1pt: what hides a small overfull box by default
                // (plain.tex:336-337).  iniTeX has no fuzz at all.
                (DimenPar::HFuzz, UNITY / 10),
                (DimenPar::VFuzz, UNITY / 10),
            ] {
                eqtb.set_dimen_par(parameter, value, true);
            }
            // iniTeX leaves `\newlinechar` at 0, which is the code of the
            // null character, so nothing ends a line until plain.tex says
            // which one does (plain.tex:326).
            eqtb.set_int_par(IntPar::NewLineChar, -1, true);
            eqtb.set_int_par(IntPar::DelimiterFactor, 901, true);
            // The paragraph parameters plain.tex installs.  iniTeX leaves
            // `\tolerance` at 10000 (tex.web:5235), so without these the
            // second pass accepts lines that plain's 200 rejects and the
            // last pass never runs; a narrow measure then gets one line too
            // many (plain.tex:281-301).
            for (parameter, value) in [
                (IntPar::Pretolerance, 100), // plain.tex:281
                (IntPar::Tolerance, 200),    // plain.tex:282
                (IntPar::HBadness, 1000),    // plain.tex:283
                (IntPar::VBadness, 1000),    // plain.tex:284
                (IntPar::LinePenalty, 10),   // plain.tex:285
                (IntPar::HyphenPenalty, 50), // plain.tex:286
                (IntPar::ExHyphenPenalty, 50), // plain.tex:287
                (IntPar::ClubPenalty, 150),  // plain.tex:290
                (IntPar::WidowPenalty, 150), // plain.tex:291
                (IntPar::BrokenPenalty, 100), // plain.tex:293
                (IntPar::DoubleHyphenDemerits, 10_000), // plain.tex:299
                (IntPar::FinalHyphenDemerits, 5_000), // plain.tex:300
                (IntPar::AdjDemerits, 10_000), // plain.tex:301
                // Upper case words are hyphenated (plain.tex:315); iniTeX
                // leaves it off, so a paragraph of capitals sets differently.
                (IntPar::UCHyph, 1),
            ] {
                eqtb.set_int_par(parameter, value, true);
            }
            // The penalties plain.tex sets for breaks around a display
            // (plain.tex:294): a line is broken before a display off a
            // widow's neck only reluctantly.
            eqtb.set_int_par(IntPar::PreDisplayPenalty, 10_000, true);
            eqtb.set_int_par(IntPar::DisplayWidowPenalty, 50, true);
            let normal = |width: i32, stretch: i32, shrink: i32| Glue {
                width,
                stretch,
                shrink,
                stretch_order: 0,
                shrink_order: 0,
            };
            for (parameter, glue) in [
                (GluePar::BaselineSkip, normal(12 * UNITY, 0, 0)),
                (GluePar::ParSkip, normal(0, UNITY, 0)),
                (
                    GluePar::AboveDisplaySkip,
                    normal(10 * UNITY, 2 * UNITY, 5 * UNITY),
                ),
                (
                    GluePar::BelowDisplaySkip,
                    normal(10 * UNITY, 2 * UNITY, 5 * UNITY),
                ),
                (
                    GluePar::AboveDisplayShortSkip,
                    normal(7 * UNITY, 2 * UNITY, 4 * UNITY),
                ),
                (
                    GluePar::BelowDisplayShortSkip,
                    normal(7 * UNITY, 2 * UNITY, 4 * UNITY),
                ),
                (GluePar::TopSkip, normal(10 * UNITY, 0, 0)),
                (GluePar::SplitTopSkip, normal(10 * UNITY, 0, 0)),
                // The three mu skips of plain.tex: 3mu, 4mu plus 2mu minus
                // 4mu, and 5mu plus 5mu.  A muskip stores 65536 as one mu,
                // which is what `mu_mult` expects (tex.web:14091).
                (GluePar::ThinMuSkip, normal(3 * UNITY, 0, 0)),
                (GluePar::MedMuSkip, normal(4 * UNITY, 2 * UNITY, 4 * UNITY)),
                (GluePar::ThickMuSkip, normal(5 * UNITY, 5 * UNITY, 0)),
                // 0pt plus 1fil: what pushes the last line of a paragraph.
                (
                    GluePar::ParFillSkip,
                    Glue {
                        width: 0,
                        stretch: UNITY,
                        shrink: 0,
                        stretch_order: Order::Fil as u8,
                        shrink_order: 0,
                    },
                ),
            ] {
                eqtb.set_glue_par(parameter, glue, true);
            }
        }
        it.define_plain_macros();
        it
    }

    /// The plain.tex definitions a formula needs, as TeX source: they are
    /// macros in plain.tex, and a format file is what normally supplies them.
    /// Running the file is the only definition of them this engine has.
    const PLAIN_MACROS: &'static str = include_str!("../plain.tex");

    /// Run [`Self::PLAIN_MACROS`] as a document of its own, leaving the run
    /// state as it was.
    fn define_plain_macros(&mut self) {
        let stop = self.stop.take();
        let tokens = self.tokens.len();
        self.ex.push_source(Box::new(BytesSource::new(
            "<plain.tex>",
            Self::PLAIN_MACROS.as_bytes().to_vec(),
        )));
        let _ = self.run();
        self.stop = stop;
        self.tokens.truncate(tokens);
    }

    pub fn push_source(&mut self, source: Box<dyn Source>) {
        if self.main_input.is_none() {
            self.main_input = Some(source.name().to_string());
        }
        self.ex.push_source(source);
    }

    /// Give `\font` a place to read metric files.
    pub fn set_font_source(&mut self, source: Box<dyn FontSource>) {
        self.font_source = Some(source);
    }

    /// Give `\input` a place to read its files.
    pub fn set_file_source(&mut self, source: Box<dyn FileSource>) {
        self.ex.set_file_source(source);
    }

    /// Give `\directlua` an interpreter.
    ///
    /// The name is a primitive only in this personality, so giving a source
    /// is also what defines it: without one, `\ifx\directlua\undefined`
    /// is true and a format takes its pdfTeX path, as it must.
    pub fn set_lua_source(&mut self, source: Box<dyn LuaSource>) {
        self.ex.set_lua_source(source);
    }

    /// The name `\jobname` reports.  TeX takes it from the first file it
    /// opens, or from `-jobname`, and falls back to `texput`
    /// (tex.web:10319).
    pub fn set_jobname(&mut self, name: &str) {
        self.ex.set_jobname(name);
    }

    /// Where `\openout` writes: the host's file system, or a test's map.
    pub fn set_file_sink(&mut self, sink: Box<dyn FileSink>) {
        self.sink = Some(sink);
    }

    #[must_use]
    pub fn expander(&self) -> &Expander {
        &self.ex
    }

    /// Map lines loaded by `\pdfmapfile`/`\pdfmapline` during the run.
    #[must_use]
    pub fn pdf_map_lines(&self) -> &[String] {
        &self.ex.eqtb().pdf().map_lines
    }

    /// Which engine this run is, as chosen when it was built.
    #[must_use]
    pub fn personality(&self) -> Personality {
        self.ex.lexer().personality()
    }

    /// The names the run has interned, so a caller holding a `Cs` can print
    /// it: `Stop::Unsupported` hands one back.
    #[must_use]
    pub fn interner(&self) -> &prelum_input::Interner {
        self.ex.lexer().interner()
    }

    pub fn expander_mut(&mut self) -> &mut Expander {
        &mut self.ex
    }

    /// Keep every non-primitive token the loop reads, for tests and tools.
    /// Off by default: a normal document reads millions of tokens and only
    /// a few callers ever ask for the list.
    pub fn capture_tokens(&mut self) {
        self.capture_tokens = true;
    }

    /// The non-primitive tokens the loop has read, in order.
    #[must_use]
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// The mode the innermost list is being built in.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.levels.last().expect("there is always a level").mode
    }

    /// The innermost open list: the page, unless a box is still open.
    #[must_use]
    pub fn list(&self) -> &[Node] {
        &self.levels.last().expect("there is always a level").list
    }

    /// How many boxes are open.
    #[must_use]
    pub fn box_depth(&self) -> usize {
        self.levels.len() - 1
    }

    /// The hyphenation tables `\patterns` and `\hyphenation` fill.
    #[must_use]
    pub fn hyphenation_mut(&mut self) -> &mut Hyphenation {
        &mut self.hyphen
    }

    pub fn hyphenation(&self) -> &Hyphenation {
        &self.hyphen
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diags
    }

    /// The ordered `!` lines of the run, for comparing a transcript with
    /// TeX's log.  TeX's `error()` appends a "." to every one of them, which
    /// these bare messages omit.
    pub fn complaints(&self) -> &[String] {
        &self.complaints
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
        self.column = 0;
        self.term_column = 0;
        std::mem::take(&mut self.transcript)
    }

    #[must_use]
    pub fn stop(&self) -> Option<Stop> {
        self.stop
    }

    /// The pages the page builder has fired, oldest first.  Until \output
    /// exists this is where a shipped page goes instead of \box255.
    #[must_use]
    pub fn pages(&self) -> &[Node] {
        &self.pages
    }

    /// The ten counters each shipped page recorded, in step with `pages`.
    #[must_use]
    pub fn page_counts(&self) -> &[[i32; 10]] {
        &self.page_counts
    }

    /// Conditionals opened and not yet closed.
    #[must_use]
    pub fn conditional_depth(&self) -> usize {
        self.ex.conditional_depth()
    }

    /// Append any nodes a Lua chunk wrote with `node.write`.
    fn absorb_lua_node_writes(&mut self) {
        let nodes = self.ex.take_lua_write_nodes();
        for node in nodes {
            self.push_node(node);
        }
    }

    /// Run until the input ends or an unimplemented control sequence appears.
    pub fn run(&mut self) -> Stop {
        // `main_control` opens with `if every_job<>null then
        // begin_token_list(every_job,every_job_text)` (tex.web:20041), so the
        // list is read before the document is.  It is pushed on top of the
        // input already waiting, which is exactly where TeX puts it.
        if !self.started {
            self.started = true;
            let tokens = self.ex.eqtb().toks_par(ToksPar::EveryJob).to_vec();
            self.ex
                .push_tokens_as(tokens, crate::expand::TokenListKind::EveryJob);
        }
        // `PRELUM_TIMING` splits a run's time between expanding, executing
        // and the rest -- the first thing a profile would say, and the only
        // one available when `perf` cannot open an event.
        let timing = crate::expand::timing_enabled();
        let mut spent = std::time::Duration::ZERO;
        let mut steps = 0u64;
        let mut mark = timing.then(std::time::Instant::now);
        loop {
            let token = if let Some((token, _span)) = self.pending_token.take() {
                Some(token)
            } else {
                self.ex.next_expanded()
            };
            if let Some(since) = &mut mark {
                spent += since.elapsed();
                *since = std::time::Instant::now();
                steps += 1;
            }
            let Some(token) = token else {
                self.absorb();
                self.absorb_lua_node_writes();
                // A scan that ran out of expansion budget gave up half way
                // through its input; TeX's overflow is fatal too
                // (tex.web:1183).  A token stack past `mem_max` ends the
                // input the same way, and says so: the alternative is a
                // document that grows until the host's memory runs out.
                let overflow = self.ex.lexer().overflowed();
                if overflow {
                    self.diag(DiagnosticKind::CapacityExceeded);
                }
                let stop = if overflow || self.ex.hit_expansion_limit() {
                    Stop::Fatal
                } else if matches!(
                    self.ex.eqtb().interaction(),
                    Interaction::Batch | Interaction::Nonstop
                ) {
                    let entries = self
                        .main_input
                        .clone()
                        .map(|name| fatal_input_context(&name));
                    self.fatal_error(
                        "*** (job aborted, no legal \\end found)",
                        entries,
                    );
                    Stop::Fatal
                } else {
                    Stop::EndOfInput
                };
                self.stop = Some(stop);
                if stop == Stop::EndOfInput {
                    self.trace_open_files_at_end();
                }
                self.close_streams();
                if timing {
                    let (save, groups) = self.ex.depths();
                            let (assigns, scanned) = self.ex.save_work();
                            eprintln!(
                                "prelum: {steps} steps, {spent:?} expanding, save {save}, \
                                 groups {groups}, assigns {assigns}, scanned {scanned}"
                            );
                }
                return stop;
            };
            self.absorb();
            self.absorb_lua_node_writes();
            if let Some(since) = &mut mark {
                *since = std::time::Instant::now();
            }
            // `if tracing_commands>0 then show_cur_cmd_chr` at `big_switch`
            // (tex.web:20074): the line names the command that is about to
            // run, with the mode prefix when the mode has changed.
            self.trace_command(&token);
            // A tab mark, `\span` or `\cr` at `align_state` zero is consumed
            // by the alignment before it can be executed (tex.web:15460).
            if self.align_intercept(&token) {
                self.absorb();
                continue;
            }
            match token {
                Token::Cs(cs) => {
                    // `\end` and `\dump` eject what is left on the page
                    // before they end the run (tex.web:20486).
                    if self.eject_for_end(cs) {
                        self.absorb();
                        continue;
                    }
                    if !self.execute(cs) {
                        self.absorb();
                        self.stop = Some(Stop::Unsupported(cs));
                        return Stop::Unsupported(cs);
                    }
                    self.absorb();
                    // `\dump` ends the run from inside a command, the way
                    // `stop` does in main_control (tex.web:20465).
                    if let Some(stop) = self.stop {
                        // `\end` and `\dump` close the write streams; an
                        // unimplemented command leaves them open.
                        if matches!(stop, Stop::EndOfInput | Stop::Dumped) {
                            if stop == Stop::EndOfInput {
                                self.trace_open_files_at_end();
                            }
                            self.close_streams();
                        }
                        if timing {
                            let (save, groups) = self.ex.depths();
                            let (assigns, scanned) = self.ex.save_work();
                            eprintln!(
                                "prelum: {steps} steps, {spent:?} expanding, save {save}, \
                                 groups {groups}, assigns {assigns}, scanned {scanned}"
                            );
                        }
                        return stop;
                    }
                }
                // A group is a *catcode*, not a character: \catcode`a=1
                // makes a begin-group token out of a.
                other => {
                    self.execute_token(other);
                    self.trace_files();
                }
            }
        }
    }

    /// `its_all_over` (tex.web:20486): the `\end` or `\dump` that ends the
    /// run waits until the page and the current list are empty and the last
    /// output was not a dead cycle.
    ///
    /// When something is left, TeX appends `\hbox to \hsize{}`, `\vfill`
    /// and `\penalty-1073741824` to the current list, builds the page, and
    /// puts the command back on the input so that it tries again.  This is
    /// what ships the last page of a document that never says `\eject`.
    ///
    /// The penalty is `-@'10000000000`, not `-10000`: LaTeX's output routine
    /// treats anything below `-\@MM` as "hold this page", which is how a
    /// document that ends with nothing on the page produces no page at all.
    ///
    /// The return value says whether the command was deferred, in which case
    /// the caller must not execute it.
    fn eject_for_end(&mut self, cs: Cs) -> bool {
        if !matches!(
            self.ex.eqtb().get(cs),
            Meaning::Primitive(Primitive::End | Primitive::Dump)
        ) {
            return false;
        }
        // Only the outermost vertical list is the page.  An `\end` inside an
        // open group or box has no page to eject, so it ends the run there
        // rather than appending to a list that can never fire.
        if self.levels.len() != 1 {
            return false;
        }
        // The outermost list is the page in TeX, but this engine leaves nodes
        // appended to it on the contribution list until `build_page` runs.
        // A whatsit alone (`\write-1{...}`) is page content even though no
        // box has been measured, so it must still be ejected and shipped.
        let all_over = self.levels[0].list.is_empty()
            && self.pending_contrib.is_empty()
            && self.ex.eqtb().int_par(IntPar::DeadCycles) == 0;
        if all_over {
            return false;
        }
        self.ex.push_back((Token::Cs(cs), SourceSpan::SYNTHETIC));
        // `\hbox to \hsize{}`: an empty line that fills the measure, so
        // that the \vfill has something to push against.
        let hsize = self.ex.eqtb().dimen_par(DimenPar::HSize);
        let empty = Node::HList(HList::packed(Vec::new(), Target::To(hsize)));
        self.push_node(empty);
        // `\vfill`: 0pt plus 1fill, which is one point of stretch at the
        // second order of infinity (tex.web:20596).
        self.push_node(Node::glue(BoxGlue {
            width: 0,
            stretch: 65_536,
            shrink: 0,
            stretch_order: Order::Fill,
            shrink_order: Order::Normal,
            name: None,
        }));
        self.push_node(Node::penalty(END_PENALTY));
        // The end-of-run eject builds the page it just contributed
        // (tex.web:20497).
        self.build_page();
        true
    }

    /// `do_assignments` (tex.web:23370): perform the assignments at the head
    /// of the input and leave the first non-assignment token there.
    ///
    /// `\halign` in a display ends before the assignments that follow it
    /// (`\endeqnarray` does `\egroup\global\advance...$$`), and TeX's
    /// `fin_align` runs them before it looks for the `$$` (tex.web:22622).
    fn do_assignments(&mut self) {
        loop {
            // `@<Get the next non-blank non-relax non-call
            // non-assignment token@>` (tex.web:23484): the blanks around an
            // assignment are not part of it.
            let Some((token, span)) = self.ex.next_expanded_nonspace() else {
                return;
            };
            // `@<Get the next non-blank non-relax non-call token@>`
            // (tex.web:8208): TeX's loop also eats `\relax` tokens, which is
            // how the `\protect` of a LaTeX robust command (defined as
            // `\relax` while typesetting) disappears before `\accent` looks
            // at the character it accents.
            if let Token::Cs(cs) = token {
                if matches!(self.ex.eqtb().get(cs), Meaning::Relax) {
                    continue;
                }
            }
            let assignment = match token {
                Token::Cs(cs) => {
                    self.is_assignment(cs)
                        || matches!(
                            self.ex.eqtb().get(cs),
                            Meaning::Primitive(
                                Primitive::Global | Primitive::Long | Primitive::Outer
                            )
                        )
                }
                _ => false,
            };
            if assignment {
                let Token::Cs(cs) = token else {
                    unreachable!("only a control sequence is an assignment");
                };
                let allowed = std::mem::replace(&mut self.set_box_allowed, false);
                self.execute(cs);
                self.set_box_allowed = allowed;
            } else {
                self.ex.push_back((token, span));
                return;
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
        let meaning = self
            .ex
            .take_primitive_override()
            .unwrap_or_else(|| self.ex.eqtb().get(cs));
        let assignment = Self::is_assignment_meaning(meaning);
        let saved_command = self.command_cs.replace(cs);
        let ok = self.dispatch(cs, meaning);
        self.command_cs = saved_command;
        if assignment && ok {
            self.run_after_assignment();
        }
        ok
    }

    /// Whether this control sequence performs an assignment when executed.
    /// Prefix commands are not assignments: `\global` only sets a flag.
    fn is_assignment(&self, cs: Cs) -> bool {
        Self::is_assignment_meaning(self.ex.eqtb().get(cs))
    }

    fn is_assignment_meaning(meaning: Meaning) -> bool {
        match meaning {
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
                    | Primitive::Spacefactor
                    | Primitive::Endlinechar
                    | Primitive::Def
                    | Primitive::Gdef
                    | Primitive::Edef
                    | Primitive::Xdef
                    | Primitive::Let
                    | Primitive::Glet
                    | Primitive::Futurelet
                    | Primitive::Count
                    | Primitive::Attribute
                    | Primitive::Dimen
                    | Primitive::Countdef
                    | Primitive::Attributedef
                    | Primitive::Dimendef
                    | Primitive::Chardef
                    | Primitive::Mathchardef
                    | Primitive::XeTeXmathCode
                    | Primitive::XeTeXmathCodeNum
                    | Primitive::XeTeXmathCharDef
                    | Primitive::XeTeXmathCharNumDef
                    | Primitive::XeTeXdelCode
                    | Primitive::XeTeXdelCodeNum
                    | Primitive::XeTeXinterCharToks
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
                    | Primitive::Setbox
                    | Primitive::Wd
                    | Primitive::Ht
                    | Primitive::Dp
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

    fn dispatch(&mut self, cs: Cs, meaning: Meaning) -> bool {
        // Inside a formula a control sequence is a math character or a
        // style command; anything else is a command as usual.
        if self.math().is_some() {
            if self.math_primitive(cs) {
                return true;
            }
            if self.math_list_primitive(cs) {
                return true;
            }
            if let Some(item) = self.math_command(cs) {
                self.math_push(item);
                return true;
            }
            // A name with no meaning is TeX's "Undefined control sequence",
            // a complaint and a skip rather than a stop (tex.web:22915).
            if matches!(self.ex.eqtb().get(cs), Meaning::Undefined) {
                let name = self.control_sequence_name(cs);
                self.diag(DiagnosticKind::UndefinedControlSequence { name });
                return true;
            }
        }
        // `\immediate` applies to the command that follows it, and only to
        // that one (tex.web:24600).
        let immediate = std::mem::take(&mut self.immediate);
        // A meaning set by \let, \countdef or \font takes precedence over a
        // primitive of the same name: \let\count=\relax has to silence it.
        match meaning {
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
            // A character made by \chardef appends itself to the current list
            // in horizontal mode, as a character token would.
            Meaning::Char(n) => {
                if self.mode().is_horizontal() {
                    self.append_char(n);
                } else {
                    // In vertical mode the character starts a paragraph.
                    // TeX backs the character token up first, so \everypar
                    // is expanded before the character joins the line
                    // (tex.web:21104); a \chardef character has catcode 12.
                    self.ex.push_back((
                        Token::Char(n, Catcode::Other),
                        SourceSpan::SYNTHETIC,
                    ));
                    self.new_graf(true);
                }
                true
            }
            // A character copied by \let behaves as the character token did.
            Meaning::CharToken { ch, cat } => {
                self.execute_token(Token::Char(ch, cat));
                true
            }
            // A math character needs a math list, which does not exist yet.
            Meaning::MathChar(_) | Meaning::UMathChar(_) => true,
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
            // The exception is a last_item like \\badness: it is a value,
            // not a place, so using it as a command is forbidden in every
            // mode and reads nothing (tex.web:20430).
            Meaning::IntPar(p) => {
                if p.is_last_item() {
                    // \\badness is the only one (see IntPar).
                    self.cant_use_last_item("badness");
                } else {
                    self.do_int_par_assign(p);
                }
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
            Meaning::Primitive(p) => self.primitive(p, immediate, cs),
            // A macro arrives here only through `\noexpand`, which hands the
            // call to the main loop unexpanded (tex.web:7510).  Everything
            // else is performed by the expander.
            Meaning::Macro(id) => {
                self.ex.call_macro(id);
                true
            }
            // A Lua function bound by token.set_lua executes as a command;
            // the expandable form is handled by the expander first.
            Meaning::LuaCall { id, .. } => {
                if id <= 0 {
                    self.diag(DiagnosticKind::LuaError {
                        message: "luacall: invalid number".to_string(),
                    });
                } else {
                    self.ex.run_lua_function(id, false);
                }
                true
            }
            // An undefined name is TeX's "Undefined control sequence": a
            // complaint and a skip, not a stop (tex.web:22915).  The engine
            // used to stop here to make the frontier visible; every primitive
            // is implemented now, so the only names that reach this arm are
            // the undefined ones, which TeX recovers from.
            Meaning::Undefined => {
                let name = self.control_sequence_name(cs);
                self.diag(DiagnosticKind::UndefinedControlSequence { name });
                true
            }
        }
    }

    /// The spelling of a XeTeX last_item, for the message TeX prints when one
    /// is used as a command.  Primitive::name is bytes; this is the same table
    /// as a static str, which the diagnostic type wants.
    fn xetex_last_item_name(p: Primitive) -> &'static str {
        match p {
            Primitive::XeTeXcountGlyphs => "XeTeXcountglyphs",
            Primitive::XeTeXcountVariations => "XeTeXcountvariations",
            Primitive::XeTeXvariation => "XeTeXvariation",
            Primitive::XeTeXfindVariationByName => "XeTeXfindvariationbyname",
            Primitive::XeTeXvariationMin => "XeTeXvariationmin",
            Primitive::XeTeXvariationMax => "XeTeXvariationmax",
            Primitive::XeTeXvariationDefault => "XeTeXvariationdefault",
            Primitive::XeTeXcountFeatures => "XeTeXcountfeatures",
            Primitive::XeTeXfeatureCode => "XeTeXfeaturecode",
            Primitive::XeTeXfindFeatureByName => "XeTeXfindfeaturebyname",
            Primitive::XeTeXisExclusiveFeature => "XeTeXisexclusivefeature",
            Primitive::XeTeXcountSelectors => "XeTeXcountselectors",
            Primitive::XeTeXselectorCode => "XeTeXselectorcode",
            Primitive::XeTeXfindSelectorByName => "XeTeXfindselectorbyname",
            Primitive::XeTeXisDefaultSelector => "XeTeXisdefaultselector",
            Primitive::XeTeXOTcountScripts => "XeTeXOTcountscripts",
            Primitive::XeTeXOTcountLanguages => "XeTeXOTcountlanguages",
            Primitive::XeTeXOTcountFeatures => "XeTeXOTcountfeatures",
            Primitive::XeTeXOTscriptTag => "XeTeXOTscripttag",
            Primitive::XeTeXOTlanguageTag => "XeTeXOTlanguagetag",
            Primitive::XeTeXOTfeatureTag => "XeTeXOTfeaturetag",
            Primitive::XeTeXcharGlyph => "XeTeXcharglyph",
            Primitive::XeTeXglyphIndex => "XeTeXglyphindex",
            Primitive::XeTeXglyphBounds => "XeTeXglyphbounds",
            Primitive::XeTeXfontType => "XeTeXfonttype",
            Primitive::XeTeXfirstFontChar => "XeTeXfirstfontchar",
            Primitive::XeTeXlastFontChar => "XeTeXlastfontchar",
            Primitive::XeTeXpdfPageCount => "XeTeXpdfpagecount",
            _ => "XeTeX",
        }
    }

    fn primitive(&mut self, p: Primitive, immediate: bool, cs: Cs) -> bool {
        // A \leaders must be followed by the glue that says how much room
        // there is to fill, in the mode that glue belongs to
        // (tex.web:20922): \hskip in horizontal/math modes, \vskip in the
        // two vertical ones.  Anything else, including a \vskip inside an
        // \hbox, drops the pattern that was just scanned and leaves the
        // command for the mode's normal recovery.
        if self.pending_leader.is_some() {
            let vertical = self.mode().is_vertical();
            let proper = match p {
                Primitive::Hskip
                | Primitive::Hfil
                | Primitive::Hfill
                | Primitive::Hss
                | Primitive::Hfilneg => !vertical,
                Primitive::Vskip
                | Primitive::Vfil
                | Primitive::Vfill
                | Primitive::Vss
                | Primitive::Vfilneg => vertical,
                _ => false,
            };
            if !proper {
                self.diag(DiagnosticKind::LeadersNeedGlue);
                self.pending_leader = None;
            }
        }
        // `mmode+un_vbox`, `mmode+vskip`, `mmode+hrule`, `mmode+valign`
        // (tex.web:20407): TeX's `main_control` treats a forbidden command
        // in math mode like a math-only command outside it: insert `$`,
        // report, and read the command again after the formula.
        if self.math().is_some()
            && matches!(
                p,
                Primitive::Unvbox
                    | Primitive::Unvcopy
                    | Primitive::Pagediscards
                    | Primitive::Splitdiscards
                    | Primitive::Vskip
                    | Primitive::Vfil
                    | Primitive::Vfill
                    | Primitive::Vss
                    | Primitive::Vfilneg
                    | Primitive::Hrule
                    | Primitive::Valign
            )
        {
            let span = self.ex.lexer().span();
            self.insert_dollar_sign(Token::Cs(cs), span);
            return true;
        }
        match p {
            Primitive::Primitive | Primitive::Pdfprimitive => {
                self.ex.install_primitive_meaning();
            }
            Primitive::Leftmarginkern => {
                self.ex.margin_kern(prelum_par::MarginSide::Left);
            }
            Primitive::Rightmarginkern => {
                self.ex.margin_kern(prelum_par::MarginSide::Right);
            }
            Primitive::Count => self.do_count(),
            Primitive::Attribute => self.do_attribute(),
            Primitive::Dimen => self.do_dimen(),
            Primitive::Countdef => self.do_countdef(),
            Primitive::Attributedef => self.do_attributedef(),
            Primitive::Dimendef => self.do_dimendef(),
            Primitive::Chardef => self.do_chardef(),
            Primitive::Mathchardef => self.do_mathchardef(),
            Primitive::XeTeXmathCode => self.do_umathcode(false),
            Primitive::XeTeXmathCodeNum => self.do_umathcode(true),
            Primitive::XeTeXmathCharDef => self.do_umathchardef(false),
            Primitive::XeTeXmathCharNumDef => self.do_umathchardef(true),
            Primitive::XeTeXdelCode => self.do_udelcode(false),
            Primitive::XeTeXdelCodeNum => self.do_udelcode(true),
            Primitive::XeTeXinterCharToks => self.do_inter_char_toks(),
            // Outside a formula \Udelimiter reads its three numbers and
            // drops them, as \delimiter does (tex.web:23036).
            Primitive::XeTeXdelimiter => {
                let _ = self.scan_math_class();
                let _ = self.scan_math_fam();
                let _ = self.scan_usv();
            }
            // XeTeX's extended math commands are `non_math` cases
            // (xetex.web:24952-24957): outside a formula a `$` is inserted
            // and the command is read again in math mode.
            Primitive::XeTeXmathChar
            | Primitive::XeTeXmathCharNum
            | Primitive::XeTeXmathAccent
            | Primitive::XeTeXradical => {
                let span = self.ex.lexer().span();
                self.insert_dollar_sign(Token::Cs(cs), span);
            }
            // `\radical<24-bit code>` starts a radical atom in math mode
            // (tex.web:23036).  There is no math list to put it in yet, so
            // the code is scanned and dropped, the way a math character is
            // (see `Meaning::MathChar` above).  The primitive has to exist
            // regardless: `\DeclareMathRadical` copies its meaning.
            Primitive::Radical => {
                let _ = self.ex.scan_int();
            }
            // `\mathchar<15-bit code>` (tex.web:5702) is a character too, and
            // outside a formula there is no list to put it in.
            Primitive::Mathchar => {
                let _ = self.ex.scan_int();
            }
            // Math units mean nothing outside a formula, so the space is
            // scanned and dropped, as `\radical`'s code is.
            Primitive::Mkern => {
                let _ = self.ex.scan_mu_dimen();
            }
            Primitive::Mskip => {
                let _ = self.ex.scan_glue_mu();
            }
            // The math commands are handled by `math_primitive` before this
            // match; outside a formula they are misplaced and do nothing.
            // `\eqno` and `\leqno` exist in a display only: outside a formula
            // `you_cant` names the mode in force (tex.web:21730).
            Primitive::EqNo | Primitive::LeqNo => {
                let command = if matches!(p, Primitive::LeqNo) {
                    "leqno"
                } else {
                    "eqno"
                };
                self.diag(DiagnosticKind::CantUseInMode {
                    command,
                    mode: self.mode(),
                });
            }
            // `non_math(left_right)` (tex.web:20403): \left, \right and
            // e-TeX's \middle may only appear in a formula.  Outside one
            // TeX inserts `$` and reads the command again inside it.
            Primitive::Left | Primitive::Right | Primitive::Middle => {
                let span = self.ex.lexer().span();
                self.insert_dollar_sign(Token::Cs(cs), span);
            }
            // `non_math(math_style_cmd, insert_dollar_sign)` (luatex
            // maincontrol.c:813): a style command outside a formula opens
            // one and is read again inside it.
            Primitive::DisplayStyle
            | Primitive::TextStyle
            | Primitive::ScriptStyle
            | Primitive::ScriptScriptStyle
            | Primitive::CrampedDisplayStyle
            | Primitive::CrampedTextStyle
            | Primitive::CrampedScriptStyle
            | Primitive::CrampedScriptScriptStyle => {
                let span = self.ex.lexer().span();
                self.insert_dollar_sign(Token::Cs(cs), span);
            }
            Primitive::Over
            | Primitive::Atop
            | Primitive::Above
            | Primitive::OverWithDelims
            | Primitive::AtopWithDelims
            | Primitive::AboveWithDelims
            | Primitive::Delimiter
            | Primitive::Limits
            | Primitive::NoLimits
            | Primitive::DisplayLimits
            | Primitive::MathOrd
            | Primitive::MathOp
            | Primitive::MathBin
            | Primitive::MathRel
            | Primitive::MathOpen
            | Primitive::MathClose
            | Primitive::MathPunct
            | Primitive::MathInner
            | Primitive::Nonscript
            | Primitive::Overline
            | Primitive::Underline
            | Primitive::Mathaccent
            | Primitive::Mathchoice => {}
            Primitive::Toks => self.do_toks(),
            Primitive::Toksdef => self.do_toksdef(),
            Primitive::Letcharcode => self.ex.let_charcode(),
            Primitive::Toksapp
            | Primitive::Etoksapp
            | Primitive::Tokspre
            | Primitive::Etokspre
            | Primitive::Gtoksapp
            | Primitive::Xtoksapp
            | Primitive::Gtokspre
            | Primitive::Xtokspre => {
                let how = match p {
                    Primitive::Toksapp => 0,
                    Primitive::Etoksapp => 1,
                    Primitive::Tokspre => 2,
                    Primitive::Etokspre => 3,
                    Primitive::Gtoksapp => 4,
                    Primitive::Xtoksapp => 5,
                    Primitive::Gtokspre => 6,
                    Primitive::Xtokspre => 7,
                    _ => unreachable!("matched the combine-toks family"),
                };
                self.do_combine_tokens(how);
            }
            Primitive::Skip => self.do_skip(),
            Primitive::Skipdef => self.do_skipdef(),
            Primitive::Muskip => self.do_muskip(),
            Primitive::Muskipdef => self.do_muskipdef(),
            Primitive::Advance => self.do_register_command(RegOp::Advance),
            Primitive::Multiply => self.do_register_command(RegOp::Multiply),
            Primitive::Divide => self.do_register_command(RegOp::Divide),
            Primitive::Fontdimen => self.do_fontdimen(),
            Primitive::Font => self.do_font(),
            Primitive::Letterspacefont => self.do_letterspacefont(),
            Primitive::Copyfont | Primitive::Pdfcopyfont => self.do_copy_font(),
            Primitive::Textfont => self.do_math_font(MathSize::Text),
            Primitive::Scriptfont => self.do_math_font(MathSize::Script),
            Primitive::Scriptscriptfont => self.do_math_font(MathSize::ScriptScript),
            Primitive::Errorstopmode => self.do_interaction(Interaction::ErrorStop),
            Primitive::Scrollmode => self.do_interaction(Interaction::Scroll),
            Primitive::Nonstopmode => self.do_interaction(Interaction::Nonstop),
            Primitive::Batchmode => self.do_interaction(Interaction::Batch),
            Primitive::Interactionmode => self.do_interaction_mode(),
            // `\pdfshellescape` is a `last_item` (pdftex.web:9889): it is a
            // value, not a place, so using it as a command is an error and
            // reads nothing.
            Primitive::Pdfshellescape => self.cant_use_last_item("pdfshellescape"),
            Primitive::Shellescape => self.cant_use_last_item("shellescape"),
            // `\pdflastxpos` and `\pdflastypos` are `last_item`s too: the
            // position the last shipped page recorded.
            Primitive::Pdflastxpos | Primitive::LastXPos => {
                self.cant_use_last_item("pdflastxpos")
            }
            Primitive::Pdflastypos | Primitive::LastYPos => {
                self.cant_use_last_item("pdflastypos")
            }
            Primitive::Pdfsavepos | Primitive::SavePos => self.do_save_pos(),
            Primitive::Pdfsave => self.do_pdf_save(),
            Primitive::Pdfrestore => self.do_pdf_restore(),
            Primitive::Pdfsetmatrix => self.do_pdf_setmatrix(),
            Primitive::Pdfliteral => self.do_pdf_literal(),
            Primitive::Pdfcolorstack => self.do_pdf_colorstack(),
            Primitive::Pdfdest => self.do_pdf_dest(),
            Primitive::Pdfstartlink => self.do_pdf_startlink(),
            Primitive::Pdfendlink => self.do_pdf_endlink(),
            Primitive::Pdfannot => self.do_pdf_annot(),
            Primitive::Pdfoutline => self.do_pdf_outline(),
            Primitive::Pdfcatalog => self.do_pdf_catalog(),
            Primitive::Pdfinfo => self.do_pdf_info(),
            Primitive::Pdfnames => self.do_pdf_names(),
            Primitive::Pdftrailer => self.do_pdf_trailer(),
            Primitive::Pdffontattr => self.do_pdf_font_attr(),
            Primitive::Pdfincludechars => self.do_pdf_include_chars(),
            Primitive::Pdfglyphtounicode => self.do_pdf_glyph_to_unicode(),
            Primitive::Pdfnobuiltintounicode => self.do_pdf_no_builtin_tounicode(),
            Primitive::Pdfspacefont => self.do_pdf_space_font(),
            Primitive::Pdfinterwordspaceon => {
                self.do_pdf_extension_marker(PdfExtension::InterwordSpaceOn)
            }
            Primitive::Pdfinterwordspaceoff => {
                self.do_pdf_extension_marker(PdfExtension::InterwordSpaceOff)
            }
            Primitive::Pdffakespace => self.do_pdf_extension_marker(PdfExtension::FakeSpace),
            Primitive::Pdfrunninglinkoff => {
                self.do_pdf_extension_marker(PdfExtension::RunningLinkOff)
            }
            Primitive::Pdfrunninglinkon => {
                self.do_pdf_extension_marker(PdfExtension::RunningLinkOn)
            }
            Primitive::Pdfsnaprefpoint => {
                self.do_pdf_extension_marker(PdfExtension::SnapRefPoint)
            }
            Primitive::Pdfsnapycomp => self.do_pdf_snapy_comp(),
            Primitive::Pdfsnapy => self.do_pdf_snapy(),
            Primitive::Pdfendthread => self.do_pdf_extension_marker(PdfExtension::EndThread),
            Primitive::Pdfxform => self.do_pdf_xform(),
            Primitive::Pdfrefxform => self.do_pdf_refxform(),
            Primitive::Pdfrefobj => self.do_pdf_refobj(),
            Primitive::Pdfthread => self.do_pdf_thread(false),
            Primitive::Pdfstartthread => self.do_pdf_thread(true),
            Primitive::Pdfmapfile => self.do_pdf_map(false),
            Primitive::Pdfmapline => self.do_pdf_map(true),
            Primitive::Pdfobj => self.do_pdf_obj(),
            Primitive::Pdftrailerid => self.do_pdf_trailer_id(),
            Primitive::Pdfximage | Primitive::Saveimageresource => self.do_pdf_ximage(),
            Primitive::Pdfrefximage | Primitive::Useimageresource => self.do_pdf_refximage(),
            Primitive::Luadef => self.do_luadef(),
            Primitive::Luafunctioncall => self.do_lua_function_call(false),
            Primitive::Luabytecodecall => self.do_lua_function_call(true),
            Primitive::Latelua => self.do_late_lua(),
            Primitive::Lateluafunction => self.do_late_lua_function(),
            Primitive::Leftghost => self.do_char_ghost(cs, true),
            Primitive::Rightghost => self.do_char_ghost(cs, false),
            Primitive::Localleftbox => self.do_local_box(false),
            Primitive::Localrightbox => self.do_local_box(true),
            Primitive::Dviextension => self.do_dvi_extension(),
            Primitive::Pdfextension => self.do_pdf_extension(),
            Primitive::Saveboxresource => self.do_save_box_resource(),
            Primitive::Useboxresource => self.do_use_box_resource(),
            Primitive::Endlocalcontrol => self.do_end_local_control(),
            Primitive::Pdffontexpand | Primitive::ExpandGlyphsInFont => {
                self.do_pdf_font_expand()
            }
            Primitive::Pdfnoligatures => self.do_pdf_noligatures(),
            Primitive::IgnoreLigaturesInFont => self.do_ignore_ligatures(),
            Primitive::Pdflastobj => self.cant_use_last_item("pdflastobj"),
            Primitive::Pdflastxform => self.cant_use_last_item("pdflastxform"),
            Primitive::Pdflastximage => self.cant_use_last_item("pdflastximage"),
            Primitive::Pdflastximagepages => self.cant_use_last_item("pdflastximagepages"),
            Primitive::Lastsavedimageresourceindex => {
                self.cant_use_last_item("lastsavedimageresourceindex")
            }
            Primitive::Lastsavedimageresourcepages => {
                self.cant_use_last_item("lastsavedimageresourcepages")
            }
            Primitive::Lastsavedboxresourceindex => {
                self.cant_use_last_item("lastsavedboxresourceindex")
            }
            Primitive::Pdflastximagecolordepth => {
                self.cant_use_last_item("pdflastximagecolordepth")
            }
            Primitive::Pdflastannot => self.cant_use_last_item("pdflastannot"),
            Primitive::Pdflastlink => self.cant_use_last_item("pdflastlink"),
            Primitive::Pdfretval => self.cant_use_last_item("pdfretval"),
            Primitive::Pdfcolorstackinit => {}
            Primitive::Pdffontsize => {}
            Primitive::Lccode => self.do_code(Code::Lower),
            Primitive::Uccode => self.do_code(Code::Upper),
            Primitive::Sfcode => self.do_code(Code::SpaceFactor),
            Primitive::Spacefactor => self.do_spacefactor(),
            Primitive::Mathcode => self.do_code(Code::Math),
            Primitive::Delcode => self.do_code(Code::Delimiter),
            Primitive::Hyphenchar => self.do_font_int(FontInt::Hyphen),
            Primitive::Skewchar => self.do_font_int(FontInt::Skew),
            Primitive::Efcode => self.do_char_code(CharCodeKind::Ef),
            Primitive::Lpcode => self.do_char_code(CharCodeKind::Lp),
            Primitive::Rpcode => self.do_char_code(CharCodeKind::Rp),
            Primitive::Knaccode => self.do_char_code(CharCodeKind::Knac),
            Primitive::Knbccode => self.do_char_code(CharCodeKind::Knbc),
            Primitive::Knbscode => self.do_char_code(CharCodeKind::Knbs),
            Primitive::Shbscode => self.do_char_code(CharCodeKind::Shbs),
            Primitive::Stbscode => self.do_char_code(CharCodeKind::Stbs),
            Primitive::Tagcode => self.do_char_code(CharCodeKind::Tag),
            Primitive::Interlinepenalties => self.do_penalty_array(PenaltyArray::Interline),
            Primitive::Clubpenalties => self.do_penalty_array(PenaltyArray::Club),
            Primitive::Widowpenalties => self.do_penalty_array(PenaltyArray::Widow),
            Primitive::Displaywidowpenalties => {
                self.do_penalty_array(PenaltyArray::DisplayWidow);
            }
            Primitive::Catcode => self.do_catcode(),
            Primitive::Endlinechar => self.do_endlinechar(),
            Primitive::Def => self.ex.define(DefKind::Def),
            Primitive::Gdef => self.ex.define(DefKind::Gdef),
            Primitive::Edef => self.ex.define(DefKind::Edef),
            Primitive::Xdef => self.ex.define(DefKind::Xdef),
            Primitive::Let => self.ex.let_(),
            Primitive::Glet => self.ex.glet(),
            Primitive::Futurelet => self.ex.future_let(),
            Primitive::Global => self.ex.set_global(true),
            Primitive::Long => self.ex.set_long(true),
            Primitive::Outer => self.ex.set_outer(true),
            Primitive::Protected => self.ex.set_protected(true),
            Primitive::Begingroup => self.begin_semi_simple_group(),
            Primitive::Aftergroup => self.ex.after_group(),
            Primitive::Afterassignment => self.do_afterassignment(),
            Primitive::Endgroup => self.do_endgroup(),
            Primitive::Scantokens => self.ex.expand_scantokens(),
            Primitive::Scantextokens => self.ex.expand_scantextokens(),
            Primitive::Begincsname => self.ex.begin_csname(),
            Primitive::Csstring => self.ex.cs_string(),
            Primitive::Message => self.do_message(),
            Primitive::Errmessage => self.do_errmessage(),
            Primitive::Dump => self.do_dump(),
            Primitive::Partokenname => self.ex.scan_partoken_name(),
            Primitive::Show => self.do_show(),
            Primitive::Showbox => self.do_showbox(),
            Primitive::Showlists => self.do_showlists(),
            Primitive::Showthe => self.do_showthe(),
            Primitive::Showtokens => self.do_show_tokens(),
            Primitive::Pdfresettimer | Primitive::Resettimer => self.ex.reset_timer(),
            Primitive::Pdfsetrandomseed | Primitive::Setrandomseed => {
                let seed = self.ex.scan_int();
                self.ex.set_random_seed(seed);
            }
            Primitive::Showifs => {
                let lines = self.ex.if_stack_lines();
                if let Some(at) = self.show_stream_index() {
                    let mut out = String::from("\n\n\n");
                    out.push_str(&lines.join("\n"));
                    out.push_str("\n\n\n! OK\n");
                    self.push_show_stream(at, &out);
                } else {
                    for line in &lines {
                        self.write_line(line);
                    }
                    self.finish_show_with_ok();
                }
            }
            Primitive::Showgroups => {
                let lines = self.group_stack_lines();
                if let Some(at) = self.show_stream_index() {
                    let mut iter = lines.iter();
                    if lines.first().is_some_and(|line| line.is_empty()) {
                        iter.next();
                    }
                    let body: Vec<&str> = iter.map(String::as_str).collect();
                    let mut out = String::from("\n\n\n");
                    out.push_str(&body.join("\n"));
                    out.push_str("\n\n\n! OK\n");
                    self.push_show_stream(at, &out);
                } else {
                    for line in &lines {
                        self.write_line(line);
                    }
                    self.finish_show_with_ok();
                }
            }
            Primitive::Beginl => self.do_direction(DirKind::BeginL, cs),
            Primitive::Endl => self.do_direction(DirKind::EndL, cs),
            Primitive::Beginr => self.do_direction(DirKind::BeginR, cs),
            Primitive::Endr => self.do_direction(DirKind::EndR, cs),
            Primitive::Uppercase => self.ex.shift_case(true),
            Primitive::Lowercase => self.ex.shift_case(false),
            // The eight page quantities are read-only in \the but writable as
            // commands (alter_page_so_far, tex.web:23249).
            Primitive::Pagegoal
            | Primitive::Pagetotal
            | Primitive::Pagestretch
            | Primitive::Pagefilstretch
            | Primitive::Pagefillstretch
            | Primitive::Pagefilllstretch
            | Primitive::Pageshrink
            | Primitive::Pagedepth => self.do_page_dimen(p),
            // Lists and boxes.
            Primitive::Hbox => {
                self.make_box(BoxKind::Hbox, BoxTarget::append());
            }
            // `\vcenter<spec>{...}` (tex.web:22112): the body is vertical
            // material, and the box it makes is centered on the axis.
            // Deprecated native `\mbox`: plain.tex defines it as a macro and
            // that is what runs; this arm is only entered with the
            // `native-plain` feature on.
            Primitive::Mbox => {
                #[cfg(feature = "native-plain")]
                self.make_box(BoxKind::Hbox, BoxTarget::append());
            }
            Primitive::Vcenter => {
                self.make_box(
                    BoxKind::Vbox,
                    BoxTarget::Vcenter {
                        spec: Target::Natural,
                    },
                );
            }
            Primitive::Vbox => {
                self.make_box(BoxKind::Vbox, BoxTarget::append());
            }
            // \vsplit is a box command, so it is reached through scan_box
            // (as the right-hand side of \setbox, or as the whole command).
            Primitive::Vsplit => {
                if let Some(node) = self.do_vsplit() {
                    self.box_end(BoxTarget::append(), node);
                }
            }
            Primitive::Vtop => {
                self.make_box(BoxKind::Vtop, BoxTarget::append());
            }
            Primitive::Lastbox => self.last_box(BoxTarget::append()),
            Primitive::Setbox => self.do_setbox(),
            Primitive::Shipout => self.scan_box(BoxTarget::Ship {
                spec: Target::Natural,
            }),
            // The end of an output routine: the page builder resumes.
            Primitive::EndOutput => self.end_output_routine(),
            Primitive::Box => {
                self.insert_box(BoxTarget::append(), false);
            }
            Primitive::Unhbox => self.unbox(BoxKind::Hbox, false, cs),
            Primitive::Unhcopy => self.unbox(BoxKind::Hbox, true, cs),
            Primitive::Unvbox => self.unbox(BoxKind::Vbox, false, cs),
            Primitive::Unvcopy => self.unbox(BoxKind::Vbox, true, cs),
            Primitive::Pagediscards => self.unbox_discards(SavedDiscards::Page, cs),
            Primitive::Splitdiscards => self.unbox_discards(SavedDiscards::Split, cs),
            Primitive::Copy => {
                self.insert_box(BoxTarget::append(), true);
            }
            Primitive::Moveleft => self.do_shift("moveleft", -1, true),
            Primitive::Moveright => self.do_shift("moveright", 1, true),
            Primitive::Raise => self.do_shift("raise", -1, false),
            Primitive::Lower => self.do_shift("lower", 1, false),
            Primitive::Wd => self.do_box_dimen(BoxDim::Width),
            Primitive::Ht => self.do_box_dimen(BoxDim::Height),
            Primitive::Dp => self.do_box_dimen(BoxDim::Depth),
            Primitive::Hrule => self.append_rule(false, cs, false),
            Primitive::Nohrule => self.append_rule(false, cs, true),
            Primitive::Novrule => self.append_rule(true, cs, true),
            Primitive::Mathoption => {
                self.diag(DiagnosticKind::ObsoleteMathOption);
            }
            Primitive::Vrule => self.append_rule(true, cs, false),
            Primitive::Aligntab => {
                self.diag(DiagnosticKind::MisplacedAlignmentTab);
            }
            Primitive::Alignmark => {}
            Primitive::Mark => self.do_mark(),
            Primitive::Marks => self.do_marks(),
            Primitive::Clearmarks => self.do_clear_marks(),
            Primitive::SetFontId => self.do_set_font_id(),
            // The mark readers are expandable: `Expander::expand_one` inserts
            // their text, so the dispatch never sees them.  The arm exists so
            // the match is total, as with `\currentgrouptype`.
            Primitive::TopMarks
            | Primitive::FirstMarks
            | Primitive::BotMarks
            | Primitive::SplitFirstMarks
            | Primitive::SplitBotMarks => {}
            Primitive::Vadjust => self.do_vadjust(),
            Primitive::Discretionary => self.do_discretionary(cs),
            Primitive::ExplicitHyphen | Primitive::ExplicitDiscretionary => {
                self.do_explicit_hyphen(cs)
            }
            Primitive::AutomaticDiscretionary => self.do_automatic_discretionary(cs),
            Primitive::ExSpace => self.do_control_space(cs),
            Primitive::ItalicCorr => self.do_italic_correction(),
            Primitive::Parshape => self.do_par_shape(),
            // `\\currentgrouptype` is read as a value, not executed; the
            // arm here is unreachable and exists so that the match is total.
            Primitive::Currentgrouptype => {}
            Primitive::Ignorespaces => self.do_ignorespaces(),
            Primitive::Unkern => self.do_unkern(),
            Primitive::Unskip => self.do_unskip(),
            Primitive::Unpenalty => self.do_unpenalty(),
            Primitive::Lastkern => self.cant_use_last_item("lastkern"),
            Primitive::Fontcharwd => self.cant_use_last_item("fontcharwd"),
            Primitive::Fontcharht => self.cant_use_last_item("fontcharht"),
            Primitive::Fontchardp => self.cant_use_last_item("fontchardp"),
            Primitive::Fontcharic => self.cant_use_last_item("fontcharic"),
            Primitive::Lastskip => self.cant_use_last_item("lastskip"),
            Primitive::Lastpenalty => self.cant_use_last_item("lastpenalty"),
            Primitive::Lastnodetype => self.cant_use_last_item("lastnodetype"),
            Primitive::Gluestretch => self.cant_use_last_item("gluestretch"),
            Primitive::Glueshrink => self.cant_use_last_item("glueshrink"),
            Primitive::Gluestretchorder => self.cant_use_last_item("gluestretchorder"),
            Primitive::Glueshrinkorder => self.cant_use_last_item("glueshrinkorder"),
            Primitive::Mutoglue => self.cant_use_last_item("mutoglue"),
            Primitive::Gluetomu => self.cant_use_last_item("gluetomu"),
            Primitive::Special => self.do_special(),
            Primitive::Leaders => self.leader_ship(LeaderKind::Normal),
            Primitive::Cleaders => self.leader_ship(LeaderKind::Centered),
            Primitive::Xleaders => self.leader_ship(LeaderKind::Expanded),
            Primitive::Gleaders => self.leader_ship(LeaderKind::Global),
            Primitive::Hskip => self.append_skip(false, cs),
            Primitive::Hfil
            | Primitive::Hfill
            | Primitive::Hss
            | Primitive::Hfilneg
            | Primitive::Vfil
            | Primitive::Vfill
            | Primitive::Vss
            | Primitive::Vfilneg => self.append_infinite_glue(p, cs),
            Primitive::Vskip => {
                // `hmode+vskip` is `head_for_vmode` (tex.web:21160): in a
                // paragraph the command ends it first, and inside an \hbox
                // it cannot be used, so TeX inserts the `}` that closes the
                // current group and reads the command again.
                if self.mode() == Mode::RestrictedHorizontal {
                    let span = self.ex.lexer().span();
                    self.off_save(Token::Cs(cs), span);
                    self.pending_leader = None;
                    return true;
                }
                if self.mode() == Mode::Horizontal {
                    // `hmode+vskip` is `head_for_vmode` (tex.web:21160): TeX
                    // inserts the current `\par` token and reads the command
                    // again after the paragraph ends, so a redefined `\par`
                    // (LaTeX's list hook, which keeps `\parshape` alive in a
                    // group) runs first.
                    let span = self.ex.lexer().span();
                    self.ex.push_back((Token::Cs(cs), span));
                    let par = Token::Cs(self.ex.partoken());
                    self.ex.push_tokens_as(
                        vec![(par, SourceSpan::SYNTHETIC)],
                        crate::expand::TokenListKind::Inserted,
                    );
                    return true;
                }
                self.append_skip(true, cs);
            }
            Primitive::Kern => self.append_kern(),
            Primitive::Penalty => self.append_penalty(),
            // Alignments.  `\halign` needs vertical mode and `\valign`
            // horizontal mode (tex.web:21624); the other combinations are
            // misplaced and are ignored.
            Primitive::Halign => {
                // `mmode+halign` (tex.web:21625): only the `$` level itself
                // may hold a display alignment; any group opened inside the
                // display is closed first, and TeX says what it inserted.
                if self.math().is_some() {
                    if matches!(
                        self.groups.last(),
                        Some(Group::Math {
                            dest: math::MathDest::Formula
                        })
                    ) {
                        self.init_align(cs, true);
                    } else {
                        let span = self.ex.lexer().span();
                        self.off_save(Token::Cs(cs), span);
                    }
                } else if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
                    self.init_align(cs, true);
                } else if self.mode() == Mode::Horizontal {
                    // `hmode+halign` (tex.web:21172) ends the paragraph and
                    // reads the alignment again in vertical mode.
                    let span = self.ex.lexer().span();
                    let par = Token::Cs(self.ex.partoken());
                    self.ex.push_back_all(vec![(par, span), (Token::Cs(cs), span)]);
                    return true;
                } else if self.mode() == Mode::RestrictedHorizontal {
                    let span = self.ex.lexer().span();
                    self.off_save(Token::Cs(cs), span);
                    return true;
                }
            }
            Primitive::Setlanguage => self.do_int_par_assign(IntPar::Language),
            Primitive::Valign => {
                // `hmode+valign` (tex.web:21626) only: a formula is not
                // horizontal mode, whatever the engine's mode says.  In
                // vertical mode the token starts a paragraph and is read
                // again, as `\hskip` does (tex.web:21104), so the second
                // reading is the one that opens the alignment.
                if self.math().is_none() {
                    if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
                        let span = self.ex.lexer().span();
                        self.ex.push_back((Token::Cs(cs), span));
                        self.new_graf(true);
                        return true;
                    }
                    if self.mode().is_horizontal() {
                        self.init_align(cs, false);
                    }
                }
            }
            // These are intercepted by the scanner while an alignment is
            // open (tex.web:15460); when one reaches main_control it is
            // `align_error` (tex.web:21557).
            Primitive::Cr => {
                let span = self.ex.lexer().span();
                self.align_error(Token::Cs(cs), span);
            }
            Primitive::Crcr => {
                let span = self.ex.lexer().span();
                self.align_error(Token::Cs(cs), span);
            }
            Primitive::Span => {
                let span = self.ex.lexer().span();
                self.align_error(Token::Cs(cs), span);
            }
            Primitive::Omit => {
                self.diag(DiagnosticKind::MisplacedAlignCommand { command: "\\omit" });
            }
            Primitive::Noalign => {
                self.diag(DiagnosticKind::MisplacedAlignCommand {
                    command: "\\noalign",
                });
            }
            Primitive::EndTemplate => {}
            Primitive::Patterns => self.do_patterns(),
            Primitive::Hyphenation => self.do_hyphenation(),
            Primitive::Prehyphenchar
            | Primitive::Posthyphenchar
            | Primitive::Preexhyphenchar
            | Primitive::Postexhyphenchar
            | Primitive::Hyphenationmin
            | Primitive::Hjcode => self.do_hyphen_data(p),
            Primitive::Char => self.do_char(cs),
            Primitive::Accent => self.do_accent(cs),
            Primitive::Noboundary => self.do_noboundary(cs),
            // A paragraph break: \par (tex.web:21150).  A \par that arrives
            // in vertical mode only resets the paragraph parameters
            // (tex.web:21152).
            Primitive::Par => {
                if self.mode().is_horizontal() {
                    // `hmode+par_end` (tex.web:21155): with an alignment
                    // brace still open the paragraph end cannot be used, so
                    // TeX closes the alignment group and reads the `\par`
                    // again after it.
                    if self.ex.align_state() < 0 && !self.aligns.is_empty() {
                        let span = self.ex.lexer().span();
                        self.off_save(Token::Cs(cs), span);
                    }
                    self.end_graf();
                } else if self.math().is_some() {
                    // mmode+par_end (tex.web:20407): TeX inserts a `$` and
                    // complains unless \suppressmathparerror is set, in
                    // which case the \par is silently ignored.
                    if self.ex.eqtb().int_par(IntPar::SuppressMathParError) == 0 {
                        let span = self.ex.lexer().span();
                        self.insert_dollar_sign(Token::Cs(cs), span);
                    }
                } else {
                    self.normal_paragraph();
                    if self.levels.len() == 1 && self.mode() == Mode::Vertical {
                        self.build_page();
                    }
                }
            }
            // \indent and \noindent start a paragraph in vertical mode and
            // mean nothing in a paragraph (tex.web:21100).
            Primitive::Indent => self.start_par(true),
            Primitive::Noindent => self.start_par(false),
            Primitive::Quitvmode => {
                if self.mode().is_vertical() {
                    self.new_graf(true);
                }
            }
            // A `last_item` used as a command is not an assignment.
            Primitive::Inputlineno => {
                self.diag(DiagnosticKind::CantUseInVerticalMode {
                    name: "inputlineno",
                });
            }
            Primitive::Predisplaydirection => {
                self.diag(DiagnosticKind::CantUseInVerticalMode {
                    name: "predisplaydirection",
                });
            }
            Primitive::Currentgrouplevel => {
                self.diag(DiagnosticKind::CantUseInVerticalMode {
                    name: "currentgrouplevel",
                });
            }
            // \immediate modifies \write and \special; there is nothing to do
            // until those exist.
            Primitive::Immediate => self.immediate = true,
            Primitive::Write => self.do_write(immediate),
            Primitive::Insert => self.do_insert(),
            Primitive::Openout => self.do_openout(immediate),
            Primitive::Closeout => self.do_closeout(immediate),
            Primitive::Input => self.do_input(),
            Primitive::Openin => self.do_openin(),
            Primitive::Closein => self.do_closein(),
            Primitive::Read => self.do_read(false),
            Primitive::Readline => self.do_read(true),
            Primitive::Endinput => self.ex.lexer_mut().end_input(),
            // `\end` finishes the run (tex.web:20490).  The page is shipped by
            // whatever the document said before it, as in TeX.
            Primitive::End => self.stop = Some(Stop::EndOfInput),
            // `\numexpr` and `\pdftexversion` are `last_item`s: they are
            // read as values, so using one as a command is an error in every
            // mode and reads nothing (`tex.web:20430`).
            Primitive::Numexpr => self.cant_use_last_item("numexpr"),
            Primitive::Dimexpr => self.cant_use_last_item("dimexpr"),
            Primitive::Glueexpr => self.cant_use_last_item("glueexpr"),
            Primitive::Muexpr => self.cant_use_last_item("muexpr"),
            Primitive::Parshapelength => self.cant_use_last_item("parshapelength"),
            Primitive::Parshapeindent => self.cant_use_last_item("parshapeindent"),
            Primitive::Parshapedimen => self.cant_use_last_item("parshapedimen"),
            Primitive::EtexVersion => self.cant_use_last_item("eTeXversion"),
            Primitive::Pdftexversion => self.cant_use_last_item("pdftexversion"),
            Primitive::XeTeXversion => self.cant_use_last_item("XeTeXversion"),
            // XeTeX's last_items are values too (xetex.web:30921-30955):
            // using one as a command is the same error, and the name in the
            // message is the primitive's own.
            Primitive::XeTeXcountGlyphs
            | Primitive::XeTeXcountVariations
            | Primitive::XeTeXvariation
            | Primitive::XeTeXfindVariationByName
            | Primitive::XeTeXvariationMin
            | Primitive::XeTeXvariationMax
            | Primitive::XeTeXvariationDefault
            | Primitive::XeTeXcountFeatures
            | Primitive::XeTeXfeatureCode
            | Primitive::XeTeXfindFeatureByName
            | Primitive::XeTeXisExclusiveFeature
            | Primitive::XeTeXcountSelectors
            | Primitive::XeTeXselectorCode
            | Primitive::XeTeXfindSelectorByName
            | Primitive::XeTeXisDefaultSelector
            | Primitive::XeTeXOTcountScripts
            | Primitive::XeTeXOTcountLanguages
            | Primitive::XeTeXOTcountFeatures
            | Primitive::XeTeXOTscriptTag
            | Primitive::XeTeXOTlanguageTag
            | Primitive::XeTeXOTfeatureTag
            | Primitive::XeTeXcharGlyph
            | Primitive::XeTeXglyphIndex
            | Primitive::XeTeXglyphBounds
            | Primitive::XeTeXfontType
            | Primitive::XeTeXfirstFontChar
            | Primitive::XeTeXlastFontChar
            | Primitive::XeTeXpdfPageCount => {
                self.cant_use_last_item(Self::xetex_last_item_name(p));
            }
            // XeTeXcharclass is a code assignment on the space-factor table,
            // as it is in xetex.web (sf_code_base, 27887).
            Primitive::XeTeXcharClass => self.do_code(Code::SpaceFactor),
            Primitive::XeTeXpicFile => self.do_xetex_picture(false),
            Primitive::XeTeXpdfFile => self.do_xetex_picture(true),
            Primitive::XeTeXglyph => self.do_xetex_glyph(cs),
            // The remaining extension commands stop the run with Unsupported.
            // Reading their arguments first would only move the failure.
            Primitive::XeTeXlinebreakLocale
            | Primitive::XeTeXinputEncoding
            | Primitive::XeTeXdefaultEncoding => return false,
            Primitive::Luatexversion => self.cant_use_last_item("luatexversion"),
            Primitive::Initcatcodetable => self.do_catcode_table(true),
            Primitive::Savecatcodetable => self.do_catcode_table(false),
            // `\endcsname` outside a name (tex.web:7873).
            Primitive::Endcsname => self.diag(DiagnosticKind::ExtraEndcsname),
            // The expandable primitives are consumed by `next_expanded`, and a
            // \let alias of one is expandable too, so these cannot arrive.
            Primitive::Expandafter
            | Primitive::Noexpand
            | Primitive::Unless
            | Primitive::Csname
            | Primitive::The
            | Primitive::Unexpanded
            | Primitive::Expanded
            | Primitive::Detokenize
            | Primitive::Pdftexrevision
            | Primitive::Pdftexbanner
            | Primitive::Pdffontname
            | Primitive::Pdffontobjnum
            | Primitive::Pdfpageref
            | Primitive::Pdfxformname
            | Primitive::Pdfximagebbox
            | Primitive::XeTeXrevision
            | Primitive::Pdfcreationdate
            | Primitive::Creationdate
            | Primitive::Pdfstrcmp
            | Primitive::Pdfescapestring
            | Primitive::Pdfescapename
            | Primitive::Pdfescapehex
            | Primitive::Pdfunescapehex
            | Primitive::Pdfmatch
            | Primitive::Pdflastmatch
            | Primitive::Pdffilesize
            | Primitive::Strcmp
            | Primitive::Filesize
            | Primitive::Pdffiledump
            | Primitive::Filedump
            | Primitive::Pdfuniformdeviate
            | Primitive::Uniformdeviate
            | Primitive::Pdfnormaldeviate
            | Primitive::Normaldeviate
            | Primitive::Pdfmdfivesum
            | Primitive::Mdfivesum
            | Primitive::Pdffilemoddate
            | Primitive::Filemoddate
            | Primitive::Number
            | Primitive::String
            | Primitive::MathStyle
            | Primitive::FontId
            | Primitive::Insertht
            | Primitive::Pdfinsertht
            | Primitive::Luaescapestring
            | Primitive::Directlua
            | Primitive::Pdfvariable
            | Primitive::Pdffeedback
            | Primitive::Luafunction
            | Primitive::Luabytecode
            | Primitive::Immediateassignment
            | Primitive::Immediateassigned
            | Primitive::Dvifeedback
            | Primitive::Dvivariable
            | Primitive::Lastnamedcs
            | Primitive::Luatexrevision
            | Primitive::Luatexbanner
            | Primitive::Formatname
            | Primitive::Meaning
            | Primitive::Romannumeral
            | Primitive::Jobname
            | Primitive::EtexRevision
            | Primitive::Fontname
            | Primitive::XeTeXvariationName
            | Primitive::XeTeXfeatureName
            | Primitive::XeTeXselectorName
            | Primitive::XeTeXglyphName
            | Primitive::Uchar
            | Primitive::Ucharcat
            | Primitive::Currentiflevel
            | Primitive::Pdfelapsedtime
            | Primitive::Elapsedtime
            | Primitive::Pdfrandomseed
            | Primitive::Randomseed
            | Primitive::Currentiftype
            | Primitive::Currentifbranch
            | Primitive::If
            | Primitive::Ifcat
            | Primitive::Ifx
            | Primitive::Ifdefined
            | Primitive::Ifcsname
            | Primitive::Iffontchar
            | Primitive::Ifincsname
            | Primitive::Ifpdfabsnum
            | Primitive::Ifpdfabsdim
            | Primitive::Ifpdfprimitive
            | Primitive::Ifprimitive
            | Primitive::Ifabsnum
            | Primitive::Ifabsdim
            | Primitive::Ifeof
            | Primitive::Ifnum
            | Primitive::Ifdim
            | Primitive::Ifvoid
            | Primitive::Ifhbox
            | Primitive::Ifvbox
            | Primitive::Ifodd
            | Primitive::Ifvmode
            | Primitive::Ifhmode
            | Primitive::Ifmmode
            | Primitive::Ifinner
            | Primitive::Ifcase
            | Primitive::Or
            | Primitive::Iftrue
            | Primitive::Iffalse
            | Primitive::Ifcondition
            | Primitive::Else
            | Primitive::Fi => {}
        }
        true
    }

    // ------------------------------------------------------------
    // Lists and boxes
    // ------------------------------------------------------------

    /// A `{` or a `\begingroup`: a plain group, which saves values but has no
    /// list to pack.
    fn begin_plain_group(&mut self) {
        self.ex.begin_group();
        self.push_group(Group::Plain);
    }

    /// `\begingroup` (`semi_simple_group`, tex.web:5880): the same saving as
    /// a `{`, but only `\endgroup` closes it.
    fn begin_semi_simple_group(&mut self) {
        self.ex.begin_group();
        self.push_group(Group::SemiSimple);
        self.trace_groups("begingroup");
    }

    /// Print the group nesting when `PRELUM_TRACE_GROUPS` asks: a picture
    /// that closes a level too early shows as a depth that does not match
    /// the ledger, and nothing else does.
    fn trace_groups(&self, what: &str) {
        if crate::expand::trace_groups_enabled() {
            eprintln!("GROUP {what} nesting={}", self.groups.len());
        }
    }

    /// Trace a group push without formatting its debug name unless tracing is on.
    fn trace_group(&self, group: &Group) {
        if crate::expand::trace_groups_enabled() {
            eprintln!("GROUP {group:?} nesting={}", self.groups.len());
        }
    }

    /// web2c partoken.ch: when `\partokencontext` asks for an automatic
    /// paragraph token at the end of a group and a paragraph is open, put
    /// the token in front of the closing token instead of calling
    /// `end_graf` directly.  The closing token is read again after the
    /// paragraph ends and then finishes the group.
    fn reinsert_partoken_at_group_close(&mut self) -> bool {
        let threshold = match self.groups.last() {
            Some(Group::Output) => 1,
            Some(Group::AlignNoAlign) => 1,
            Some(Group::Box { target, kind }) => {
                if matches!(kind, BoxKind::Hbox) {
                    return false;
                }
                match target {
                    BoxTarget::Insert { .. } | BoxTarget::Vadjust { .. } => 1,
                    _ => 0,
                }
            }
            _ => return false,
        };
        if self.mode() != Mode::Horizontal {
            return false;
        }
        if self.ex.eqtb().int_par(IntPar::PartokenContext) <= threshold {
            return false;
        }
        let span = self.ex.lexer().span();
        let closing = if matches!(self.groups.last(), Some(Group::Output)) {
            Token::Cs(self.end_output)
        } else {
            Token::Char('}', Catcode::EndGroup)
        };
        let par = Token::Cs(self.ex.partoken());
        self.ex.push_back_all(vec![(par, span), (closing, span)]);
        true
    }

    /// `align_error` (tex.web:21562): a tab or `\cr` reached main_control
    /// with no alignment at the right brace level.  A small imbalance is
    /// repaired by inserting the brace that would restore `align_state` to
    /// zero; a large one is a misplaced alignment command.
    fn align_error(&mut self, token: Token, span: SourceSpan) {
        let state = self.ex.align_state();
        if self.aligns.is_empty() || state.abs() > 2 {
            let command = match token {
                Token::Char(_, Catcode::AlignTab) => {
                    self.diag_at(DiagnosticKind::MisplacedAlignmentTab, span);
                    return;
                }
                Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                    Meaning::Primitive(Primitive::Cr) => "\\cr",
                    Meaning::Primitive(Primitive::Crcr) => "\\crcr",
                    _ => "\\span",
                },
                _ => "\\cr",
            };
            self.diag_at(DiagnosticKind::MisplacedAlignCommand { command }, span);
            return;
        }
        self.ex.push_back((token, span));
        if state < 0 {
            self.diag_at(DiagnosticKind::MissingLeftBrace, span);
            self.ex.set_align_state(state + 1);
            self.ex.push_back((Token::Char('{', Catcode::BeginGroup), span));
        } else {
            self.diag_at(DiagnosticKind::MissingRightBrace, span);
            self.ex.set_align_state(state - 1);
            self.ex.push_back((Token::Char('}', Catcode::EndGroup), span));
        }
    }

    /// A `}`: close the innermost group.  A box group packs its list first.
    fn end_group(&mut self) {
        if self.reinsert_partoken_at_group_close() {
            return;
        }
        if matches!(self.groups.last(), Some(Group::Output)) {
            self.end_output_routine();
            return;
        }
        // `handle_right_brace` for an `align_group` (tex.web:21655): the
        // alignment has no `\cr`, so TeX reports that it inserted one,
        // backs the brace up and reads the `\cr` first.
        if matches!(self.groups.last(), Some(Group::Align)) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Char('}', Catcode::EndGroup), span));
            let cr = self.ex.lexer_mut().interner_mut().intern_multi(b"cr");
            self.ex.push_tokens_as(
                vec![(Token::Cs(cr), SourceSpan::SYNTHETIC)],
                crate::expand::TokenListKind::Inserted,
            );
            self.diag(DiagnosticKind::MissingCrInserted);
            return;
        }
        // `extra_right_brace` (tex.web:20737): a `}` cannot close the `$`
        // level, a `\left` body or a `\begingroup`, and TeX names what the
        // writer may have forgotten.
        match self.groups.last() {
            Some(Group::SemiSimple) => {
                let state = self.ex.align_state();
                self.ex.set_align_state(state + 1);
                self.diag(DiagnosticKind::ExtraBrace {
                    forgotten: "\\endgroup",
                });
                return;
            }
            Some(Group::Math {
                dest: math::MathDest::Formula,
            }) => {
                let state = self.ex.align_state();
                self.ex.set_align_state(state + 1);
                self.diag(DiagnosticKind::ExtraBrace { forgotten: "$" });
                return;
            }
            Some(Group::Math {
                dest: math::MathDest::Left { .. },
            }) => {
                let state = self.ex.align_state();
                self.ex.set_align_state(state + 1);
                self.diag(DiagnosticKind::ExtraBrace {
                    forgotten: "\\right",
                });
                return;
            }
            _ => {}
        }
        match self.pop_group() {
            None => self.diag(DiagnosticKind::TooManyRightBraces),
            // The output group is closed above, before the pop.
            Some(Group::Output) => unreachable!("the output group closes early"),
            // A `}` never reaches a `\begingroup`: the check above returns.
            Some(Group::SemiSimple) => unreachable!("a brace cannot close a begingroup"),
            Some(Group::Plain) => self.close_group(),
            Some(Group::Align) => self.close_group(),
            Some(Group::Math { dest }) => {
                // `math_group`: unsave, then fin_mlist, then store the list
                // in the field the group was opened for (tex.web:22331).
                self.close_group();
                let list = self.finish_math_level();
                self.place_math_field(dest, list);
            }
            Some(Group::MathChoice { which, choices }) => {
                // `build_choices` (tex.web:22160): unsave the branch, take
                // its mlist, then start the next branch or append the choice.
                self.close_group();
                let list = self.finish_math_level();
                self.place_choice(which, choices, list);
            }
            Some(Group::Disc {
                which,
                mut pre,
                mut post,
            }) => {
                // Only boxes, rules, kerns, characters and ligatures may stand
                // in a discretionary list; TeX deletes the list from the
                // first offender on (tex.web:21465).
                let level = self
                    .pop_level()
                    .expect("a discretionary level is always pushed");
                let mut list = level.list;
                if let Some(at) = list.iter().position(|n| !discretionary_item(n)) {
                    self.diag(DiagnosticKind::ImproperDiscretionaryList);
                    list.truncate(at);
                }
                self.close_group();
                match which {
                    0 => pre = list,
                    1 => post = list,
                    // The third list is what stands in place of the break when
                    // no break is taken, so the node can be appended now
                    // (tex.web:21442).  TeX splices that list into the outer
                    // list after the discretionary, so the tail — and what
                    // `\lastkern` reads — is its last node.
                    _ => {
                        // The third part must be empty in a formula: TeX says
                        // so and drops the part (tex.web:21440).
                        let mut cleared = false;
                        if !list.is_empty() && self.math().is_some() {
                            self.diag(DiagnosticKind::IllegalMathDiscretionary);
                            list.clear();
                            cleared = true;
                        }
                        let tail = tail_measure(list.last());
                        self.push_node(Node::disc(pre, post, list));
                        if !cleared && tail.3 >= 0 {
                            self.remember(tail);
                        }
                        return;
                    }
                }
                // The closing brace of one list is the opening brace of the
                // next (tex.web:21430).
                let line = self.ex.lexer().line();
                if !self.scan_left_brace() {
                    return;
                }
                self.push_level(Mode::RestrictedHorizontal, self.ex.lexer().line() as i32);
                // `\discretionary`'s list starts with a fresh space factor
                // (tex.web:21408).
                self.set_space_factor(1000);
                self.ex.begin_group();
                let which = which + 1;
                self.push_group_with(
                    Group::Disc { which, pre, post },
                    GroupInfo {
                        code: 10,
                        line,
                        show: GroupShow::Disc { which },
                    },
                );
            }
            Some(Group::LocalBox { right }) => {
                let level = self
                    .pop_level()
                    .expect("a local box level is always pushed");
                self.close_group();
                let mut list = level.list;
                strip_ghost_tags(&mut list);
                let packed = if list.is_empty() {
                    None
                } else {
                    let h = HList::packed(list, Target::Natural);
                    Some(Node::HList(h))
                };
                self.set_local_box(right, packed);
            }
            Some(Group::AlignNoAlign) => {
                // `pop_nest`, not a bare pop: the alignment's `\prevdepth`
                // comes back, so the first row's interline glue is measured
                // against the line before the alignment and not against the
                // "ignore" a new level starts with.  TeX's `\noalign` opens
                // no nest level, though (tex.web:15514: `new_save_level`
                // only stacks the save stack), so an assignment the material
                // makes -- plain.tex's `\nointerlineskip` in
                // `\overrightarrow` -- lands on the alignment's own
                // `\prevdepth` and survives.  Keep what the level ended with.
                let current = self.ex.eqtb().dimen_par(DimenPar::Prevdepth);
                if let Some(level) = self.levels.last_mut() {
                    level.saved_prevdepth = current;
                }
                let level = self
                    .pop_level()
                    .expect("a \\noalign level is always pushed");
                self.close_group();
                self.finish_noalign(level.list);
            }
            Some(Group::Box { mut target, kind }) => {
                // A paragraph still open when the brace arrives ends here
                // (tex.web:21157).
                self.end_graf();
                // vpackage reads \boxmaxdepth before the level is unsaved, so
                // an assignment inside the box applies (tex.web:21064).
                let max_depth = self.ex.eqtb().dimen_par(DimenPar::BoxMaxDepth);
                // An insertion reads its three parameters at the same point,
                // so `\insert0{\floatingpenalty=3}` pays 3, not the value
                // outside the braces (tex.web:21214).
                if let BoxTarget::Insert {
                    split_top,
                    split_depth,
                    float_cost,
                    ..
                } = &mut target
                {
                    *split_top = box_glue(self.ex.eqtb().glue_par(GluePar::SplitTopSkip));
                    *split_depth = self.ex.eqtb().dimen_par(DimenPar::SplitMaxDepth);
                    *float_cost = self.ex.eqtb().int_par(IntPar::FloatingPenalty);
                }
                let mut level = self.pop_level().expect("a box level is always pushed");
                self.close_group();
                strip_ghost_tags(&mut level.list);
                // An \hbox scanned in vertical mode is an adjusted hbox
                // group: the adjust nodes inside it are moved out to the
                // vertical list after the box (tex.web:21016, 20897).
                let adjusted = kind == BoxKind::Hbox
                    && matches!(target, BoxTarget::Append { .. })
                    && self.mode().is_vertical();
                let vertical = level.mode == Mode::InternalVertical;
                let spec = target.spec();
                let has_list = !level.list.is_empty();
                let (excess, stretch, shrink) = if vertical {
                    let t = vlist_totals(&level.list);
                    let depth = t.depth.min(i64::from(max_depth));
                    let natural = t.height + t.depth - depth;
                    let height = match spec {
                        Target::Natural => natural,
                        Target::To(h) => i64::from(h),
                        Target::Spread(h) => natural + i64::from(h),
                    };
                    (height - natural, t.stretch, t.shrink)
                } else {
                    let t = hlist_totals(&level.list);
                    let width = match spec {
                        Target::Natural => t.width,
                        Target::To(w) => i64::from(w),
                        Target::Spread(w) => t.width + i64::from(w),
                    };
                    (width - t.width, t.stretch, t.shrink)
                };
                let mut hoisted = Vec::new();
                let mut node = match level.mode {
                    Mode::InternalVertical => {
                        Node::VList(VList::packed(level.list, spec, max_depth))
                    }
                    _ if adjusted => {
                        let (h, out) =
                            HList::packed_detaching(level.list, spec, self.overfull());
                        hoisted = out;
                        Node::HList(h)
                    }
                    _ => Node::HList(HList::packed_with(
                        level.list,
                        spec,
                        self.overfull(),
                    )),
                };
                if let Some(message) =
                    self.pack_warning_message(vertical, excess, &stretch, &shrink, 0, has_list)
                {
                    self.report_pack_node(message, vertical, &node);
                }
                if kind == BoxKind::Vtop {
                    if let Node::VList(v) = &mut node {
                        // The height comes from the first item, and the rest
                        // becomes depth (tex.web:21096).
                        let h = match v.list.first() {
                            Some(Node::HList(b)) => b.dims.height,
                            Some(Node::VList(b)) => b.dims.height,
                            Some(Node::Rule(r)) => r.dims.height,
                            _ => 0,
                        };
                        v.dims.depth = v.dims.depth - h + v.dims.height;
                        v.dims.height = h;
                    }
                }
                // A box set inside a formula is one ordinary atom of the
                // mlist (`scan_math`'s `hbox` case, tex.web:21883): the
                // formula's level is on top again once the box level is
                // popped, so the box joins its mlist.
                if self.math().is_some() {
                    match target {
                        BoxTarget::Append { shift, .. } => {
                            self.apply_shift(&mut node, shift);
                            self.math_push(Item::Atom(Atom::new(Class::Ord, Nucleus::Node(node))))
                        }
                        BoxTarget::Vcenter { .. } => self
                            .math_push(Item::Atom(Atom::new(Class::Ord, Nucleus::VCenter(node)))),
                        _ => self.box_end(target, node),
                    }
                } else {
                    self.box_end(target, node);
                }
                for node in hoisted {
                    self.push_node(node);
                }
            }
        }
    }

    /// `\endgroup`: a group that a brace did not open.
    fn do_endgroup(&mut self) {
        self.trace_groups("endgroup");
        // Only a `\begingroup` is closed by it: a `{` group gives "Extra
        // \endgroup" (tex.web:20645, `off_save`).
        if !matches!(self.groups.last(), Some(Group::SemiSimple)) {
            self.diag(DiagnosticKind::ExtraEndgroup);
            return;
        }
        self.pop_group();
        self.close_group();
    }

    fn close_group(&mut self) {
        self.restore_local_boxes();
        let info = self.closing_info.take();
        match self.ex.end_group_with_restores() {
            Some((undos, events)) => {
                // An assignment made inside the group prints its `{into ...}`
                // line before the `{restoring ...}` lines that undo it.
                self.drain_assigns();
                // The tokenizer's tables are restored first: a
                // `{restoring \catcode...}` line prints the value the
                // group is going back to.
                self.apply(undos);
                for event in &events {
                    let what = if event.retained {
                        "retaining"
                    } else {
                        "restoring"
                    };
                    let value = self.restore_value(&event.key);
                    self.write_line(&format!("{{{what} {value}}}"));
                }
                // `unsave` prints the leaving line at `done`, after the
                // entries above it have been restored (etex.ch:775).
                let mut closed_info = info;
                if let Some(info) = info {
                    if self.ex.eqtb().int_par(IntPar::TracingGroups) > 0 {
                        let line = if info.line != 0 {
                            format!(" entered at line {}", info.line)
                        } else {
                            String::new()
                        };
                        self.write_line(&format!(
                            "{{leaving {} group (level {}){line}}}",
                            group_code_name(info.code),
                            self.groups.len() + 1
                        ));
                    }
                }
                let level = self.groups.len() + 1;
                let changed = self.ex.group_closed(level);
                let nesting = self.ex.eqtb().int_par(IntPar::TracingNesting);
                if changed && nesting > 0 {
                    if let Some(info) = closed_info.take() {
                        let line = if info.line != 0 {
                            format!(" entered at line {}", info.line)
                        } else {
                            String::new()
                        };
                        self.write_line(&format!(
                            "Warning: end of {} group (level {}){line} of a different file",
                            group_code_name(info.code),
                            level
                        ));
                        if nesting > 1 {
                            self.show_context();
                        }
                    }
                }
            }
            None => self.diag(DiagnosticKind::ExtraBrace { forgotten: "" }),
        }
    }

    /// `show_eqtb` (tex.web:5444): the slot name and the value a group
    /// just put back, for a tracingrestores line.  `print` owns the
    /// rendering because tracingassigns prints the same text for both
    /// sides of an assignment.
    fn restore_value(&self, key: &crate::eqtb::SaveKey) -> String {
        print::show_eqtb(self.ex.lexer(), self.ex.eqtb(), key)
    }

    /// A token that is not a control sequence: a brace opens or closes a
    /// group, and anything else is appended to the current list if the mode
    /// takes it.  A character copied by `\let` comes here too, so it behaves
    /// exactly as the original token would.
    fn execute_token(&mut self, token: Token) {
        // In a formula every token is one of `main_control`'s `mmode` cases;
        // braces are group closes, `$` closes the formula, and characters are
        // math characters (tex.web:21884).
        if self.math().is_some() {
            self.math_token(token);
            return;
        }
        match token {
            Token::Char(_, Catcode::BeginGroup) => self.begin_plain_group(),
            Token::Char(_, Catcode::EndGroup) => self.end_group(),
            Token::Char(_, Catcode::MathShift) => self.math_shift(),
            other => self.append_token(other),
        }
    }

    /// A token the main loop does not dispatch: a character becomes a node,
    /// starting a paragraph first if there is none, and every token is still
    /// recorded.
    fn append_token(&mut self, token: Token) {
        match &token {
            Token::Char(' ', Catcode::Space) => {
                if self.mode().is_horizontal() {
                    self.append_space();
                }
            }
            // A tab mark that reaches main_control is `align_error`
            // (tex.web:21557); normally the scanner fires the column's
            // template first.
            Token::Char(_, Catcode::AlignTab) => {
                let span = self.ex.lexer().span();
                self.align_error(token, span);
            }
            Token::Char(
                c,
                cat @ (Catcode::Parameter | Catcode::Superscript | Catcode::Subscript),
            ) => {
                let mode = self.mode();
                if mode.is_horizontal() {
                    let ch = *c;
                    let what = match cat {
                        Catcode::Parameter => format!("macro parameter character {ch}"),
                        Catcode::Superscript => format!("superscript character {ch}"),
                        _ => format!("subscript character {ch}"),
                    };
                    self.diag(DiagnosticKind::CantUseTokenInMode { what, mode });
                }
            }
            Token::Char(c, Catcode::Letter | Catcode::Other) => {
                if !self.mode().is_horizontal() {
                    // A character in vertical mode starts a paragraph.  TeX
                    // backs the character up first, starts the paragraph and
                    // reads it again, so that \everypar is expanded before
                    // the character joins the line (tex.web:21104).
                    // The character is backed up first, so that the
                    // \everypar list pushed by new_graf is read before it.
                    self.ex.push_back((token, SourceSpan::SYNTHETIC));
                    self.new_graf(true);
                    return;
                }
                self.append_char(*c);
            }
            _ => {}
        }
        if self.capture_tokens {
            self.tokens.push(token);
        }
    }

    /// `\indent` and `\noindent`: start a paragraph, unless there is one.
    /// In horizontal mode `\indent` is `indent_in_hmode` (`tex.web:21135`):
    /// it appends a null box of width `\parindent` even inside an hbox, and
    /// resets the space factor.
    fn start_par(&mut self, indented: bool) {
        if self.mode().is_horizontal() {
            if indented {
                let width = self.ex.eqtb().dimen_par(DimenPar::ParIndent);
                let mut b = HList::default();
                b.dims.width = width;
                self.push_node(Node::HList(b));
                self.set_space_factor(1000);
            }
            return;
        }
        if self.math().is_some() {
            if indented {
                let width = self.ex.eqtb().dimen_par(DimenPar::ParIndent);
                let mut b = HList::default();
                b.dims.width = width;
                self.math_push(Item::Atom(Atom::new(
                    Class::Ord,
                    Nucleus::Node(Node::HList(b)),
                )));
            }
            return;
        }
        self.new_graf(indented);
    }

    /// A character in a horizontal list.  The ligature loop owns the run of
    /// characters that follows it, so this appends a word, not a glyph.
    fn append_char(&mut self, ch: char) {
        self.ligature(ch);
    }

    /// The normalized language number (`set_cur_lang`, tex.web:18261).
    fn normalized_language(&self) -> u8 {
        match self.ex.eqtb().int_par(IntPar::Language) {
            n if (1..=255).contains(&n) => n as u8,
            _ => 0,
        }
    }

    /// `fix_language` (tex.web:24945): a character about to be appended
    /// under a different `\language` gets a language node first, so the
    /// hyphenator sees each word's language.
    pub(super) fn fix_language(&mut self) {
        if self.mode() != Mode::Horizontal {
            return;
        }
        let language = self.normalized_language();
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        if language != level.clang {
            level.clang = language;
            let left = norm_min(self.ex.eqtb().int_par(IntPar::LeftHyphenMin));
            let right = norm_min(self.ex.eqtb().int_par(IntPar::RightHyphenMin));
            self.push_node(Node::Tag(prelum_par::language_tag(language, left, right)));
        }
    }

    /// A character the font has no metrics for.  \tracinglostchars decides
    /// whether the warning is printed at all (char_warning, tex.web:11299),
    /// and it starts at zero.
    fn missing_character(&mut self, ch: char) {
        if self.ex.eqtb().int_par(IntPar::TracingLostChars) > 0 {
            // `char_warning` names the font the character was looked for in
            // (tex.web:11303), which is the current one: the scan is looking
            // at a glyph of `cur_f`.
            let font_id = self.ex.eqtb().cur_font();
            self.emit_missing_character_in(font_id, u32::from(ch));
        }
    }

    fn emit_missing_character_in(&mut self, font_id: u16, ch: u32) {
        let font = {
            let eqtb = self.ex.eqtb();
            String::from_utf8_lossy(&eqtb.font(font_id).name).into_owned()
        };
        let suffix = self.missing_character_suffix(font_id, ch);
        self.diag(DiagnosticKind::MissingCharacter { ch, font, suffix });
    }

    /// Whether a glyph node's character is missing from its font.  The
    /// synthetic 0xF0000 notdef slot is not reported again by LuaTeX.
    fn glyph_is_missing(&self, font_id: u16, ch: u32) -> bool {
        if ch == 0xF0000 {
            return false;
        }
        let Some(character) = char::from_u32(ch) else {
            return false;
        };
        matches!(
            self.ex.eqtb().font(font_id).metrics,
            Some(FontMetrics::OpenType(ref otf)) if otf.glyph(character).is_none()
        )
    }

    fn missing_glyphs_in(&self, nodes: &[Node]) -> Vec<(u16, u32)> {
        let mut missing = Vec::new();
        for node in nodes {
            if let Node::Glyph(g) = node {
                if self.glyph_is_missing(g.font, g.ch) {
                    missing.push((g.font, g.ch));
                }
            }
        }
        missing
    }

    /// LuaTeX checks lost characters while line breaking and while packing
    /// lines when `\tracinglostchars > 3` (luatexdir/tex/linebreak.c:2145,
    /// packaging.c:648).
    fn warn_missing_in_scan(&mut self, nodes: &[Node], times: u8) {
        if self.personality() != Personality::LuaTeX
            || self.ex.eqtb().int_par(IntPar::TracingLostChars) <= 3
            || times == 0
        {
            return;
        }
        let missing = self.missing_glyphs_in(nodes);
        for _ in 0..times {
            for &(font, ch) in &missing {
                self.emit_missing_character_in(font, ch);
            }
        }
    }

    /// XeTeX's `char_warning` always adds `("HEX)` for a TFM font and
    /// `(U+....)` for a native font (xetexdir/char-warning-xetex.ch:28).
    /// pdfTeX leaves the code implicit in the printed character.
    fn missing_character_suffix(&self, font_id: u16, code: u32) -> String {
        let level = self.ex.eqtb().int_par(IntPar::TracingLostChars);
        if self.personality() == Personality::LuaTeX {
            // LuaTeX's char_warning always prints the scalar as U+XXXX
            // (luatexdir/tex/errors.c:961).
            return format!(" (U+{code:04X})");
        }
        if self.personality() != Personality::XeTeX {
            // pdfTeX only reports the hex code when the missing character is
            // promoted to an error (char-warning-pdftex.ch:39).
            return if level > 2 {
                format!(" (\"{code:X})")
            } else {
                String::new()
            };
        }
        let font = self.ex.eqtb().font(font_id);
        let native = matches!(font.metrics, Some(FontMetrics::OpenType(_)));
        if native {
            format!(" (U+{code:04X})")
        } else {
            format!(" (\"{code:X})")
        }
    }

    /// `\accent<8-bit number>` (hmode+accent, tex.web:21497): set the accent
    /// character over the character that follows it.
    ///
    /// TeX centres the accent with two kerns and lifts it to the font's
    /// x-height.  The kerns carry the `acc_kern` subtype, which the printer
    /// shows as ` (for accent)`; the subtype travels as a reserved tag before
    /// each kern, as the explicit-`\kern` one does.
    fn do_accent(&mut self, cs: Cs) {
        // `vmode+accent` backs the token up and starts a paragraph
        // (tex.web:21105).
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        // `scan_char_num` (tex.web:8629): an 8-bit character code.
        let code = self.ex.scan_int();
        let accent = self.ex.char_code(code);
        let font = self.ex.eqtb().cur_font();
        let Some(info) = self.char_metrics(font, accent) else {
            // `new_character` warns and returns null, and the accent is
            // dropped (tex.web:11312).
            self.missing_character(accent);
            return;
        };
        // `x_height` and `slant` are fontdimen 5 and 1.
        let params = self.ex.eqtb().font(font).params.clone();
        let x_height = params.get(4).copied().unwrap_or(0);
        let accent_slant = params.first().copied().unwrap_or(0);
        let a = info.0;

        // `do_assignments` runs before the accented character is read.
        self.do_assignments();
        let body = self.accent_body();

        let mut accent_node = Node::glyph(
            font,
            u32::from(accent),
            Dimensions::new(info.0, info.1, info.2),
        );
        match body {
            Some((body_font, ch, w, h, d)) => {
                // The accent is lifted by `x_height - h` when the body is
                // not x-high (tex.web:21544).
                if h != x_height {
                    let mut boxed = HList::packed(vec![accent_node], Target::Natural);
                    boxed.shift = x_height - h;
                    accent_node = Node::HList(boxed);
                }
                // delta = round((w-a)/2 + h*t - x*s), with t and s the two
                // slants in 1/65536 (tex.web:21545).
                let body_slant = self
                    .ex
                    .eqtb()
                    .font(body_font)
                    .params
                    .first()
                    .copied()
                    .unwrap_or(0);
                let num = i64::from(w - a) * 32_768 + i64::from(h) * i64::from(body_slant)
                    - i64::from(x_height) * i64::from(accent_slant);
                let delta = round_half_away(num, 65_536);
                self.push_kern_node(delta, Some(crate::show::KERN_TAG_ACCENT));
                self.push_node(accent_node);
                self.push_kern_node(-a - delta, Some(crate::show::KERN_TAG_ACCENT));
                let body_node = if self.personality() != Personality::LuaTeX {
                    let otf = self
                        .ex
                        .eqtb()
                        .font(body_font)
                        .metrics
                        .as_ref()
                        .and_then(|metrics| metrics.open_type());
                    match otf.and_then(|otf| otf.glyph(ch).map(|gid| (otf, gid))) {
                        Some((_otf, gid)) => Node::word(
                            body_font,
                            vec![u32::from(ch)],
                            vec![prelum_box::ShapedGlyph {
                                glyph: gid,
                                advance: w,
                                x_offset: 0,
                                y_offset: 0,
                                cluster: 0,
                            }],
                            Dimensions::new(w, h, d),
                            false,
                        ),
                        None => Node::glyph(
                            body_font,
                            u32::from(ch),
                            Dimensions::new(w, h, d),
                        ),
                    }
                } else {
                    Node::glyph(body_font, u32::from(ch), Dimensions::new(w, h, d))
                };
                self.push_node(body_node);
            }
            None => self.push_node(accent_node),
        }
        // `make_accent` ends with `space_factor:=1000` (tex.web:21513).
        self.set_space_factor(1000);
    }

    /// The character an accent goes over: a letter, another character, a
    /// `\chardef` name or `\char<n>`.  Anything else is put back and there
    /// is no such character (tex.web:21519).
    fn accent_body(&mut self) -> Option<(u16, char, i32, i32, i32)> {
        let (token, span) = self.ex.next_expanded_nonspace()?;
        let font = self.ex.eqtb().cur_font();
        let ch = match token {
            Token::Char(c, Catcode::Letter | Catcode::Other) => c,
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                crate::eqtb::Meaning::Char(c) => c,
                crate::eqtb::Meaning::Primitive(crate::eqtb::Primitive::Char) => {
                    let n = self.ex.scan_int();
                    self.ex.char_code(n)
                }
                _ => {
                    self.ex.push_back((token, span));
                    return None;
                }
            },
            _ => {
                self.ex.push_back((token, span));
                return None;
            }
        };
        let info = self.char_metrics(font, ch)?;
        let (w, mut h, mut d) = info;
        if self.personality() == Personality::XeTeX
            && matches!(
                self.ex.eqtb().font(font).metrics.as_ref(),
                Some(FontMetrics::OpenType(_))
            )
        {
            // `getnativecharheightdepth` (XeTeX_ext.c): snap native glyph
            // height and depth to the font's known zones.
            let params = self.ex.eqtb().font(font).params.clone();
            let quad = params.get(5).copied().unwrap_or(0);
            let fuzz = quad / 25;
            let x_height = params.get(4).copied().unwrap_or(0);
            let cap_height = params.get(7).copied().unwrap_or(0);
            d = snap_zone_metric(d, 0, fuzz);
            h = snap_zone_metric(h, 0, fuzz);
            h = snap_zone_metric(h, x_height, fuzz);
            h = snap_zone_metric(h, cap_height, fuzz);
        }
        Some((font, ch, w, h, d))
    }

    /// A character's width, height and depth in one font, if it has metrics
    /// for it.
    fn char_metrics(&self, font: u16, ch: char) -> Option<(i32, i32, i32)> {
        let metrics = self.ex.eqtb().font(font).metrics.as_ref()?;
        // A TFM code is the character; a native font's codes are glyph ids,
        // so the character goes through the cmap first.
        let info = match metrics {
            FontMetrics::Tfm(_) => {
                metrics.metrics().char_info(u16::try_from(u32::from(ch)).ok()?)?
            }
            FontMetrics::OpenType(otf) => {
                otf.glyph_info(otf.glyph(ch)?)?
            }
        };
        Some((info.width, info.height, info.depth))
    }

    /// `append_normal_space` (tex.web:20330): glue as wide as the font's
    /// space, with the font's stretch and shrink, or `\spaceskip` when it
    /// is nonzero.  Both an ordinary space whose space factor is 1000 and
    /// the control space `\ ` insert this glue without scaling it.
    fn append_normal_space(&mut self) {
        self.push_node(Node::glue(self.normal_space_glue()));
    }

    /// The glue `append_normal_space` adds: `\spaceskip` when it is nonzero,
    /// otherwise the current font's space and its stretch and shrink.
    fn normal_space_glue(&self) -> BoxGlue {
        let spaceskip = self.ex.eqtb().glue_par(GluePar::SpaceSkip);
        if spaceskip != Glue::default() {
            return box_glue(spaceskip).named(b"spaceskip");
        }
        // fontdimen 2, 3 and 4 are the space, its stretch and its shrink.
        let font = self.ex.eqtb().cur_font();
        let f = self.ex.eqtb().font(font);
        let width = f.params.get(1).copied().unwrap_or(0);
        let stretch = f.params.get(2).copied().unwrap_or(0);
        let shrink = f.params.get(3).copied().unwrap_or(0);
        let glue = BoxGlue::new(width, stretch, shrink);
        // LuaTeX marks an interword space glue node with the spaceskip
        // subtype, which its node dump prints as `\glue(\spaceskip)`.
        if self.personality() == Personality::LuaTeX {
            glue.named(b"spaceskip")
        } else {
            glue
        }
    }

    /// A space in a horizontal list: glue as wide as the font's space, with
    /// the font's space stretch and shrink (tex.web:20330).
    ///
    /// TeX takes these from \spaceskip when it is nonzero and from fontdimen
    /// 2, 3 and 4 otherwise (tex.web:20330).
    fn append_space(&mut self) {
        let spaceskip = self.ex.eqtb().glue_par(GluePar::SpaceSkip);
        let factor = match self.space_factor() {
            f if f > 0 => f,
            // A row's level clears the space factor to zero and never sets
            // text in it; treat that as the normal 1000 rather than divide
            // by zero.
            _ => 1000,
        };
        if factor == 1000 {
            self.append_normal_space();
            return;
        }
        // `app_space` (tex.web:20359): a space factor of 2000 or more takes
        // `\xspaceskip` when it is set, and otherwise widens the space by
        // `extra_space` (fontdimen 7) and scales its stretch and shrink.
        let xskip = self.ex.eqtb().glue_par(GluePar::XSpaceSkip);
        if factor >= 2000 && xskip != Glue::default() {
            self.push_node(Node::glue(box_glue(xskip).named(b"xspaceskip")));
            return;
        }
        let font = self.ex.eqtb().cur_font();
        let mut g = if spaceskip != Glue::default() {
            box_glue(spaceskip).named(b"spaceskip")
        } else {
            let f = self.ex.eqtb().font(font);
            let glue = BoxGlue::new(
                f.params.get(1).copied().unwrap_or(0),
                f.params.get(2).copied().unwrap_or(0),
                f.params.get(3).copied().unwrap_or(0),
            );
            if self.personality() == Personality::LuaTeX {
                glue.named(b"spaceskip")
            } else {
                glue
            }
        };
        if factor >= 2000 {
            let extra = self
                .ex
                .eqtb()
                .font(font)
                .params
                .get(6)
                .copied()
                .unwrap_or(0);
            g.width = g.width.saturating_add(extra);
        }
        g.stretch = scale_by(g.stretch, factor, 1000);
        g.shrink = scale_by(g.shrink, 1000, factor);
        self.push_node(Node::glue(g));
    }

    /// `push_nest` (tex.web:4320): a new list starts with `\prevdepth`
    /// ignored, and the enclosing value comes back when the list is popped.
    fn push_level(&mut self, mode: Mode, line: i32) {
        let saved = self.ex.eqtb().dimen_par(DimenPar::Prevdepth);
        let saved_prev_graf = self.ex.eqtb().int_par(IntPar::PrevGraf);
        // `push_nest` stacks the record but does not clear `aux`, so the new
        // level starts with the enclosing level's space factor; each caller
        // that means something else sets it (tex.web:4378).
        let space_factor = self.levels.last().map_or(1000, |level| level.space_factor);
        let (para_lang, para_lhm, para_rhm, clang) = self.levels.last().map_or(
            (0, 2, 2, 0),
            |level| (level.para_lang, level.para_lhm, level.para_rhm, level.clang),
        );
        self.levels.push(Level {
            mode,
            list: Vec::new(),
            math: None,
            line,
            saved_prevdepth: saved,
            saved_prev_graf,
            space_factor,
            para_lang,
            para_lhm,
            para_rhm,
            clang,
        });
        // The mode tests and `\the\spacefactor` are expandable, so the
        // expander has to see the change (`tex.web:9885`).
        self.ex.set_mode(mode);
        self.ex.set_display_math(false);
        self.ex.set_math_style(None);
        self.ex.set_space_factor(space_factor);
        self.ex
            .eqtb_mut()
            .set_dimen_par(DimenPar::Prevdepth, IGNORE_DEPTH, true);
        // A new level starts with no paragraph behind it (tex.web:4379).
        self.ex.eqtb_mut().set_int_par(IntPar::PrevGraf, 0, true);
        // \lastskip and its relatives read the tail of *this* list, which is
        // empty: an empty list has no tail (tex.web:8543).
        let tail = tail_measure(self.levels.last().and_then(|level| level.list.last()));
        self.remember(tail);
    }

    /// `\spacefactor` of the current list (`cur_list.aux`, tex.web:4336).
    fn space_factor(&self) -> i32 {
        self.levels.last().map_or(1000, |level| level.space_factor)
    }

    /// Set `\spacefactor`.  It is an `aux` field, so a group does not save
    /// it: `alter_aux` assigns it globally (tex.web:23227).
    fn set_space_factor(&mut self, value: i32) {
        if let Some(level) = self.levels.last_mut() {
            level.space_factor = value;
        }
        self.ex.set_space_factor(value);
    }

    /// `adjust_space_factor` (tex.web:20123): the space factor takes the new
    /// character's `\sfcode`, except that a value below 1000 is never raised
    /// above 1000 and an `\sfcode` of zero changes nothing.
    fn adjust_space_factor(&mut self, ch: char) {
        // XeTeX keys `sf_code` by scalar, so a character above 255 can carry
        // its own space factor (LaTeX sets 999 on the uppercase letters).
        let sf = self.ex.eqtb().code_at(Code::SpaceFactor, u32::from(ch));
        let current = self.space_factor();
        let next = if sf == 1000 {
            1000
        } else if sf < 1000 {
            if sf > 0 {
                sf
            } else {
                current
            }
        } else if current < 1000 {
            1000
        } else {
            sf
        };
        self.set_space_factor(next);
    }

    /// `\spacefactor` assignment (`alter_aux` with hmode, tex.web:23207):
    /// only a horizontal list has one, the value is 1 to 32767, and the
    /// assignment is global.
    fn do_spacefactor(&mut self) {
        if !self.mode().is_horizontal() {
            // `report_illegal_case` reports and reads nothing at all: the
            // value that follows stays in the input, so `\spacefactor=5` in
            // vertical mode reports once and then typesets `=5`.
            let kind = if self.mode() == Mode::Math {
                DiagnosticKind::CantUseInMathMode {
                    name: "spacefactor",
                }
            } else {
                DiagnosticKind::CantUseInVerticalMode {
                    name: "spacefactor",
                }
            };
            self.diag(kind);
            return;
        }
        self.maybe_equals();
        let n = self.ex.scan_int();
        if !(1..=32_767).contains(&n) {
            self.diag(DiagnosticKind::BadSpaceFactor(n));
        } else {
            self.set_space_factor(n);
        }
    }

    /// `pop_nest` (tex.web:4340): the enclosing list's `\prevdepth` and
    /// `\prevgraf` return.
    fn pop_level(&mut self) -> Option<Level> {
        // The outermost vertical list is the document itself; no recovery
        // path may pop it.  Keeping at least one level makes an unbalanced
        // group or output routine a diagnostic rather than a later panic in
        // every `push_node`.
        if self.levels.len() <= 1 {
            return None;
        }
        let level = self.levels.pop()?;
        self.ex.set_mode(
            self.levels
                .last()
                .map_or(Mode::Vertical, |level| level.mode),
        );
        let display = self
            .levels
            .last()
            .and_then(|level| level.math.as_ref())
            .is_some_and(|state| state.display);
        self.ex.set_display_math(display);
        let math_style = self
            .levels
            .last()
            .and_then(|level| level.math.as_ref())
            .map(|state| state.style.code());
        self.ex.set_math_style(math_style);
        let space_factor = self.levels.last().map_or(1000, |level| level.space_factor);
        self.ex.set_space_factor(space_factor);
        self.ex
            .eqtb_mut()
            .set_dimen_par(DimenPar::Prevdepth, level.saved_prevdepth, true);
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::PrevGraf, level.saved_prev_graf, true);
        let tail = match self.levels.last() {
            Some(level) if level.math.is_some() => level
                .math
                .as_ref()
                .expect("checked")
                .tail,
            Some(level) if self.levels.len() == 1 => {
                // At the outermost level some contributions are still waiting
                // in `pending_contrib` before `build_page` moves them onto
                // the page list; the tail is the last of those.
                tail_measure(
                    self.pending_contrib
                        .back()
                        .or_else(|| level.list.last()),
                )
            }
            Some(level) => tail_measure(level.list.last()),
            None => tail_measure(None),
        };
        self.remember(tail);
        Some(level)
    }

    /// `\currentgrouptype` (etex.ch:4745): the kind of the innermost open
    /// group, in e-TeX's numbering.  LaTeX reads it to decide whether an
    /// `\aftergroup` can carry `\@endpe` out of an environment.
    fn group_type(&self) -> i32 {
        self.group_infos.last().map_or(0, |info| i32::from(info.code))
    }

    /// The `GroupInfo` for a group whose metadata is all implied by its
    /// variant, entered on the current input line.
    fn default_group_info(&self, group: &Group) -> GroupInfo {
        let line = self.ex.lexer().line();
        let (code, show) = match group {
            Group::Plain => (1, GroupShow::Simple),
            Group::SemiSimple => (14, GroupShow::Begingroup),
            Group::Output => (8, GroupShow::Output),
            Group::Disc { which, .. } => (10, GroupShow::Disc { which: *which }),
            Group::MathChoice { which, .. } => (13, GroupShow::MathChoice { which: *which }),
            Group::LocalBox { .. } => (11, GroupShow::Simple),
            Group::Align => (6, GroupShow::AlignInner),
            Group::AlignNoAlign => (7, GroupShow::NoAlign),
            Group::Math { dest } => match dest {
                math::MathDest::Formula => (
                    15,
                    GroupShow::MathShift(MathShiftKind::Inline),
                ),
                math::MathDest::Left { .. } => (16, GroupShow::MathLeft { middle: false }),
                _ => (9, GroupShow::Math),
            },
            Group::Box { target, kind } => match target {
                BoxTarget::Insert { class, .. } => (11, GroupShow::Insert { class: *class }),
                BoxTarget::Vadjust { .. } => (11, GroupShow::Insert { class: 255 }),
                BoxTarget::Vcenter { spec } => (12, GroupShow::Vcenter { spec: *spec }),
                _ => {
                    let code = match kind {
                        BoxKind::Hbox => 2,
                        BoxKind::Vbox => 4,
                        BoxKind::Vtop => 5,
                    };
                    let context = match target {
                        BoxTarget::Append { shift, .. } if *shift != 0 => BoxContext::Shift {
                            amount: *shift,
                            vertical: false,
                        },
                        BoxTarget::Register { index, global, .. } => BoxContext::SetBox {
                            index: *index,
                            global: *global,
                        },
                        BoxTarget::Ship { .. } => BoxContext::Ship,
                        BoxTarget::Leader { kind, .. } => BoxContext::Leader(*kind),
                        _ => BoxContext::Plain,
                    };
                    (
                        code,
                        GroupShow::Box {
                            context,
                            spec: target.spec(),
                            kind: *kind,
                            adjusted: false,
                        },
                    )
                }
            },
        };
        GroupInfo { code, line, show }
    }

    /// Open a group and tell the expander what kind it is, because
    /// `\currentgrouptype` is read while tokens expand.
    fn push_group(&mut self, group: Group) {
        let info = self.default_group_info(&group);
        self.push_group_with(group, info);
    }

    /// Open a group with explicit e-TeX metadata: the adjusted-hbox and
    /// insert/vcenter forms, the formula kinds, and the alignment's outer
    /// group all need more than their `Group` carries.
    fn push_group_with(&mut self, group: Group, info: GroupInfo) {
        self.trace_group(&group);
        self.groups.push(group);
        self.group_infos.push(info);
        self.ex.set_group_type(i32::from(info.code));
        self.ex.push_group_meta(info.code, info.line);
        if self.ex.eqtb().int_par(IntPar::TracingGroups) > 0 {
            let line = if info.line != 0 {
                format!(" at line {}", info.line)
            } else {
                String::new()
            };
            self.write_line(&format!(
                "{{entering {} group (level {}){line}}}",
                group_code_name(info.code),
                self.groups.len()
            ));
        }
    }

    /// Close a group and tell the expander the new innermost kind.
    fn pop_group(&mut self) -> Option<Group> {
        let group = self.groups.pop();
        let info = self.group_infos.pop();
        self.closing_info = info;
        let kind = self.group_type();
        self.ex.set_group_type(kind);
        self.ex.pop_group_meta();
        group
    }

/// Record what the tail node says, for `\lastkern`, `\lastskip`,
    /// `\lastpenalty` and `\lastnodetype`.  All four read the same node, so
    /// they are written together and cannot disagree (tex.web:8543).
    fn remember(&mut self, (kern, skip, penalty, kind): (i32, Glue, i32, i32)) {
        let eqtb = self.ex.eqtb_mut();
        eqtb.set_last_kern(kern);
        eqtb.set_last_skip(skip);
        eqtb.set_last_penalty(penalty);
        eqtb.set_last_node_type(kind);
    }

    /// Push a kern with its e-TeX subtype encoded in a reserved tag before
    /// it.  Tags are zero-size, ignored by layout and drivers, and hidden by
    /// the node-list printer.
    fn push_kern_node(&mut self, width: i32, tag: Option<u32>) {
        if let Some(tag) = tag {
            if self.levels.len() > 1 {
                self.levels
                    .last_mut()
                    .expect("there is always a level")
                    .list
                    .push(Node::Tag(tag));
            } else {
                self.pending_contrib.push_back(Node::Tag(tag));
            }
        }
        self.push_node(Node::Kern(width));
    }

    fn push_node(&mut self, node: Node) {
        // `\lastkern`, `\lastskip` and `\lastpenalty` read the tail, so they
        // are kept here, where every node joins its list (tex.web:19235).
        self.remember(tail_measure(Some(&node)));
        // The outermost vertical list is the page, so what is appended to it
        // is also a contribution the page builder measures (tex.web:19460).
        if self.levels.len() == 1 {
            self.pending_contrib.push_back(node);
            return;
        }
        self.levels
            .last_mut()
            .expect("there is always a level")
            .list
            .push(node);
    }

    /// Put a finished box where its context asked for it.
    fn box_end(&mut self, target: BoxTarget, mut node: Node) {
        match target {
            // A box put into a formula is one ordinary atom of the mlist
            // (`scan_math` reads `\box` as a field, tex.web:21883).  A math
            // level is not a horizontal one, so this test has to come before
            // the vertical one.
            BoxTarget::Append { shift, .. } if self.math().is_some() => {
                self.apply_shift(&mut node, shift);
                self.math_push(Item::Atom(Atom::new(Class::Ord, Nucleus::Node(node))));
            }
            // On a vertical list a box takes the interline glue box_end asks
            // for with append_to_vlist (tex.web:20889).
            BoxTarget::Append { shift, .. } if !self.mode().is_horizontal() => {
                self.apply_shift(&mut node, shift);
                self.append_to_vlist(node);
                // `box_end`: `if mode>0 then build_page` (tex.web:20903).
                if self.levels.len() == 1 {
                    self.build_page();
                }
            }
            BoxTarget::Append { shift, .. } => {
                self.apply_shift(&mut node, shift);
                self.push_node(node);
                // `box_end` in horizontal mode: `space_factor:=1000`
                // (tex.web:20897).  A box is not a character, so the space
                // after it is an ordinary one whatever came before.
                self.set_space_factor(1000);
            }
            BoxTarget::Register { index, global, .. } => {
                self.ex
                    .eqtb_mut()
                    .set_box_register(index, Some(node), global);
            }
            // A `\vcenter` box becomes a math nucleus before it gets here
            // when a formula is open; outside one there is no axis to center
            // it on, so it joins the list as the box it is.
            BoxTarget::Vcenter { .. } => self.push_node(node),
            // `\shipout` puts the box on the shipped list and says the output
            // routine did its work (tex.web:1283).  A page is a box: a rule is
            // the one other node that reaches here, and it has no list that
            // could become one.
            // The material of an \insert is packed naturally and becomes an
            // insertion node; the three parameters it carries were read at
            // the closing brace (tex.web:21220).
            BoxTarget::Insert {
                class,
                split_top,
                split_depth,
                float_cost,
                ..
            } => {
                let height = match &node {
                    Node::VList(v) => v.dims.height.saturating_add(v.dims.depth),
                    other => other.dims().height,
                };
                let list = match node {
                    Node::VList(v) => v.list,
                    other => vec![other],
                };
                let ins = Node::ins(prelum_box::Ins::new(
                    class,
                    list,
                    height,
                    split_top,
                    split_depth,
                    float_cost,
                ));
                // An insertion written in a paragraph joins the line and is
                // moved to the vertical list when the line is packed
                // (tex.web:12956).
                self.push_node(ins);
                // `insert_group`: `if nest_ptr=0 then build_page`
                // (tex.web:21230): an insertion contributed directly to the
                // page is measured at once.
                if self.levels.len() == 1 && self.mode() == Mode::Vertical {
                    self.build_page();
                }
            }
            // The box a \leaders scanned is the pattern; the glue that
            // follows turns it into a leader node (tex.web:20902).
            BoxTarget::Leader { kind, .. } => {
                self.pending_leader = Some((kind, node));
            }
            // The material of a \vadjust becomes an adjust node in the
            // current list (tex.web:21245).  hpack moves it out to the
            // vertical list right after the line it was written in; it is not
            // an insertion, so it never reaches \box<n>.
            BoxTarget::Vadjust { .. } => {
                let list = match node {
                    Node::VList(v) => v.list,
                    other => vec![other],
                };
                // In a formula the adjust node is a node of the mlist, kept
                // as it stands (tex.web:14358).
                if self.math().is_some() {
                    self.math_push(Item::Node(Node::Adjust(list)));
                } else {
                    self.push_node(Node::Adjust(list));
                    if self.levels.len() == 1 && self.mode() == Mode::Vertical {
                        self.build_page();
                    }
                }
            }
            BoxTarget::Ship { .. } => {
                if matches!(node, Node::HList(_) | Node::VList(_)) {
                    self.ship(node);
                    self.ex.eqtb_mut().set_int_par(IntPar::DeadCycles, 0, true);
                }
            }
        }
    }

    /// `\moveleft`, `\moveright`, `\raise` and `\lower`
    /// (tex.web:21035): a dimension the box that follows is shifted by when it
    /// joins the list.  The two pairs belong to different modes, and the sign
    /// is the direction the box moves.
    fn do_shift(&mut self, name: &'static str, sign: i32, vertical: bool) {
        let dimension = self.ex.scan_dimen();
        let vertical_mode = matches!(self.mode(), Mode::Vertical | Mode::InternalVertical);
        if vertical && !vertical_mode {
            self.cant_use_here(name);
            return;
        }
        if !vertical && vertical_mode {
            self.cant_use_here(name);
            return;
        }
        // TeX reads the box here, with the shift as its box context
        // (tex.web:20858).  The shift therefore belongs to the box this
        // command scans, not to the first box that finishes inside it: in
        // `\moveright20pt\vbox{\hbox{x}}` it is the `\vbox` that moves.
        self.scan_box(BoxTarget::Append {
            spec: Target::Natural,
            shift: dimension.saturating_mul(sign),
        });
    }

    /// Give a box the shift its context asked for.  `box_end` assigns the
    /// shift rather than adding it (tex.web:20882), so a box copied out of a
    /// register takes the new one.
    fn apply_shift(&self, node: &mut Node, shift: i32) {
        if shift == 0 {
            return;
        }
        match node {
            Node::HList(b) => b.shift = shift,
            Node::VList(b) => b.shift = shift,
            _ => {}
        }
    }

    /// The `to` or `spread` before the brace (tex.web:21044).
    fn scan_box_spec(&mut self) -> Target {
        if self.ex.scan_keyword(b"to") {
            Target::To(self.ex.scan_dimen())
        } else if self.ex.scan_keyword(b"spread") {
            Target::Spread(self.ex.scan_dimen())
        } else {
            Target::Natural
        }
    }

    /// `scan_left_brace` (tex.web:8194): expand until a begin-group token.
    ///
    /// When the next token is not one, TeX backs it up and inserts a virtual
    /// brace, so the caller carries on and that token becomes the first token
    /// of the group.  The return value says whether there is a group to fill.
    fn scan_left_brace(&mut self) -> bool {
        loop {
            match self.ex.next_expanded_nonspace() {
                Some((token, _)) if self.is_begin_group(&token) => return true,
                // TeX allows `\relax` before the brace (tex.web:8190).
                Some((Token::Cs(cs), _)) if matches!(self.ex.eqtb().get(cs), Meaning::Relax) => {}
                Some((token, span)) => {
                    self.ex.push_back((token, span));
                    // `cur_tok:=left_brace_token+"{"; incr(align_state)`
                    // (tex.web:8203): the virtual brace counts as opened so
                    // the matching `}` closes it.
                    let state = self.ex.align_state();
                    self.ex.set_align_state(state + 1);
                    self.diag(DiagnosticKind::MissingLeftBrace);
                    return true;
                }
                None => {
                    self.diag(DiagnosticKind::MissingLeftBrace);
                    return false;
                }
            }
        }
    }

    /// Whether a token opens a group.  `{` does, and so does a control
    /// sequence that means one: TeX compares the command code with
    /// `begin_group` (tex.web:8194), which is why `\vbox\bgroup` is a box.
    fn is_begin_group(&self, token: &Token) -> bool {
        match token {
            Token::Char(_, Catcode::BeginGroup) => true,
            Token::Cs(cs) => matches!(
                self.ex.eqtb().get(*cs),
                Meaning::CharToken {
                    ch: '{',
                    cat: Catcode::BeginGroup
                }
            ),
            _ => false,
        }
    }

    /// Start a box: scan the target and the brace, then push a level.  The
    /// main loop fills it until the matching brace, which packs it.
    fn make_box(&mut self, kind: BoxKind, target: BoxTarget) {
        // `scan_spec` opens the group before it reads the brace, so the line
        // recorded for `\tracinggroups` is the one the specification ends
        // on (tex.web:12875).
        let enclosing_vertical = self.mode().is_vertical();
        let spec = self.scan_box_spec();
        let line = self.ex.lexer().line();
        if !self.scan_left_brace() {
            return;
        }
        let mode = match kind {
            BoxKind::Hbox => Mode::RestrictedHorizontal,
            BoxKind::Vbox | BoxKind::Vtop => Mode::InternalVertical,
        };
        self.push_level(mode, self.ex.lexer().line() as i32);
        // `begin_box` clears the space factor for an \hbox and ignores
        // \prevdepth for a \vbox (tex.web:21028).
        if matches!(kind, BoxKind::Hbox) {
            self.set_space_factor(1000);
        }
        self.ex.begin_group();
        if !matches!(kind, BoxKind::Hbox) {
            // A vertical box starts a paragraph shape of its own, inside the
            // box's group (tex.web:21021).
            self.normal_paragraph();
        }
        // `begin_box` reads `\everyhbox`/`\everyvbox` as the box's first
        // tokens (tex.web:21026-21029): they run inside the box group, after
        // the paragraph shape for a vertical box and the space factor for a
        // horizontal one.
        let every = if matches!(kind, BoxKind::Hbox) {
            (ToksPar::EveryHbox, crate::expand::TokenListKind::EveryHbox)
        } else {
            (ToksPar::EveryVbox, crate::expand::TokenListKind::EveryVbox)
        };
        let tokens = self.ex.eqtb().toks_par(every.0).to_vec();
        if !tokens.is_empty() {
            self.ex.push_tokens_as(tokens, every.1);
        }
        let target = target.with_spec(spec);
        // `begin_box`: an \hbox appended (or moved) in a vertical mode is an
        // adjusted hbox group; one inside `\setbox` or in a formula is a
        // plain hbox group (tex.web:21013).
        let adjusted = kind == BoxKind::Hbox
            && matches!(target, BoxTarget::Append { .. })
            && enclosing_vertical;
        let (code, show) = match target {
            BoxTarget::Insert { class, .. } => (11, GroupShow::Insert { class }),
            BoxTarget::Vadjust { .. } => (11, GroupShow::Insert { class: 255 }),
            BoxTarget::Vcenter { spec } => (12, GroupShow::Vcenter { spec }),
            _ => {
                let code = match kind {
                    BoxKind::Vtop => 5,
                    BoxKind::Vbox => 4,
                    BoxKind::Hbox if adjusted => 3,
                    BoxKind::Hbox => 2,
                };
                let context = match target {
                    BoxTarget::Append { shift, .. } if shift != 0 => BoxContext::Shift {
                        amount: shift,
                        vertical: enclosing_vertical,
                    },
                    BoxTarget::Register { index, global, .. } => {
                        BoxContext::SetBox { index, global }
                    }
                    BoxTarget::Ship { .. } => BoxContext::Ship,
                    BoxTarget::Leader { kind, .. } => BoxContext::Leader(kind),
                    _ => BoxContext::Plain,
                };
                (
                    code,
                    GroupShow::Box {
                        context,
                        spec: target.spec(),
                        kind,
                        adjusted,
                    },
                )
            }
        };
        // A box set inside a formula holds text, not math; the formula stays
        // on its own level below until the box closes (tex.web:21883).
        self.push_group_with(
            Group::Box { target, kind },
            GroupInfo { code, line, show },
        );
    }

    /// `scan_box` (tex.web:21035): the next thing must make a box.  The
    /// scanner skips `\relax` first: `\setbox` after a rollback can see a
    /// `\color@vbox` that the rollback turned into `\relax`, followed by the
    /// real `\vbox`.
    fn scan_box(&mut self, target: BoxTarget) {
        let (token, span) = loop {
            let Some((token, span)) = self.ex.next_expanded_nonspace() else {
                self.diag(DiagnosticKind::BoxExpected);
                return;
            };
            if let Token::Cs(cs) = token {
                if matches!(self.ex.eqtb().get(cs), Meaning::Relax) {
                    continue;
                }
            }
            break (token, span);
        };
        let Token::Cs(cs) = token else {
            self.ex.push_back((token, span));
            self.diag(DiagnosticKind::BoxExpected);
            return;
        };
        match self.ex.eqtb().get(cs) {
            Meaning::Primitive(Primitive::Hbox) => self.make_box(BoxKind::Hbox, target),
            Meaning::Primitive(Primitive::Vbox) => self.make_box(BoxKind::Vbox, target),
            Meaning::Primitive(Primitive::Vtop) => self.make_box(BoxKind::Vtop, target),
            Meaning::Primitive(Primitive::Vsplit) => {
                if let Some(node) = self.do_vsplit() {
                    self.box_end(target, node);
                }
            }
            Meaning::Primitive(Primitive::Lastbox) => self.last_box(target),
            Meaning::Primitive(Primitive::Box) => self.insert_box(target, false),
            Meaning::Primitive(Primitive::Copy) => self.insert_box(target, true),
            // A rule after \leaders is scanned where it stands, with no mode
            // check: `\hbox{\leaders\hrule\hskip10pt}` is legal even though
            // `\hrule` is not in restricted horizontal mode (tex.web:21039).
            Meaning::Primitive(Primitive::Hrule) => {
                let node = if matches!(target, BoxTarget::Leader { .. }) {
                    Some(self.scan_rule(false, false))
                } else {
                    self.checked_rule(false, false)
                };
                if let Some(node) = node {
                    self.box_end(target, node);
                }
            }
            Meaning::Primitive(Primitive::Vrule) => {
                let node = if matches!(target, BoxTarget::Leader { .. }) {
                    Some(self.scan_rule(true, false))
                } else {
                    self.checked_rule(true, false)
                };
                if let Some(node) = node {
                    self.box_end(target, node);
                }
            }
            _ => {
                self.ex.push_back((token, span));
                self.diag(DiagnosticKind::BoxExpected);
            }
        }
    }

    /// `\vsplit<n> to <dimen>` (tex.web:20993): the top of `\box<n>` is
    /// split off and the rest stays in the register.
    ///
    /// The split-off part is packed at the height asked for, with
    /// `\splitmaxdepth` as the depth limit; the remainder is pruned of its
    /// leading glue and given `\splittopskip` before its first box
    /// (tex.web:19065).
    fn do_vsplit(&mut self) -> Option<Node> {
        let n = self.ex.scan_register();
        if !self.ex.scan_keyword(b"to") {
            self.diag(DiagnosticKind::MissingTo);
        }
        let height = self.ex.scan_dimen();
        let split_depth = self.ex.eqtb().dimen_par(DimenPar::SplitMaxDepth);
        let split_top = box_glue(self.ex.eqtb().glue_par(GluePar::SplitTopSkip));
        // `vsplit_init` (etex.ch:19054): every class loses its split marks
        // before the box is inspected, even when the split then fails.
        self.ex.eqtb_mut().clear_split_marks();
        let node = self.ex.eqtb().box_register(n).cloned()?;
        let Node::VList(v) = node else {
            self.diag(DiagnosticKind::VsplitNeedsVbox);
            return None;
        };
        let split = prelum_box::vert_break(&v.list, height, split_depth);
        let mut list = v.list;
        for &index in &split.infinite_shrink {
            if let Some(Node::Glue(glue)) = list.get_mut(index) {
                glue.shrink_order = Order::Normal;
            }
        }
        for _ in &split.infinite_shrink {
            self.report_split_infinite_shrink();
        }
        let at = split.at.min(list.len());
        // The marks of the head become \splitfirstmark and \splitbotmark
        // (tex.web:19090).
        // A kern's e-TeX subtype tag sits before it in our list; keep the
        // tag with its kern when the break falls between the two.
        let at = if at > 0
            && matches!(list.get(at), Some(Node::Kern(_)))
            && matches!(list.get(at - 1), Some(Node::Tag(_)))
        {
            at - 1
        } else {
            at
        };
        self.remember_split_marks(&list[..at]);
        let (rest, removed) =
            page::prune_page_top_saving_tagged(list.split_off(at), split_top);
        // The discards of the previous \vsplit are gone before this one
        // prunes its remainder, and this one's are saved when
        // \savingvdiscards is positive (etex.ch:2180, 2192).
        self.split_discards = if self.ex.eqtb().int_par(IntPar::SavingVdiscards) > 0 {
            removed
        } else {
            Vec::new()
        };
        // The remainder replaces the register; a box that was entirely
        // extracted leaves it void.
        let remainder = if rest.is_empty() {
            None
        } else {
            Some(Node::VList(VList::packed(
                rest,
                Target::Natural,
                prelum_box::MAX_DIMEN,
            )))
        };
        self.ex.eqtb_mut().replace_box_register(n, remainder);
        Some(Node::VList(VList::packed(
            list,
            Target::To(height),
            split_depth,
        )))
    }

    /// `Infinite glue shrinkage found in box being split` (tex.web:19020):
    /// an error normally, or a log-only note when `\ignoreprimitiveerror`
    /// has its first bit set (suppresserrors.ch).
    fn report_split_infinite_shrink(&mut self) {
        if self.ex.eqtb().int_par(IntPar::IgnorePrimitiveError) & 1 != 0 {
            self.write_log_only("ignored: Infinite glue shrinkage found in box being split");
        } else {
            self.diag(DiagnosticKind::InfiniteGlueShrinkageInSplit);
        }
    }

    /// \splitfirstmark and \splitbotmark, per class: the first and last
    /// mark in the part a \vsplit took (etex.ch:5849, 19088).
    fn remember_split_marks(&mut self, head: &[Node]) {
        let mut marks: BTreeMap<u16, (Vec<Spanned>, Vec<Spanned>)> = BTreeMap::new();
        for node in head {
            let Node::Mark(m) = node else {
                continue;
            };
            let text: Vec<Spanned> = m
                .text
                .iter()
                .map(|token| (*token, SourceSpan::SYNTHETIC))
                .collect();
            match marks.get_mut(&m.class) {
                Some((_, last)) => *last = text,
                None => {
                    marks.insert(m.class, (text.clone(), text));
                }
            }
        }
        // A head with no mark for a class leaves its split marks empty:
        // they describe the part that was cut off (tex.web:19090).
        self.ex.eqtb_mut().set_split_marks(&marks);
    }

    /// `\setbox<n>=`: the box is stored when its closing brace arrives.
    fn do_setbox(&mut self) {
        let n = self.ex.scan_register();
        self.maybe_equals();
        // `set_box_allowed` (tex.web:23189) is false while another prefixed
        // command runs: `do_assignments` sets it around every assignment, so
        // a `\setbox` between an alignment's `\cr}` and the `$$` of the
        // display is "Improper \setbox".
        if !self.set_box_allowed {
            self.diag(DiagnosticKind::ImproperSetbox);
            return;
        }
        let global = self.ex.take_global();
        self.scan_box(BoxTarget::Register {
            index: n,
            global,
            spec: Target::Natural,
        });
    }

    /// `\lastbox` (tex.web:20954): take the last box off the current list
    /// and use it as the box this command found.
    ///
    /// On the page (outer vertical mode) there is nothing to take: the page
    /// builder moves every contribution out of the current list as it is
    /// made, so `head=tail` holds and TeX answers "I usually can't take
    /// things from the current page" (tex.web:20970).  The boxes our
    /// `levels[0].list` holds are the page's, which `\lastbox` must not see.
    /// Inside a `\vbox` the current list is the box's own, and it takes the
    /// tail only when it is an hlist or a vlist.  Anything else leaves the
    /// box void, which matters for `\setbox0=\lastbox`: the register becomes
    /// empty.
    fn last_box(&mut self, target: BoxTarget) {
        if self.mode() == Mode::Vertical {
            self.diag(DiagnosticKind::LastboxFromPage);
            self.box_end_void(target);
            return;
        }
        match self.take_last_box() {
            Some(node) => self.box_end(target, node),
            None => self.box_end_void(target),
        }
    }

    /// Remove the last box from the current list, with its shift cleared
    /// (tex.web:20984).
    fn take_last_box(&mut self) -> Option<Node> {
        let mut node = {
            let level = self.levels.last_mut()?;
            let mut node = match level.list.last() {
                Some(Node::HList(_) | Node::VList(_)) => level.list.pop()?,
                _ => return None,
            };
            match &mut node {
                Node::HList(b) => b.shift = 0,
                Node::VList(b) => b.shift = 0,
                _ => {}
            }
            node
        };
        let _ = &mut node;
        let tail = self.levels.last().and_then(|level| level.list.last());
        let measure = tail_measure(tail);
        self.remember(measure);
        Some(node)
    }

    /// `box_end` with a null box: only a register is affected, and it
    /// becomes void (tex.web:20954, `box_end(null)`).
    fn box_end_void(&mut self, target: BoxTarget) {
        if let BoxTarget::Register { index, global, .. } = target {
            self.ex.eqtb_mut().set_box_register(index, None, global);
        }
    }

    /// `\box` and `\copy` (tex.web:20942): insert a register's box.  `\box`
    /// empties the register at the same level, which is not undone by a group.
    fn insert_box(&mut self, target: BoxTarget, copy: bool) {
        let n = self.ex.scan_register();
        let Some(node) = self.ex.eqtb().box_register(n).cloned() else {
            // `\box\a` and `\copy\a` of a void register still complete the
            // box specification: `\setbox\b=\box\a` makes `\b` void too
            // (tex.web:20954, `box_end(null)`).  Returning here left the
            // target as it was, which is how pgf's
            // `\setbox\tikz@figbox=\box\pgfutil@voidb@x` failed to clear
            // the picture box.
            self.box_end_void(target);
            return;
        };
        if !copy {
            self.ex.eqtb_mut().take_box_register(n);
        }
        self.box_end(target, node);
    }

    /// `\unhbox`, `\unhcopy`, `\unvbox` and `\unvcopy`: splice a box's
    /// list into the current one (unpackage, tex.web:21333).
    fn unbox(&mut self, kind: BoxKind, copy: bool, cs: Cs) {
        // The mode decides which list the box lands in.  In vertical mode
        // `\unhbox` is a horizontal command like a character: TeX puts the
        // token back and starts the paragraph, so `\everypar` runs before the
        // box is read (tex.web:21105).  In horizontal mode `\unvbox` ends
        // the paragraph first; TeX inserts the paragraph token in front of
        // the command, so the `\par` macro and its hooks run before the box
        // is unboxed in vertical mode (tex.web:21160).
        match (kind, self.mode()) {
            (BoxKind::Hbox, Mode::Vertical | Mode::InternalVertical) => {
                let span = self.ex.lexer().span();
                self.ex.push_back((Token::Cs(cs), span));
                self.new_graf(true);
                return;
            }
            (BoxKind::Vbox, Mode::Horizontal) => {
                let span = self.ex.lexer().span();
                let par = Token::Cs(self.ex.partoken());
                self.ex.push_back_all(vec![(par, span), (Token::Cs(cs), span)]);
                return;
            }
            // `head_for_vmode` in restricted horizontal mode (tex.web:21160,
            // 21164): `off_save` inserts the `}` that closes the \hbox and
            // reads \unvbox again in the enclosing mode, before the register
            // number is scanned (tex.web:21330).
            (BoxKind::Vbox, Mode::RestrictedHorizontal) => {
                let span = self.ex.lexer().span();
                self.off_save(Token::Cs(cs), span);
                return;
            }
            _ => {}
        }
        let n = self.ex.scan_register();
        let Some(boxed) = self.ex.eqtb().box_register(n) else {
            // A void register: the number is scanned and nothing else happens
            // (tex.web:21336).
            return;
        };
        // An `\hbox` cannot join a vertical list, nor a `\vbox` a horizontal
        // one, and a rule is neither kind of list (tex.web:21338).
        let fits = match boxed {
            Node::HList(_) => self.mode().is_horizontal(),
            Node::VList(_) => !self.mode().is_horizontal(),
            _ => false,
        };
        if !fits {
            self.diag(DiagnosticKind::IncompatibleList);
            return;
        }
        let node = if copy {
            self.ex.eqtb().box_register(n).cloned()
        } else {
            self.ex.eqtb_mut().take_box_register(n)
        };
        let Some(node) = node else {
            return;
        };
        let list = match node {
            Node::HList(b) => b.list,
            Node::VList(b) => b.list,
            _ => return,
        };
        // `unpackage` removes top-level margin kerns from the unboxed list
        // (pdftex.web:30181); a nested line box keeps its own.
        let list = prelum_par::strip_margin_kerns(list);
        // Splicing is not appending: no interline glue is added and
        // `\prevdepth` keeps the value the previous box set.  TeX links the
        // list with `tail_append` without calling `build_page`
        // (tex.web:21357), so on the page list the nodes wait for the next
        // command that does.
        if self.levels.len() == 1 && self.mode() == Mode::Vertical {
            for node in list {
                self.remember(tail_measure(Some(&node)));
                self.pending_contrib.push_back(node);
            }
            return;
        }
        for node in list {
            self.push_node(node);
        }
        if self.levels.len() == 1 && self.mode() == Mode::Vertical {
            self.build_page();
        }
    }

    /// `\pagediscards` and `\splitdiscards` (etex.ch:6320): an `\unvbox` of
    /// the list `\savingvdiscards` filled.  The list is handed over, so a
    /// second use finds nothing; an empty list is a no-op.
    fn unbox_discards(&mut self, which: SavedDiscards, cs: Cs) {
        let name = match which {
            SavedDiscards::Page => "pagediscards",
            SavedDiscards::Split => "splitdiscards",
        };
        // The command is an `\unvbox`, so in horizontal mode it ends the
        // paragraph and is read again in vertical mode (tex.web:21160);
        // inside an \hbox it is refused.
        match self.mode() {
            Mode::Horizontal => {
                let span = self.ex.lexer().span();
                let par = Token::Cs(self.ex.partoken());
                self.ex.push_back_all(vec![(par, span), (Token::Cs(cs), span)]);
                return;
            }
            Mode::RestrictedHorizontal => {
                self.cant_use_here(name);
                return;
            }
            _ => {}
        }
        let list = match which {
            SavedDiscards::Page => std::mem::take(&mut self.page_discards),
            SavedDiscards::Split => std::mem::take(&mut self.split_discards),
        };
        // Splicing, not appending: no interline glue.
        for node in list {
            self.push_node(node);
        }
        if self.levels.len() == 1 && self.mode() == Mode::Vertical {
            self.build_page();
        }
    }

    /// `\wd`, `\ht`, `\dp`: write one dimension of a box in a register.  A
    /// void register gets a void box first, so the value has a home.
    fn do_box_dimen(&mut self, which: BoxDim) {
        let n = self.ex.scan_register();
        self.maybe_equals();
        let value = self.ex.scan_dimen();
        let _ = self.ex.take_global();
        // `alter_box_dimen` (tex.web:23264): a void box stays void, and an
        // existing node is changed in place without a save entry.
        let Some(node) = self.ex.eqtb_mut().box_register_mut(n) else {
            return;
        };
        let dims = match node {
            Node::HList(b) => Some(&mut b.dims),
            Node::VList(b) => Some(&mut b.dims),
            Node::Rule(r) => Some(&mut r.dims),
            _ => None,
        };
        if let Some(dims) = dims {
            match which {
                BoxDim::Width => dims.width = value,
                BoxDim::Height => dims.height = value,
                BoxDim::Depth => dims.depth = value,
            }
        }
    }

    /// `\hrule` and `\vrule` as commands: a rule belongs to the mode that
    /// takes it, and the wrong mode is reported without scanning the rule
    /// (tex.web:20523).
    fn append_rule(&mut self, vrule: bool, cs: Cs, empty: bool) {
        // `vmode+vrule` (tex.web:21104) puts the \vrule back and starts a
        // paragraph.  It is read again once \everypar's tokens have run, so
        // scan_rule_spec sees `height`/`width`/`depth` and not those tokens.
        // Math mode and horizontal mode scan the rule where they stand.
        if vrule && matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        if let Some(node) = self.checked_rule(vrule, empty) {
            // `mmode+vrule` appends the rule to the mlist itself, not to a
            // node list: a math level's list of nodes is not the formula
            // (tex.web:20519).
            if self.math().is_some() {
                self.math_push(Item::Node(node));
            } else {
                self.push_node(node);
            }
            // A rule on a vertical list disables the baseline calculation
            // (tex.web:20519).  A rule in a formula is an mlist node and has
            // no vertical list to affect.
            if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
                self.ex
                    .eqtb_mut()
                    .set_dimen_par(DimenPar::Prevdepth, IGNORE_DEPTH, true);
            } else if self.mode().is_horizontal() {
                // hmode+vrule clears the space factor (tex.web:20521).
                self.set_space_factor(1000);
            }
        }
    }

    /// The mode check `append_rule` shares with `\setbox0=\hrule`.
    /// A `\vrule` in math or horizontal mode is scanned where it stands
    /// (tex.web:20519); the vertical case re-enters above.
    fn checked_rule(&mut self, vrule: bool, empty: bool) -> Option<Node> {
        if !vrule {
            match self.mode() {
                // A \hrule in a paragraph ends it first (tex.web:21157).
                Mode::Horizontal => self.end_graf(),
                // Inside an \hbox there is no paragraph to end.
                Mode::RestrictedHorizontal => {
                    self.cant_use_here("hrule");
                    return None;
                }
                _ => {}
            }
        }
        Some(self.scan_rule(vrule, empty))
    }

    /// `scan_rule_spec` (tex.web:9115): the defaults, then `width`, `height`
    /// and `depth` in any order.  A dimension the user did not give is
    /// running, which the page writer resolves against the enclosing box.
    fn scan_rule(&mut self, vrule: bool, empty: bool) -> Node {
        const DEFAULT_RULE: i32 = 26_214;
        let (mut width, mut height, mut depth) = if vrule {
            (DEFAULT_RULE, NULL_DIMEN, NULL_DIMEN)
        } else {
            (NULL_DIMEN, DEFAULT_RULE, 0)
        };
        loop {
            if self.ex.scan_keyword(b"width") {
                width = self.ex.scan_dimen();
            } else if self.ex.scan_keyword(b"height") {
                height = self.ex.scan_dimen();
            } else if self.ex.scan_keyword(b"depth") {
                depth = self.ex.scan_dimen();
            } else {
                break;
            }
        }
        if empty {
            Node::empty_rule(width, height, depth)
        } else {
            Node::rule(width, height, depth)
        }
    }

    /// `\hskip` and `\vskip`: glue in the mode it belongs to.  The mode is
    /// checked before the glue is scanned, as the case dispatch of
    /// `main_control` does (tex.web:20530).
    fn append_skip(&mut self, vskip: bool, cs: Cs) {
        if vskip {
            // Only a \vskip inside an \hbox is out of place; in a paragraph
            // the caller ended it first.
            if self.mode() == Mode::RestrictedHorizontal {
                self.cant_use_here("vskip");
                self.pending_leader = None;
                return;
            }
        } else if !self.mode().is_horizontal() {
            // A \hskip in vertical mode starts a paragraph (tex.web:21104).
            // TeX puts the token back first and reads it again once the
            // paragraph and the page builder's work are done, so the glue
            // is scanned from the document and not from whatever the output
            // routine left on the input.
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let glue = box_glue(self.ex.scan_glue());
        let node = self.leader_or_glue(glue);
        self.push_node(node);
    }

    /// The glue just scanned, or the leader node it completes.
    fn leader_or_glue(&mut self, glue: prelum_box::Glue) -> Node {
        match self.pending_leader.take() {
            Some((kind, leader)) => Node::leaders(kind, glue, leader),
            None => Node::glue(glue),
        }
    }

    /// \leaders, \cleaders and \xleaders (tex.web:20902): scan the box or
    /// rule that is to be repeated.  The glue that follows, scanned by the
    /// next command, decides how much room there is to fill with copies.
    fn leader_ship(&mut self, kind: LeaderKind) {
        self.scan_box(BoxTarget::Leader {
            kind,
            spec: Target::Natural,
        });
    }

    /// `\vadjust{...}` (tex.web:21191): vertical material written in a line.
    /// The group is set in internal vertical mode like a `\vbox`, and what
    /// it holds is spliced into the enclosing list when the line ends.
    fn do_vadjust(&mut self) {
        // \vadjust is allowed in both horizontal modes and in a formula,
        // and forbidden in the two vertical ones (tex.web:21191, 21195).
        // The material goes into the current list as an adjust node; hpack
        // moves it out when a line is packed, and in a restricted horizontal
        // list it simply stays.
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let name = "vadjust";
            self.diag(DiagnosticKind::CantUseInVerticalMode { name });
            return;
        }
        // `begin_insert_or_adjust` records the class before the brace
        // (tex.web:21212).
        let line = self.ex.lexer().line();
        if !self.scan_left_brace() {
            return;
        }
        self.push_level(Mode::InternalVertical, self.ex.lexer().line() as i32);
        self.ex.begin_group();
        // `begin_insert_or_adjust` calls `normal_paragraph` once the brace is
        // scanned and before the list is built (tex.web:21209), so the
        // paragraph shape belongs to the enclosing paragraph and a
        // `\looseness` is cleared *before* anything inside the braces runs.
        self.normal_paragraph();
        self.push_group_with(
            Group::Box {
                target: BoxTarget::Vadjust {
                    spec: Target::Natural,
                },
                kind: BoxKind::Vbox,
            },
            GroupInfo {
                code: 11,
                line,
                show: GroupShow::Insert { class: 255 },
            },
        );
    }

    /// `\ ` (ex_space, tex.web:5657): a normal inter-word space, whatever
    /// the space factor.  In vertical mode TeX ignores it, as it ignores any
    /// space, so it does not start a paragraph (append_normal_space,
    /// tex.web:20330).
    fn do_control_space(&mut self, cs: Cs) {
        // `\ ` is horizontal material, so in a vertical mode it starts a
        // paragraph with itself put back and is read again there
        // (tex.web:21105, `vmode+ex_space`).  Dropping the space instead --
        // which this did -- loses the word space and hides the paragraph.
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        // `hmode+ex_space,mmode+ex_space: goto append_normal_space`
        // (tex.web:20054): in a formula the control space is a scaled-point
        // glue node in the math list, not ignored like a plain space token.
        if self.math().is_some() {
            let glue = self.normal_space_glue();
            self.math_push(Item::Glue(glue));
            return;
        }
        if self.mode().is_horizontal() {
            // `hmode+ex_space` goes straight to `append_normal_space`
            // (tex.web:20054), ignoring the space factor.
            self.append_normal_space();
        }
    }

    /// `\ignorespaces` (tex.web:20384): skip the space tokens that follow,
    /// expanding as it looks, and leave the first token that is not a space
    /// for the main loop.
    ///
    /// TeX's loop is `repeat get_x_token until cur_cmd<>spacer`, and the
    /// token it stops on is then executed without being put back.  Reading
    /// with `next_expanded_spanned` and pushing the token back is the same
    /// thing here: the main loop reads it again and executes it.
    fn do_ignorespaces(&mut self) {
        while let Some((token, span)) = self.ex.next_expanded_spanned() {
            if !matches!(token, Token::Char(' ', Catcode::Space)) {
                // TeX stops on the token with `get_x_token` and executes it
                // without backing it up, so its macro context stays in the
                // input stack (tex.web:20384).
                self.pending_token = Some((token, span));
                return;
            }
        }
    }

    /// `\discretionary{pre}{post}{no}` (tex.web:21388): a place a line may
    /// break, with what goes before the break, what goes after it, and what
    /// stands in its place when no break is taken.
    ///
    /// The three groups are set in restricted horizontal mode, one at a time;
    /// the closing brace of one is the opening brace of the next, and the
    /// third appends the node (build_discretionary, tex.web:21412).
    fn do_discretionary(&mut self, cs: Cs) {
        // In a vertical mode it is horizontal material and starts a
        // paragraph, with the token put back so the braces are read after the
        // page builder has finished (tex.web:21104).  In a formula it is
        // built where it stands -- `mmode+discretionary` (tex.web:21394) --
        // so this must not fire for math mode: that would leave math mode
        // behind and the third list would look like an hlist of the text
        // font.
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let line = self.ex.lexer().line();
        if !self.scan_left_brace() {
            return;
        }
        self.push_level(Mode::RestrictedHorizontal, self.ex.lexer().line() as i32);
        self.ex.begin_group();
        self.push_group_with(
            Group::Disc {
                which: 0,
                pre: Vec::new(),
                post: Vec::new(),
            },
            GroupInfo {
                code: 10,
                line,
                show: GroupShow::Disc { which: 0 },
            },
        );
    }

    /// `\-` (`append_discretionary` with `cur_chr=1`, tex.web:21399): a
    /// discretionary whose pre-break list is the current font's hyphen
    /// character, so the hyphen is shown only when the line breaks there.
    fn do_explicit_hyphen(&mut self, cs: Cs) {
        if !self.mode().is_horizontal() {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        if self.personality() == prelum_input::Personality::LuaTeX {
            let language = self.normalized_language();
            let data = self.hyphen.language_data(language).clone();
            let pre = self
                .hyphen_glyph_for(data.pre_hyphen_char)
                .into_iter()
                .collect();
            let post = self
                .hyphen_glyph_for(data.post_hyphen_char)
                .into_iter()
                .collect();
            let penalty = self.lua_discretionary_penalty(true);
            self.push_node(Node::disc_penalized(pre, post, Vec::new(), penalty));
            return;
        }
        let pre = self.hyphen_glyph().into_iter().collect();
        self.push_node(Node::disc(pre, Vec::new(), Vec::new()));
    }

    /// LuaTeX's `\automaticdiscretionary`: the pre-break glyph is the
    /// language's `\preexhyphenchar` (or `\exhyphenchar`), the post-break
    /// glyph is `\postexhyphenchar`, and the no-break list carries the
    /// explicit hyphen character.
    fn do_automatic_discretionary(&mut self, cs: Cs) {
        if !self.mode().is_horizontal() {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let language = self.normalized_language();
        let data = self.hyphen.language_data(language).clone();
        let explicit_hyphen = i32::from(b'-');
        let pre_ch = if data.pre_exhyphen_char > 0 {
            data.pre_exhyphen_char
        } else {
            explicit_hyphen
        };
        let pre = self.hyphen_glyph_for(pre_ch).into_iter().collect();
        let post = self
            .hyphen_glyph_for(data.post_exhyphen_char)
            .into_iter()
            .collect();
        let replace = self
            .hyphen_glyph_for(explicit_hyphen)
            .into_iter()
            .collect();
        let penalty = self.lua_discretionary_penalty(false);
        self.push_node(Node::disc_penalized(pre, post, replace, penalty));
    }

    /// Select the fixed discretionary penalty from `\hyphenpenaltymode`
    /// (equivalents.h:set_automatic_disc_penalty/set_explicit_disc_penalty).
    fn lua_discretionary_penalty(&self, explicit: bool) -> i32 {
        let e = self.ex.eqtb();
        let mode = e.int_par(IntPar::Hyphenpenaltymode);
        let hyphen = e.int_par(IntPar::HyphenPenalty);
        let ex = e.int_par(IntPar::ExHyphenPenalty);
        let automatic = e.int_par(IntPar::Automatichyphenpenalty);
        let expl = e.int_par(IntPar::Explicithyphenpenalty);
        if explicit {
            match mode {
                0 | 3 | 7 => ex,
                1 | 2 | 8 => hyphen,
                4..=6 => expl,
                _ => ex,
            }
        } else {
            match mode {
                0 | 2 | 5 => ex,
                1 | 3 | 6 => hyphen,
                4 | 7 | 8 => automatic,
                _ => ex,
            }
        }
    }

    /// `\unkern` (remove_item, tex.web:21256): the tail node goes if it is a
    /// kern.  TeX also refuses when the tail is one of the nodes a
    /// discretionary put after itself; here those nodes are inside the
    /// discretionary, so the discretionary itself is the tail and is not a
    /// kern.
    fn do_unkern(&mut self) {
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        if !matches!(level.list.last(), Some(Node::Kern(_))) {
            return;
        }
        level.list.pop();
        if matches!(
            level.list.last(),
            Some(Node::Tag(crate::show::KERN_TAG_EXPLICIT | crate::show::KERN_TAG_ACCENT))
        ) {
            level.list.pop();
        }
        // `\lastkern` and `\lastskip` describe whatever the tail is now.
        let tail = tail_measure(level.list.last());
        self.remember(tail);
    }

    /// `\unpenalty` (`remove_item(penalty_node)`, tex.web:21256): the tail
    /// of the list goes if it is a penalty, and nothing happens otherwise.
    fn do_unpenalty(&mut self) {
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        if !matches!(level.list.last(), Some(Node::Penalty(_))) {
            return;
        }
        level.list.pop();
        let tail = tail_measure(level.list.last());
        self.remember(tail);
    }

    /// `\unskip` (tex.web:21256, `remove_item(glue_node)`): the tail of the
    /// list goes if it is glue, and nothing happens otherwise.
    fn do_unskip(&mut self) {
        let Some(level) = self.levels.last_mut() else {
            return;
        };
        if !matches!(level.list.last(), Some(Node::Glue(_))) {
            return;
        }
        level.list.pop();
        let tail = tail_measure(level.list.last());
        self.remember(tail);
    }

    /// `\parshape` (tex.web:23285): the indent and the width of each line,
    /// scanned as a count followed by that many dimension pairs.
    /// `\parshape=0` clears the shape.
    fn do_par_shape(&mut self) {
        self.maybe_equals();
        let n = self.ex.scan_int();
        let mut lines = Vec::new();
        for _ in 0..n.max(0) {
            let indent = self.ex.scan_dimen();
            let width = self.ex.scan_dimen();
            lines.push((indent, width));
        }
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_par_shape(lines, global);
    }

    /// `\/` (`ital_corr`, tex.web:21357): in horizontal mode, a kern as
    /// wide as the italic correction of the character before it, even when
    /// that correction is zero; in math mode, a zero kern whose correction
    /// is supplied later by the math list.  TeX reads the correction from
    /// the character most recently set, which is the tail of the list here.
    fn do_italic_correction(&mut self) {
        if self.mode() == Mode::Math {
            self.math_push(Item::Kern(0));
            return;
        }
        let Some(level) = self.levels.last() else {
            return;
        };
        let italic = match level.list.last() {
            Some(Node::Glyph(g)) => {
                let metrics = self.ex.eqtb().font(g.font).metrics.clone();
                match metrics.as_ref() {
                    Some(FontMetrics::OpenType(otf)) => char::from_u32(g.ch)
                        .and_then(|c| otf.glyph(c))
                        .and_then(|glyph| otf.glyph_info(glyph))
                        .map_or(0, |info| info.italic),
                    Some(FontMetrics::Tfm(_)) => metrics
                        .as_ref()
                        .and_then(|metrics| {
                            metrics.metrics().char_info(u16::try_from(g.ch).ok()?)
                        })
                        .map_or(0, |info| info.italic),
                    None => 0,
                }
            }
            Some(Node::Ligature(l)) => self
                .ex
                .eqtb()
                .font(l.font)
                .metrics
                .as_ref()
                .and_then(|metrics| {
                    metrics
                        .metrics()
                        .char_info(u16::try_from(l.ch).ok()?)
                })
                .map_or(0, |info| info.italic),
            Some(Node::Word(w)) => {
                let glyph = w.glyphs.last().map(|glyph| glyph.glyph);
                let metrics = self.ex.eqtb().font(w.font).metrics.clone();
                match (glyph, metrics.as_ref()) {
                    (Some(glyph), Some(FontMetrics::OpenType(otf))) => otf
                        .glyph_info(glyph)
                        .map_or(0, |info| info.italic),
                    _ => 0,
                }
            }
            _ => return,
        };
        let tag = if self.personality() == Personality::LuaTeX {
            crate::show::KERN_TAG_ITALIC
        } else {
            crate::show::KERN_TAG_EXPLICIT
        };
        self.push_kern_node(italic, Some(tag));
    }

    /// `\special{...}` (tex.web:13500): a whatsit for whatever reads the
    /// output.  The text is expanded now and rendered to the bytes the DVI
    /// writer puts in an `xxx` opcode.
    fn do_special(&mut self) {
        let tokens = self.ex.scan_tokens(true);
        let text = print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &tokens).into_bytes();
        self.append_whatsit(Node::special(text));
    }

    /// Put a whatsit where the current mode takes it.  In a formula it is an
    /// item of the mlist, as `\vrule` is: TeX appends the node to the list
    /// being built, and the mlist is the list being built (tex.web:20519).
    fn append_whatsit(&mut self, node: Node) {
        if self.math().is_some() {
            self.math_push(Item::Node(node));
        } else {
            self.push_node(node);
        }
    }

    /// `\pdfsavepos` (pdftex.web:35229): a whatsit that records where it
    /// sits.  The position is read when the page is shipped, because that is
    /// when the page's coordinates are final.
    fn do_save_pos(&mut self) {
        self.append_whatsit(Node::SavePos);
    }

    fn scan_pdf_tokens(&mut self, expand: bool) -> Vec<u8> {
        let tokens = self.ex.scan_tokens(expand);
        print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &tokens).into_bytes()
    }

    fn pdf_error(&mut self, primitive: &'static str, message: impl Into<String>) {
        self.diag(DiagnosticKind::PdfBackend {
            primitive,
            message: message.into(),
        });
    }

    fn scan_pdf_alt_rule(&mut self) -> (i32, i32, i32) {
        let (mut width, mut height, mut depth) = (0, 0, 0);
        loop {
            if self.ex.scan_keyword(b"width") {
                width = self.ex.scan_dimen();
            } else if self.ex.scan_keyword(b"height") {
                height = self.ex.scan_dimen();
            } else if self.ex.scan_keyword(b"depth") {
                depth = self.ex.scan_dimen();
            } else {
                return (width, height, depth);
            }
        }
    }

    fn scan_pdf_action(&mut self) {
        if self.ex.scan_keyword(b"user") {
            let _ = self.scan_pdf_tokens(true);
            return;
        }
        let is_goto = if self.ex.scan_keyword(b"goto") {
            true
        } else if self.ex.scan_keyword(b"thread") {
            false
        } else {
            self.pdf_error("scan_action", "action type missing");
            return;
        };
        let has_file = if self.ex.scan_keyword(b"file") {
            let _ = self.scan_pdf_tokens(true);
            true
        } else {
            false
        };
        if self.ex.scan_keyword(b"struct") {
            if !is_goto {
                self.pdf_error("scan_action", "only GoTo action can be used with struct");
            }
            if has_file || self.ex.scan_keyword(b"name") {
                let _ = self.scan_pdf_tokens(true);
            } else if self.ex.scan_keyword(b"num") {
                let _ = self.ex.scan_int();
            } else {
                self.pdf_error("scan_action", "identifier type missing");
            }
        }
        if self.ex.scan_keyword(b"page") {
            if !is_goto {
                self.pdf_error("scan_action", "only GoTo action can be used with page");
            }
            let _ = self.ex.scan_int();
            let _ = self.scan_pdf_tokens(true);
        } else if self.ex.scan_keyword(b"name") {
            let _ = self.scan_pdf_tokens(true);
        } else if self.ex.scan_keyword(b"num") {
            let _ = self.ex.scan_int();
        } else {
            self.pdf_error("scan_action", "identifier type missing");
        }
        if !self.ex.scan_keyword(b"newwindow") {
            let _ = self.ex.scan_keyword(b"nonewwindow");
        }
    }

    fn do_pdf_save(&mut self) {
        self.append_whatsit(Node::special(pdf_whatsit::save()));
    }

    fn do_pdf_restore(&mut self) {
        self.append_whatsit(Node::special(pdf_whatsit::restore()));
    }

    fn do_pdf_setmatrix(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.append_whatsit(Node::special(pdf_whatsit::set_matrix(&data)));
    }

    fn do_pdf_literal(&mut self) {
        let shipout = self.ex.scan_keyword(b"shipout");
        let mode = if self.ex.scan_keyword(b"direct") {
            LiteralMode::DirectAlways
        } else if self.ex.scan_keyword(b"page") {
            LiteralMode::DirectPage
        } else {
            LiteralMode::SetOrigin
        };
        let data = self.scan_pdf_tokens(!shipout);
        self.append_whatsit(Node::special(pdf_whatsit::literal(mode, &data)));
    }

    fn do_pdf_colorstack(&mut self) {
        let mut stack = self.ex.scan_int();
        let used = self.ex.eqtb().pdf().color_stacks.len() as i32;
        if stack < 0 || stack >= used {
            self.pdf_error("pdfcolorstack", "Unknown color stack number");
            stack = 0;
        }
        let command = if self.ex.scan_keyword(b"set") {
            Some(ColorStackCommand::Set)
        } else if self.ex.scan_keyword(b"push") {
            Some(ColorStackCommand::Push)
        } else if self.ex.scan_keyword(b"pop") {
            Some(ColorStackCommand::Pop)
        } else if self.ex.scan_keyword(b"current") {
            Some(ColorStackCommand::Current)
        } else {
            None
        };
        let Some(command) = command else {
            self.pdf_error("pdfcolorstack", "Color stack action is missing");
            return;
        };
        let data = if matches!(command, ColorStackCommand::Set | ColorStackCommand::Push) {
            self.scan_pdf_tokens(true)
        } else {
            Vec::new()
        };
        self.append_whatsit(Node::special(pdf_whatsit::colorstack(
            stack, command, &data,
        )));
    }

    fn do_pdf_dest(&mut self) {
        let mut descriptor = Vec::new();
        if self.ex.scan_keyword(b"struct") {
            let n = self.ex.scan_int();
            descriptor.extend_from_slice(format!("struct {n} ").as_bytes());
        }
        if self.ex.scan_keyword(b"num") {
            let n = self.ex.scan_int();
            descriptor.extend_from_slice(format!("num {n}").as_bytes());
        } else if self.ex.scan_keyword(b"name") {
            let data = self.scan_pdf_tokens(true);
            descriptor.extend_from_slice(b"name{");
            descriptor.extend_from_slice(&data);
            descriptor.push(b'}');
        } else {
            self.pdf_error("pdfdest", "identifier type missing");
        }
        descriptor.push(b' ');
        if self.ex.scan_keyword(b"xyz") {
            descriptor.extend_from_slice(b"xyz");
            if self.ex.scan_keyword(b"zoom") {
                let zoom = self.ex.scan_int();
                descriptor.extend_from_slice(format!(" zoom {zoom}").as_bytes());
            }
        } else if self.ex.scan_keyword(b"fitbh") {
            descriptor.extend_from_slice(b"fitbh");
        } else if self.ex.scan_keyword(b"fitbv") {
            descriptor.extend_from_slice(b"fitbv");
        } else if self.ex.scan_keyword(b"fitb") {
            descriptor.extend_from_slice(b"fitb");
        } else if self.ex.scan_keyword(b"fith") {
            descriptor.extend_from_slice(b"fith");
        } else if self.ex.scan_keyword(b"fitv") {
            descriptor.extend_from_slice(b"fitv");
        } else if self.ex.scan_keyword(b"fitr") {
            let _ = self.scan_pdf_alt_rule();
            descriptor.extend_from_slice(b"fitr");
        } else if self.ex.scan_keyword(b"fit") {
            descriptor.extend_from_slice(b"fit");
        } else {
            self.pdf_error("pdfdest", "destination type missing");
        }
        self.append_whatsit(Node::special(pdf_whatsit::dest(&descriptor)));
    }

    fn do_pdf_startlink(&mut self) {
        let _ = self.scan_pdf_alt_rule();
        if self.ex.scan_keyword(b"attr") {
            let _ = self.scan_pdf_tokens(true);
        }
        self.scan_pdf_action();
        let n = {
            let pdf = self.ex.eqtb_mut().pdf_mut();
            let n = pdf.new_obj();
            pdf.last_link = n;
            n
        };
        let _ = n;
    }

    fn do_pdf_endlink(&mut self) {}

    fn do_pdf_annot(&mut self) {
        if self.ex.scan_keyword(b"reserveobjnum") {
            let pdf = self.ex.eqtb_mut().pdf_mut();
            let n = pdf.new_obj();
            pdf.objects.insert(n, Vec::new());
            pdf.last_annot = n;
            return;
        }
        let mut k = -1;
        if self.ex.scan_keyword(b"useobjnum") {
            let requested = self.ex.scan_int();
            if requested > 0 && self.ex.eqtb().pdf().objects.contains_key(&requested) {
                k = requested;
            } else {
                self.pdf_error("pdfannot", "invalid object number");
            }
        }
        let k = if k >= 0 {
            k
        } else {
            let pdf = self.ex.eqtb_mut().pdf_mut();
            pdf.new_obj()
        };
        let _ = self.scan_pdf_alt_rule();
        let data = self.scan_pdf_tokens(true);
        let pdf = self.ex.eqtb_mut().pdf_mut();
        pdf.objects.insert(k, data);
        pdf.last_annot = k;
    }

    fn do_pdf_outline(&mut self) {
        if self.ex.scan_keyword(b"attr") {
            let _ = self.scan_pdf_tokens(true);
        }
        self.scan_pdf_action();
        if self.ex.scan_keyword(b"count") {
            let _ = self.ex.scan_int();
        }
        let _ = self.scan_pdf_tokens(true);
        let pdf = self.ex.eqtb_mut().pdf_mut();
        let _ = pdf.new_obj();
    }

    fn do_pdf_catalog(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.ex.eqtb_mut().pdf_mut().catalog.extend_from_slice(&data);
        if self.ex.scan_keyword(b"openaction") {
            self.scan_pdf_action();
        }
    }

    fn do_pdf_info(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.ex.eqtb_mut().pdf_mut().info.extend_from_slice(&data);
    }

    fn do_pdf_names(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.ex.eqtb_mut().pdf_mut().names.extend_from_slice(&data);
    }

    fn do_pdf_trailer(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.ex.eqtb_mut().pdf_mut().trailer.extend_from_slice(&data);
    }

    fn do_pdf_font_attr(&mut self) {
        let font = self.ex.scan_font_ident();
        let data = self.scan_pdf_tokens(true);
        if font != 0 {
            self.ex.eqtb_mut().pdf_mut().font_attrs.insert(font, data);
        }
    }

    fn do_pdf_include_chars(&mut self) {
        let font = self.ex.scan_font_ident();
        let data = self.scan_pdf_tokens(true);
        if font != 0 {
            let chars = self
                .ex
                .eqtb_mut()
                .pdf_mut()
                .included_chars
                .entry(font)
                .or_default();
            for &byte in &data {
                if !chars.contains(&byte) {
                    chars.push(byte);
                }
            }
        }
    }

    fn do_pdf_glyph_to_unicode(&mut self) {
        let code = self.scan_pdf_tokens(true);
        let unicode = self.scan_pdf_tokens(true);
        self.ex
            .eqtb_mut()
            .pdf_mut()
            .glyph_to_unicode
            .push((code, unicode));
    }

    fn do_pdf_no_builtin_tounicode(&mut self) {
        let font = self.ex.scan_font_ident();
        if font != 0 {
            self.ex
                .eqtb_mut()
                .pdf_mut()
                .no_builtin_tounicode
                .insert(font, true);
        }
    }

    fn do_pdf_space_font(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.ex.eqtb_mut().pdf_mut().space_font_name = data;
    }

    fn do_pdf_extension_marker(&mut self, extension: PdfExtension) {
        self.append_whatsit(Node::special(pdf_whatsit::extension(extension)));
    }

    fn do_pdf_snapy_comp(&mut self) {
        let ratio = self.ex.scan_int().clamp(0, 1000);
        self.do_pdf_extension_marker(PdfExtension::SnapYComp(ratio));
    }

    /// `\pdfmapfile` and `\pdfmapline` (`pdftex.web:35386`): add the lines of
    /// one map file or one map line to the runtime font map.  The host merges
    /// them after the run, as later entries replace earlier ones.  Leading
    /// `+`/`=` select the add/replace form `pdftexdir/mapfile.c` documents;
    /// `-` removes a `\pdfmapline` entry by its TeX font name.
    fn do_pdf_map(&mut self, line: bool) {
        let pdf_output = match self.personality() {
            Personality::LuaTeX => self.ex.eqtb().int_par(IntPar::Outputmode) > 0,
            _ => self.ex.eqtb().int_par(IntPar::Pdfoutput) > 0,
        };
        if !pdf_output {
            let primitive = if line { "pdfmapline" } else { "pdfmapfile" };
            self.pdf_error(primitive, "not allowed in DVI mode (\\pdfoutput <= 0)");
            return;
        }
        let data = self.scan_pdf_tokens(true);
        let text = String::from_utf8_lossy(&data).into_owned();
        let text = text.strip_prefix(' ').unwrap_or(&text);
        let (mode, rest) = if let Some(rest) = text.strip_prefix(['+', '=', '-']) {
            (text.as_bytes()[0], rest)
        } else {
            (b' ', text)
        };
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        if rest.is_empty() {
            return;
        }
        if line {
            if mode == b'-' {
                let name = rest.split_whitespace().next().unwrap_or("");
                if !name.is_empty() {
                    self.ex
                        .eqtb_mut()
                        .pdf_mut()
                        .map_lines
                        .retain(|entry| entry.split_whitespace().next() != Some(name));
                }
            } else {
                self.ex.eqtb_mut().pdf_mut().map_lines.push(rest.to_string());
            }
            return;
        }
        if mode == b'-' {
            return;
        }
        let name = rest.split(' ').next().unwrap_or("");
        if name.is_empty() {
            return;
        }
        let bytes = self
            .ex
            .file_source_mut()
            .and_then(|source| source.read(name));
        let Some(bytes) = bytes else {
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        self.ex
            .eqtb_mut()
            .pdf_mut()
            .map_lines
            .extend(text.lines().map(str::to_string));
    }

    fn do_pdf_trailer_id(&mut self) {
        let data = self.scan_pdf_tokens(true);
        self.ex.eqtb_mut().pdf_mut().trailer_id = data;
    }

    fn do_pdf_obj(&mut self) {
        if self.ex.scan_keyword(b"reserveobjnum") {
            let pdf = self.ex.eqtb_mut().pdf_mut();
            let n = pdf.new_obj();
            pdf.objects.insert(n, Vec::new());
            pdf.last_obj = n;
            return;
        }
        let mut k = -1;
        if self.ex.scan_keyword(b"useobjnum") {
            let requested = self.ex.scan_int();
            if requested > 0 && self.ex.eqtb().pdf().objects.contains_key(&requested) {
                k = requested;
            } else {
                self.pdf_error("pdfobj", "invalid object number");
                self.ex.eqtb_mut().pdf_mut().retval = -1;
            }
        }
        let k = if k >= 0 {
            k
        } else {
            let pdf = self.ex.eqtb_mut().pdf_mut();
            pdf.new_obj()
        };
        let is_stream = self.ex.scan_keyword(b"stream");
        let attr = if is_stream && self.ex.scan_keyword(b"attr") {
            Some(self.scan_pdf_tokens(true))
        } else {
            None
        };
        let is_file = self.ex.scan_keyword(b"file");
        let mut data = self.scan_pdf_tokens(true);
        if is_file {
            let Some(name) = std::str::from_utf8(&data).ok().map(str::to_string) else {
                self.pdf_error("pdfobj", "invalid file name");
                return;
            };
            if let Some(source) = self.ex.file_source_mut() {
                if let Some(bytes) = source.read(&name) {
                    data = bytes;
                } else {
                    self.pdf_error("pdfobj", format!("cannot open file {name}"));
                    return;
                }
            } else {
                data.clear();
            }
        }
        if is_stream {
            let stream_attr = attr.unwrap_or_default();
            let pdf = self.ex.eqtb_mut().pdf_mut();
            pdf.stream_objects.insert(k, stream_attr);
            pdf.objects.insert(k, data);
        } else {
            if is_file {
                if !data.is_empty() && !data.ends_with(b"\n") {
                    data.push(b'\n');
                }
            } else {
                data.push(b'\n');
            }
            let pdf = self.ex.eqtb_mut().pdf_mut();
            pdf.objects.insert(k, data);
        }
        let pdf = self.ex.eqtb_mut().pdf_mut();
        pdf.last_obj = k;
    }

    fn scan_pdf_box_spec(&mut self) {
        if self.ex.scan_keyword(b"mediabox")
            || self.ex.scan_keyword(b"cropbox")
            || self.ex.scan_keyword(b"bleedbox")
            || self.ex.scan_keyword(b"trimbox")
            || self.ex.scan_keyword(b"artbox")
        {
        }
    }

    fn do_pdf_ximage(&mut self) {
        let (width, height, depth) = self.scan_pdf_alt_rule();
        if self.ex.scan_keyword(b"attr") {
            let _ = self.scan_pdf_tokens(true);
        }
        let mut page = 1;
        if self.ex.scan_keyword(b"named") {
            let _ = self.scan_pdf_tokens(true);
        } else if self.ex.scan_keyword(b"page") {
            page = self.ex.scan_int().max(1);
        }
        if self.ex.scan_keyword(b"colorspace") {
            let _ = self.ex.scan_int();
        }
        self.scan_pdf_box_spec();
        let name = self.scan_pdf_tokens(true);
        let name_text = String::from_utf8_lossy(&name).into_owned();
        let data = match self.ex.file_source_mut() {
            Some(source) => match source.read(&name_text) {
                Some(bytes) => bytes,
                None => {
                    self.pdf_error("pdfximage", format!("cannot open image {name_text}"));
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        let kind = image::detect(&name_text, &data).unwrap_or(Kind::PNG);
        let info = image::info(kind, &data);
        let natural_w = info.map_or(0, |info| info.width);
        let natural_h = info.map_or(0, |info| info.height);
        let pages = info.map_or(1, |info| info.pages);
        let colordepth = info.map_or(8, |info| info.colordepth);
        let bbox = info.map_or([0; 4], |info| info.bbox);
        let (width, height, depth) = scale_ximage(
            width,
            height,
            depth,
            natural_w.max(1),
            natural_h.max(1),
        );
        let pdf = self.ex.eqtb_mut().pdf_mut();
        let k = pdf.new_obj();
        pdf.last_ximage = k;
        pdf.last_ximage_pages = pages;
        pdf.last_ximage_colordepth = colordepth;
        pdf.ximages.insert(
            k,
            crate::eqtb::PdfXImage {
                name,
                width,
                height,
                depth,
                page,
                data,
                mime: kind.mime(),
                pages,
                colordepth,
                bbox,
            },
        );
    }

    /// LuaTeX's `\luadef\cs<n>`: define `\cs` to call the Lua function
    /// number `n` (maincontrol.c:3394).  Without `\protected` the call is
    /// expandable (`lua_expandable_call_cmd`); with it the call runs as a
    /// command, which is what LaTeX's `\newprotectedluacmd` asks for.
    fn do_luadef(&mut self) {
        let global = self.ex.take_global();
        let protected = self.ex.take_protected();
        let Some(target) = self.ex.scan_definition_target() else {
            return;
        };
        self.maybe_equals();
        let id = self.ex.scan_int();
        self.ex
            .eqtb_mut()
            .set(target, Meaning::LuaCall { id, expandable: !protected }, global);
    }

    /// `\luafunctioncall<n>` / `\luabytecodecall<n>` (maincontrol.c:718).
    fn do_lua_function_call(&mut self, bytecode: bool) {
        let id = self.ex.scan_int();
        let valid = if bytecode {
            (0..=65_535).contains(&id)
        } else {
            id > 0
        };
        if !valid {
            let name = if bytecode {
                "luabytecodecall"
            } else {
                "luafunctioncall"
            };
            self.diag(DiagnosticKind::LuaError {
                message: format!("{name}: invalid number"),
            });
            return;
        }
        self.ex.run_lua_function(id, bytecode);
    }

    /// `\latelua`: scan the optional state name/register and the
    /// unexpanded code tokens; the code is expanded and run when the page is
    /// shipped out (maincontrol.c:684, luastuff.c:613).
    fn do_late_lua(&mut self) {
        self.ex.scan_lua_state();
        let tokens: Vec<Token> = self
            .ex
            .scan_tokens(false)
            .into_iter()
            .map(|(token, _)| token)
            .collect();
        self.append_whatsit(Node::write(show::LATE_LUA_CODE_STREAM, tokens));
    }

    fn do_late_lua_function(&mut self) {
        let id = self.ex.scan_int();
        if id <= 0 {
            self.diag(DiagnosticKind::LuaError {
                message: "lateluafunction: invalid number".to_string(),
            });
            return;
        }
        let tokens: Vec<Token> = id
            .to_string()
            .chars()
            .map(|ch| Token::Char(ch, Catcode::Other))
            .collect();
        self.append_whatsit(Node::write(show::LATE_LUA_FUNCTION_STREAM, tokens));
    }

    /// LuaTeX's `\leftghost`/`\rightghost` (maincontrol.c:run_char_ghost):
    /// read the next expanded character.  A ghost only takes part in
    /// inter-glyph kerning as the right member of a pair (for `\leftghost`),
    /// is never ligated or typeset, and is removed at the end of the kerning
    /// pass (font/luafont.c:do_handle_kerning).
    fn do_char_ghost(&mut self, cs: Cs, left: bool) {
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let Some((token, _span)) = self.ex.next_expanded_spanned() else {
            return;
        };
        let code = match token {
            Token::Char(c, Catcode::Letter | Catcode::Other) => Some(c as u32),
            Token::Cs(other) => match self.ex.eqtb().get(other) {
                Meaning::Char(c) => Some(c as u32),
                Meaning::CharToken { ch, cat: Catcode::Letter | Catcode::Other } => {
                    Some(ch as u32)
                }
                Meaning::Primitive(Primitive::Char) => Some(0),
                _ => None,
            },
            _ => None,
        };
        let Some(code) = code else {
            return;
        };
        let font = self.ex.eqtb().cur_font();
        let metrics = self.ex.eqtb().font(font).metrics.clone();
        let exists = match &metrics {
            Some(FontMetrics::Tfm(tfm)) => u16::try_from(code)
                .ok()
                .is_some_and(|code| tfm.char_exists(code)),
            Some(FontMetrics::OpenType(_)) => true,
            None => font == 0,
        };
        if !exists {
            return;
        }
        if left {
            let previous = self
                .levels
                .last()
                .and_then(|level| level.list.last())
                .and_then(|node| match node {
                    Node::Glyph(glyph) => Some((glyph.font, glyph.ch)),
                    Node::Ligature(ligature) => Some((ligature.font, ligature.ch)),
                    _ => None,
                });
            if let (Some((prev_font, prev_ch)), Some(FontMetrics::Tfm(tfm))) =
                (previous, &metrics)
            {
                if prev_font == font {
                    if let (Ok(lc), Ok(rc)) =
                        (u16::try_from(prev_ch), u16::try_from(code))
                    {
                        if let Some(width) =
                            prelum_font_tfm::word::kern_pair(tfm, lc, rc)
                        {
                            if width != 0 {
                                self.push_node(Node::Kern(width));
                            }
                        }
                    }
                }
            }
        }
        self.push_node(Node::Tag(prelum_box::GHOST_TAG));
    }

    /// Assign a local box, saving its old value for the enclosing group.
    fn set_local_box(&mut self, right: bool, value: Option<Node>) {
        let depth = self.groups.len();
        if right {
            if depth > 0
                && !self.local_right_box_saves.iter().any(|(d, _)| *d == depth)
            {
                let old = self.local_right_box.clone();
                self.local_right_box_saves.push((depth, old));
            }
            self.local_right_box = value;
        } else {
            if depth > 0
                && !self.local_left_box_saves.iter().any(|(d, _)| *d == depth)
            {
                let old = self.local_left_box.clone();
                self.local_left_box_saves.push((depth, old));
            }
            self.local_left_box = value;
        }
    }

    /// Restore local boxes saved by groups that have just closed.
    fn restore_local_boxes(&mut self) {
        let depth = self.groups.len();
        while self
            .local_left_box_saves
            .last()
            .is_some_and(|(d, _)| *d > depth)
        {
            if let Some((_, old)) = self.local_left_box_saves.pop() {
                self.local_left_box = old;
            }
        }
        while self
            .local_right_box_saves
            .last()
            .is_some_and(|(d, _)| *d > depth)
        {
            if let Some((_, old)) = self.local_right_box_saves.pop() {
                self.local_right_box = old;
            }
        }
    }

    /// LuaTeX's `\localleftbox`/`\localrightbox`: scan a braced box body
    /// in restricted horizontal mode and keep the packed box for paragraph
    /// lines (maincontrol.c:append_local_box, build_local_box).
    fn do_local_box(&mut self, right: bool) {
        let line = self.ex.lexer().line();
        if !self.scan_left_brace() {
            return;
        }
        self.push_level(Mode::RestrictedHorizontal, self.ex.lexer().line() as i32);
        self.ex.begin_group();
        self.push_group_with(
            Group::LocalBox { right },
            GroupInfo {
                code: 11,
                line,
                show: GroupShow::Simple,
            },
        );
    }

    /// LuaTeX's `\dviextension`: only `literal` and `lateliteral` produce a
    /// special here (extensions.c:do_extension_dvi).
    fn do_dvi_extension(&mut self) {
        if self.ex.scan_keyword(b"literal") {
            let _ = self.ex.scan_keyword(b"shipout");
            let data = self.scan_pdf_tokens(true);
            self.append_whatsit(Node::special(data));
        } else if self.ex.scan_keyword(b"lateliteral") {
            let data = self.scan_pdf_tokens(true);
            self.append_whatsit(Node::special(data));
        } else {
            self.pdf_error("dviextension", "unexpected use of \\dviextension");
        }
    }

    /// LuaTeX's `\pdfextension`: the keyword surface of the PDF backend
    /// (extensions.c:do_extension_pdf), routed to the existing handlers.
    fn do_pdf_extension(&mut self) {
        if self.ex.scan_keyword(b"literal") {
            let shipout = self.ex.scan_keyword(b"shipout");
            let mode = if self.ex.scan_keyword(b"direct") {
                LiteralMode::DirectAlways
            } else if self.ex.scan_keyword(b"page") {
                LiteralMode::DirectPage
            } else if self.ex.scan_keyword(b"text")
                || self.ex.scan_keyword(b"raw")
            {
                LiteralMode::DirectAlways
            } else {
                LiteralMode::SetOrigin
            };
            let data = self.scan_pdf_tokens(!shipout);
            self.append_whatsit(Node::special(pdf_whatsit::literal(mode, &data)));
        } else if self.ex.scan_keyword(b"lateliteral") {
            let data = self.scan_pdf_tokens(false);
            self.append_whatsit(Node::special(pdf_whatsit::literal(
                LiteralMode::SetOrigin,
                &data,
            )));
        } else if self.ex.scan_keyword(b"dest") {
            self.do_pdf_dest();
        } else if self.ex.scan_keyword(b"annot") {
            self.do_pdf_annot();
        } else if self.ex.scan_keyword(b"save") {
            self.do_pdf_save();
        } else if self.ex.scan_keyword(b"restore") {
            self.do_pdf_restore();
        } else if self.ex.scan_keyword(b"setmatrix") {
            self.do_pdf_setmatrix();
        } else if self.ex.scan_keyword(b"obj") {
            self.do_pdf_obj();
        } else if self.ex.scan_keyword(b"colorstack") {
            self.do_pdf_colorstack();
        } else if self.ex.scan_keyword(b"startlink") {
            self.do_pdf_startlink();
        } else if self.ex.scan_keyword(b"endlink") {
            self.do_pdf_endlink();
        } else if self.ex.scan_keyword(b"outline") {
            self.do_pdf_outline();
        } else if self.ex.scan_keyword(b"catalog") {
            self.do_pdf_catalog();
        } else if self.ex.scan_keyword(b"info") {
            self.do_pdf_info();
        } else if self.ex.scan_keyword(b"mapfile") {
            self.do_pdf_map(false);
        } else if self.ex.scan_keyword(b"mapline") {
            self.do_pdf_map(true);
        } else if self.ex.scan_keyword(b"refobj") {
            self.do_pdf_refobj();
        } else if self.ex.scan_keyword(b"xform") {
            self.do_pdf_xform();
        } else if self.ex.scan_keyword(b"refxform") {
            self.do_pdf_refxform();
        } else if self.ex.scan_keyword(b"snapy") {
            self.do_pdf_snapy();
        } else if self.ex.scan_keyword(b"fontattr") {
            self.do_pdf_font_attr();
        } else if self.ex.scan_keyword(b"names") {
            self.do_pdf_names();
        } else if self.ex.scan_keyword(b"trailer") {
            self.do_pdf_trailer();
        } else if self.ex.scan_keyword(b"linkstate") {
            let _ = self.ex.scan_int();
        } else if self.ex.scan_keyword(b"startthread") {
            self.do_pdf_thread(true);
        } else if self.ex.scan_keyword(b"thread") {
            self.do_pdf_thread(false);
        } else if self.ex.scan_keyword(b"glyphtounicode") {
            self.do_pdf_glyph_to_unicode();
        } else if self.ex.scan_keyword(b"endthread") {
            self.do_pdf_extension_marker(PdfExtension::EndThread);
        } else if self.ex.scan_keyword(b"includechars") {
            self.do_pdf_include_chars();
        } else {
            self.pdf_error("pdfextension", "unexpected use of \\pdfextension");
        }
    }

    /// LuaTeX's `\saveboxresource`: optional `type`, `attr`, `resources` and
    /// `margin` keywords, then a box register whose box is removed and kept
    /// as a reusable resource (pdfxform.c:scan_pdfxform).
    fn do_save_box_resource(&mut self) {
        if self.ex.scan_keyword(b"type") {
            let _ = self.ex.scan_int();
        }
        if self.ex.scan_keyword(b"attr") {
            let _ = self.scan_pdf_tokens(true);
        }
        if self.ex.scan_keyword(b"resources") {
            let _ = self.scan_pdf_tokens(true);
        }
        if self.ex.scan_keyword(b"margin") {
            let _ = self.ex.scan_int();
        }
        let n = self.ex.scan_int();
        let some_box = u16::try_from(n)
            .ok()
            .and_then(|n| self.ex.eqtb_mut().take_box_register(n));
        let Some(node) = some_box else {
            self.pdf_error("saveboxresource", "xforms cannot be used with a void box");
            return;
        };
        let k = self.ex.eqtb_mut().pdf_mut().new_obj();
        let pdf = self.ex.eqtb_mut().pdf_mut();
        pdf.box_resources.insert(k, node);
        pdf.last_xform = k;
    }

    /// LuaTeX's `\useboxresource`: aliases to the saved box's dimensions,
    /// optionally overriding them with `width`, `height` and `depth`
    /// (pdfxform.c:scan_pdfrefxform).
    fn do_use_box_resource(&mut self) {
        let (width, height, depth) = self.scan_pdf_alt_rule();
        let k = self.ex.scan_int();
        let Some(node) = self.ex.eqtb().pdf().box_resources.get(&k).cloned() else {
            self.pdf_error("useboxresource", "cannot find referenced object");
            return;
        };
        let dims = node.dims();
        let (width, height, depth) = if width == 0 && height == 0 && depth == 0 {
            (dims.width, dims.height, dims.depth)
        } else {
            scale_ximage(
                width,
                height,
                depth,
                dims.width.max(1),
                dims.height.max(1),
            )
        };
        let mut placed = node;
        placed.set_box_dims(Dimensions::new(width, height, depth));
        self.push_node(Node::Tag(prelum_box::BOX_RESOURCE_TAG));
        self.push_node(placed);
    }

    /// pdfTeX's `\pdfsnapy` (`pdftex.web:35215`): a snap node carrying a
    /// non-negative glue specification.
    fn do_pdf_snapy(&mut self) {
        let glue = box_glue(self.ex.scan_glue());
        if glue.width < 0 {
            self.pdf_error("pdfsnapy", "negative snap glue");
        }
        self.do_pdf_extension_marker(PdfExtension::SnapY(glue));
    }

    /// pdfTeX's `\pdfxform` (`pdftex.web:34410`): optional `attr` and
    /// `resources` keywords, then a box register whose box is stored as a
    /// reusable form object.
    fn do_pdf_xform(&mut self) {
        if self.ex.scan_keyword(b"attr") {
            let _ = self.scan_pdf_tokens(true);
        }
        if self.ex.scan_keyword(b"resources") {
            let _ = self.scan_pdf_tokens(true);
        }
        let n = self.ex.scan_int();
        let some_box = u16::try_from(n)
            .ok()
            .and_then(|n| self.ex.eqtb_mut().take_box_register(n));
        let Some(node) = some_box else {
            self.pdf_error("pdfxform", "\\pdfxform cannot be used with a void box");
            return;
        };
        let pdf = self.ex.eqtb_mut().pdf_mut();
        let k = pdf.new_obj();
        pdf.xform_count += 1;
        let name = pdf.xform_count;
        pdf.xform_names.insert(k, name);
        pdf.box_resources.insert(k, node);
        pdf.last_xform = k;
    }

    /// pdfTeX's `\pdfrefxform` (`pdftex.web:34441`): place a saved form with
    /// its recorded dimensions.
    fn do_pdf_refxform(&mut self) {
        let k = self.ex.scan_int();
        let Some(node) = self.ex.eqtb().pdf().box_resources.get(&k).cloned() else {
            self.pdf_error("pdfrefxform", "cannot find referenced object");
            return;
        };
        self.push_node(Node::Tag(prelum_box::PDF_REFXFORM_TAG));
        self.push_node(node);
    }

    /// pdfTeX's `\pdfrefobj` (`pdftex.web:34395`): reference the body of an
    /// object created by `\pdfobj`.
    fn do_pdf_refobj(&mut self) {
        let k = self.ex.scan_int();
        let Some(mut data) = self.ex.eqtb().pdf().objects.get(&k).cloned() else {
            self.pdf_error("pdfrefobj", "cannot find referenced object");
            return;
        };
        if !self.ex.eqtb().pdf().stream_objects.contains_key(&k) {
            while data.last() == Some(&b'\n') {
                data.pop();
            }
        }
        self.append_whatsit(Node::special(pdf_whatsit::ref_obj(&data)));
    }

    /// pdfTeX's `\pdfthread` and `\pdfstartthread` (`pdftex.web:35143`):
    /// `num <integer>` or `name <text>` identifies the thread.
    fn do_pdf_thread(&mut self, start: bool) {
        let primitive = if start {
            "pdfstartthread"
        } else {
            "pdfthread"
        };
        let (named, id) = if self.ex.scan_keyword(b"num") {
            let n = self.ex.scan_int();
            if n <= 0 {
                self.pdf_error(primitive, "num identifier must be positive");
            }
            (false, n.to_string().into_bytes())
        } else if self.ex.scan_keyword(b"name") {
            (true, self.scan_pdf_tokens(true))
        } else {
            self.pdf_error(primitive, "identifier type missing");
            return;
        };
        self.append_whatsit(Node::special(pdf_whatsit::thread(start, named, &id)));
    }

    fn do_end_local_control(&mut self) {
        if self.local_control_level > 0 {
            self.local_control_level -= 1;
        }
    }

    fn do_pdf_refximage(&mut self) {
        let k = self.ex.scan_int();
        let Some(ximage) = self.ex.eqtb().pdf().ximages.get(&k).cloned() else {
            self.pdf_error("pdfrefximage", "cannot find referenced object");
            return;
        };
        let kind = match ximage.mime {
            "image/png" => Kind::PNG,
            "image/jpeg" => Kind::JPEG,
            _ => Kind::PDF,
        };
        let special = image::encode(
            kind,
            ximage.width,
            ximage.height,
            ximage.depth,
            ximage.page,
            &ximage.name,
            &ximage.data,
        );
        let node = image_node(ximage.width, ximage.height, ximage.depth, special);
        self.append_whatsit(node);
    }

    fn do_xetex_picture(&mut self, is_pdf: bool) {
        let Some(name) = self.scan_file_name() else {
            self.diag(DiagnosticKind::MissingFileName);
            return;
        };
        let mut page = 1;
        if is_pdf {
            if self.ex.scan_keyword(b"page") {
                page = self.ex.scan_int().max(1);
            }
            if self.ex.scan_keyword(b"crop")
                || self.ex.scan_keyword(b"media")
                || self.ex.scan_keyword(b"bleed")
                || self.ex.scan_keyword(b"trim")
                || self.ex.scan_keyword(b"art")
            {
            }
        }
        let mut width_req = 0i32;
        let mut height_req = 0i32;
        let mut xscale = 1000i32;
        let mut yscale = 1000i32;
        loop {
            if self.ex.scan_keyword(b"scaled") {
                let value = self.ex.scan_int();
                xscale = value;
                yscale = value;
            } else if self.ex.scan_keyword(b"xscaled") {
                xscale = self.ex.scan_int();
            } else if self.ex.scan_keyword(b"yscaled") {
                yscale = self.ex.scan_int();
            } else if self.ex.scan_keyword(b"width") {
                width_req = self.ex.scan_dimen();
            } else if self.ex.scan_keyword(b"height") {
                height_req = self.ex.scan_dimen();
            } else if self.ex.scan_keyword(b"rotated") {
                let _ = self.ex.scan_int();
            } else {
                break;
            }
        }
        let data = match self.ex.file_source_mut() {
            Some(source) => match source.read(&name) {
                Some(bytes) => bytes,
                None => {
                    self.diag(DiagnosticKind::XeTeXImageError { name });
                    return;
                }
            },
            None => Vec::new(),
        };
        let kind = if is_pdf {
            Kind::PDF
        } else {
            // XeTeX reads the file's header: a picture it cannot decode is
            // "Unable to load picture or PDF file" (xetex.web:30725), not an
            // empty box.  `detect` returns None for a malformed BMP.
            let Some(kind) = image::detect(&name, &data) else {
                self.diag(DiagnosticKind::XeTeXImageError { name });
                return;
            };
            kind
        };
        let info = image::info(kind, &data);
        let natural_w = info.map_or(0, |info| info.width).max(1);
        let natural_h = info.map_or(0, |info| info.height).max(1);
        let mut width = f64::from(natural_w) * f64::from(xscale) / 1000.0;
        let mut height = f64::from(natural_h) * f64::from(yscale) / 1000.0;
        if width_req > 0 && height_req > 0 {
            width = f64::from(width_req);
            height = f64::from(height_req);
        } else if width_req > 0 {
            let factor = f64::from(width_req) / f64::from(natural_w);
            width = f64::from(width_req);
            height = f64::from(natural_h) * factor;
        } else if height_req > 0 {
            let factor = f64::from(height_req) / f64::from(natural_h);
            height = f64::from(height_req);
            width = f64::from(natural_w) * factor;
        }
        let width = width.round().clamp(0.0, f64::from(i32::MAX)) as i32;
        let height = height.round().clamp(0.0, f64::from(i32::MAX)) as i32;
        let special = image::encode(kind, width, height, 0, page, name.as_bytes(), &data);
        let node = image_node(width, height, 0, special);
        self.append_whatsit(node);
    }

    /// `\XeTeXglyph<number>` (xetex.web:30525): set one glyph of the
    /// current native font by glyph id, bypassing the cmap.
    fn do_xetex_glyph(&mut self, cs: Cs) {
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        if self.math().is_some() {
            self.cant_use_here("XeTeXglyph");
            return;
        }
        let font = self.ex.eqtb().cur_font();
        let otf = self
            .ex
            .eqtb()
            .font(font)
            .metrics
            .as_ref()
            .and_then(|metrics| metrics.open_type())
            .cloned();
        let Some(otf) = otf else {
            let name = String::from_utf8_lossy(&self.ex.eqtb().font(font).name).into_owned();
            self.diag(DiagnosticKind::XeTeXNotNativeFont { name });
            return;
        };
        let raw = self.ex.scan_int();
        let gid = if (0..=65_535).contains(&raw) {
            raw as u16
        } else {
            self.diag(DiagnosticKind::BadGlyphNumber(raw));
            0
        };
        let use_metrics = self
            .ex
            .eqtb()
            .int_par(IntPar::XeTeXuseGlyphMetrics)
            > 0;
        let (width, height, depth) = match otf.glyph_info(gid) {
            Some(info) if use_metrics => (info.width, info.height, info.depth),
            Some(info) => (info.width, otf.height_base(), otf.depth_base()),
            None if use_metrics => (0, 0, 0),
            None => (0, otf.height_base(), otf.depth_base()),
        };
        let node = Node::glyph(
            font,
            u32::from(gid),
            Dimensions::new(width, height, depth),
        );
        self.push_node(node);
    }

    fn do_pdf_font_expand(&mut self) {
        let f = self.ex.scan_font_ident();
        self.maybe_equals();
        let stretch = self.ex.scan_int().clamp(0, 1000);
        let shrink = self.ex.scan_int().clamp(0, 500);
        let step = self.ex.scan_int().clamp(0, 100);
        if step == 0 {
            self.pdf_error("pdffontexpand", "invalid step");
            return;
        }
        let stretch = stretch - stretch % step;
        let shrink = shrink - shrink % step;
        if stretch == 0 && shrink == 0 {
            self.pdf_error("pdffontexpand", "invalid limit(s)");
            return;
        }
        let auto = self.ex.scan_keyword(b"autoexpand");
        self.ex.eqtb_mut().pdf_mut().font_expansion.insert(
            f,
            crate::eqtb::FontExpansion {
                stretch,
                shrink,
                step,
                auto,
            },
        );
    }

    fn do_pdf_noligatures(&mut self) {
        let f = self.ex.scan_font_ident();
        self.ex.eqtb_mut().pdf_mut().no_ligatures.insert(f, true);
    }

    /// LuaTeX's `\ignoreligaturesinfont\font`: set the font's no-ligature
    /// flag; it takes no value (maincontrol.c:3360).
    fn do_ignore_ligatures(&mut self) {
        let f = self.ex.scan_font_ident();
        self.ex.eqtb_mut().pdf_mut().no_ligatures.insert(f, true);
    }

    /// `\mark{...}` (tex.web:21245): the text is scanned with expansion and
    /// travels with the page instead of being set.  In a paragraph it waits
    /// for `\par`, because a mark is not part of a line.
    fn do_mark(&mut self) {
        let text = self
            .ex
            .scan_tokens(true)
            .into_iter()
            .map(|(token, _)| token)
            .collect();
        // The mark joins the current list wherever it is written; a
        // paragraph line's marks are moved to the vertical list when the line
        // is packed (tex.web:12956).
        self.push_node(Node::mark(text));
    }

    /// LuaTeX's `\clearmarks<n>`: delete the current top, first, bot and
    /// split marks of class n (maincontrol.c:2002).
    fn do_clear_marks(&mut self) {
        let class = self.ex.scan_register();
        self.ex.eqtb_mut().clear_marks(class);
    }

    /// LuaTeX's `\setfontid<n>`: select a font by its font-table number,
    /// ignoring a number that names no font (maincontrol.c:3411).
    fn do_set_font_id(&mut self) {
        let n = self.ex.scan_int();
        if let Ok(id) = u16::try_from(n) {
            if usize::from(id) < self.ex.eqtb().font_count() {
                self.ex.eqtb_mut().set_cur_font(id);
            }
        }
    }

    /// `\marks<n>{...}` (etex.ch): the same text as `\mark`, in mark class
    /// `n`.  LaTeX's mark classes (`2e-left` and the like) are built on it.
    fn do_marks(&mut self) {
        // `make_mark` scans the class with `scan_register_num`
        // (etex.ch:21237), the same 0..32767 range as a register number.
        let class = self.ex.scan_register();
        let text = self
            .ex
            .scan_tokens(true)
            .into_iter()
            .map(|(token, _)| token)
            .collect();
        self.push_node(Node::mark_class(class, text));
    }

    /// `append_glue` for the infinite shorthands (tex.web:20596): the
    /// specification is fixed, so nothing is scanned.
    fn append_infinite_glue(&mut self, p: Primitive, cs: Cs) {
        // `unity` is 1pt, so `1fil` is one point of stretch of that order
        // (tex.web:3359).
        let (vskip, glue) = infinite_glue(p);
        // The mode rules are \vskip's and \hskip's.
        if vskip && self.mode() == Mode::Horizontal {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            let par = Token::Cs(self.ex.partoken());
            self.ex.push_tokens_as(
                vec![(par, SourceSpan::SYNTHETIC)],
                crate::expand::TokenListKind::Inserted,
            );
            return;
        }
        if vskip && self.mode() == Mode::RestrictedHorizontal {
            let span = self.ex.lexer().span();
            self.off_save(Token::Cs(cs), span);
            self.pending_leader = None;
            return;
        }
        if !vskip && !self.mode().is_horizontal() {
            // Put the token back before starting the paragraph, as \hskip
            // does: the glue is fixed, but the paragraph's own work and the
            // output routine run first (tex.web:21104).
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let node = self.leader_or_glue(glue);
        self.push_node(node);
    }

    /// `\kern`: a width with no stretch and no shrink, in either mode.
    fn append_kern(&mut self) {
        let width = self.ex.scan_dimen();
        self.push_kern_node(width, Some(crate::show::KERN_TAG_EXPLICIT));
    }

    /// `\penalty`: a number a line or page breaker may read.
    /// `insert_dollar_sign` (tex.web:20411): a math-only command appeared
    /// outside a formula.  The command goes back on the input with an
    /// inserted `$` in front of it, and the error is reported with the
    /// inserted token as the current context.
    fn insert_dollar_sign(&mut self, token: Token, span: SourceSpan) {
        self.ex.push_back((token, span));
        let dollar = Token::Char('$', Catcode::MathShift);
        self.ex.push_tokens_as(
            vec![(dollar, SourceSpan::SYNTHETIC)],
            crate::expand::TokenListKind::Inserted,
        );
        self.diag(DiagnosticKind::MissingMathShiftInserted);
    }

    fn append_penalty(&mut self) {
        let value = self.ex.scan_int();
        self.push_node(Node::penalty(value));
        if self.mode() == Mode::Vertical {
            self.build_page();
        }
    }

    /// `\noboundary` (tex.web:20047): the next character is set without the
    /// font's left boundary program.  The command reads the token after it,
    /// sets the flag when that token is a character, and puts it back so the
    /// main loop executes it, which is what TeX's `reswitch` does.
    fn do_noboundary(&mut self, cs: Cs) {
        // `vmode+no_boundary` (tex.web:21108): in vertical mode the command
        // starts a paragraph and is read again after `\everypar` has run.
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let Some(token) = self.ex.next_expanded() else {
            return;
        };
        // A character after \noboundary loses the font's left boundary, and
        // the token is then executed as it would have been (tex.web:20046).
        let character = match token {
            Token::Char(c, Catcode::Letter | Catcode::Other) => Some(c),
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Char(c) => Some(c),
                Meaning::Primitive(Primitive::Char) => Some('\u{0}'),
                _ => None,
            },
            _ => None,
        };
        if character.is_some() {
            self.cancel_boundary = true;
        }
        self.ex.push_back((token, SourceSpan::SYNTHETIC));
    }

    /// `\char`: a character given by number.  In vertical mode TeX starts a
    /// paragraph first (tex.web:21104).
    fn do_char(&mut self, cs: Cs) {
        // `mmode+char_given`: a `\char` in a formula is a math character,
        // not a glyph of the text font (tex.web:21940).
        if self.math().is_some() {
            let n = self.ex.scan_int();
            let c = self.ex.char_code(n);
            self.set_math_char(c);
            return;
        }
        // `vmode+char_num` (tex.web:21104): the number is not scanned until
        // the paragraph has started and `\everypar` has run.
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        let n = self.ex.scan_int();
        let c = self.ex.char_code(n);
        self.append_char(c);
    }

    // ------------------------------------------------------------
    // Paragraphs
    // ------------------------------------------------------------

    /// `new_graf` (tex.web:21117): start a paragraph.
    fn new_graf(&mut self, indented: bool) {
        // \parskip separates this paragraph from the one before it, except
        // at the very start of a \vbox (tex.web:21120).
        //
        // On the page it is appended first and costed afterwards: TeX puts it
        // on the contribution list with `tail_append` and builds the page only
        // once the paragraph has a nest of its own (tex.web:21128).  Letting
        // the append drive the page builder would fire a page whose output
        // routine then runs *below* the paragraph, and the routine's own
        // `\par` would end the document's paragraph -- leaving an empty line
        // at the top of the next page.
        if self.mode() == Mode::Vertical || !self.list().is_empty() {
            let g = self.ex.eqtb().glue_par(GluePar::ParSkip);
            let glue = Node::glue(box_glue(g).named(b"parskip"));
            // `tail_append(par_skip)` puts the glue on the contribution list;
            // the page is built after the paragraph's level exists
            // (tex.web:21125-21128).
            self.push_node(glue);
        }
        self.push_level(Mode::Horizontal, self.ex.lexer().line() as i32);
        // `new_graf` starts the paragraph's space factor at 1000 and freezes
        // the language and hyphenation minima for the whole paragraph
        // (tex.web:21121).
        self.set_space_factor(1000);
        let para_lang = self.normalized_language();
        let para_lhm = norm_min(self.ex.eqtb().int_par(IntPar::LeftHyphenMin));
        let para_rhm = norm_min(self.ex.eqtb().int_par(IntPar::RightHyphenMin));
        if let Some(level) = self.levels.last_mut() {
            level.para_lang = para_lang;
            level.para_lhm = para_lhm;
            level.para_rhm = para_rhm;
            level.clang = para_lang;
        }
        // TeX packs the hyphenation minima and the language into this
        // level's \prevgraf for line_break to read back (tex.web:21122).
        // This engine reads them from the parameters directly, so the value
        // stays zero, which is what \prevgraf reports while a paragraph is
        // open: it walks down to the nearest vertical level (tex.web:8505).
        if self.personality() == Personality::LuaTeX {
            self.push_node(Node::Tag(prelum_box::LOCAL_PAR_TAG));
        }
        if indented {
            // The indent is an empty box, so that it takes part in
            // justification like any other word (tex.web:21125).
            let width = self.ex.eqtb().dimen_par(DimenPar::ParIndent);
            let mut b = HList::default();
            b.dims.width = width;
            self.push_node(Node::HList(b));
        }
        // \everypar is read once the paragraph is under way, and its tokens
        // are expanded as if they had been written where the paragraph
        // starts (tex.web:21131).  A paragraph that \everypar starts gets
        // its own copy, which is why a list that begins another paragraph
        // runs again.
        let every_par = self.ex.eqtb().toks_par(ToksPar::EveryPar).to_vec();
        if !every_par.is_empty() {
            self.ex
                .push_tokens_as(every_par, crate::expand::TokenListKind::EveryPar);
        }
        // A paragraph that starts on the page level measures the glue that
        // was waiting for a box, so \pagetotal already includes the
        // \parskip it just appended (tex.web:21128).
        if self.levels.len() == 2 {
            // `if nest_ptr=1 then build_page` (tex.web:21128): the
            // contributions before the paragraph, then its \parskip, are
            // measured in list order.
            self.build_page();
            self.flush_page_pending();
        }
    }

    /// `end_graf` (tex.web:21178): the paragraph ends and its lines join the
    /// vertical list.  A paragraph with no content is dropped.
    fn end_graf(&mut self) {
        if self.mode() != Mode::Horizontal {
            return;
        }
        // A paragraph that never got material drops out even when LuaTeX's
        // local_paragraph node is sitting at its head.
        if self
            .list()
            .iter()
            .all(|node| matches!(node, Node::Tag(prelum_box::LOCAL_PAR_TAG)))
        {
            let _ = self.pop_level();
        } else {
            let _ = self.break_paragraph(false);
        }
        // `if LR_save<>null then begin flush_list(LR_save); LR_save:=null; end`
        // (etex.ch:2441): the LR stack a paragraph leaves open is cleared when
        // the paragraph ends, so it does not leak into the next paragraph.
        self.lr_stack.clear();
        // The shape belongs to the paragraph that just ended, so the next
        // one starts full width again (tex.web:20756).
        self.normal_paragraph();
        // `hmode+par_end`: `if mode=vmode then build_page` (tex.web:21158).
        if self.levels.len() == 1 && self.mode() == Mode::Vertical {
            self.build_page();
        }
    }

    /// `normal_paragraph` (tex.web:20756): the paragraph shape reverts to
    /// its defaults after every paragraph and inside every vertical list TeX
    /// builds for itself -- a \vbox, an insertion, the output routine.
    /// Those lists open their save level first, so the clearing is local and
    /// the enclosing shape comes back with the group.
    fn normal_paragraph(&mut self) {
        let e = self.ex.eqtb_mut();
        if e.int_par(IntPar::Looseness) != 0 {
            e.set_int_par(IntPar::Looseness, 0, false);
        }
        if e.dimen_par(DimenPar::HangIndent) != 0 {
            e.set_dimen_par(DimenPar::HangIndent, 0, false);
        }
        if e.int_par(IntPar::HangAfter) != 1 {
            e.set_int_par(IntPar::HangAfter, 1, false);
        }
        if !e.par_shape().is_empty() {
            e.set_par_shape(Vec::new(), false);
        }
        // e-TeX clears the interline penalty array with the paragraph
        // shape (etex.ch:2298), but not the other three.
        if !e.penalty_array(PenaltyArray::Interline).is_empty() {
            e.set_penalty_array(PenaltyArray::Interline, Vec::new(), false);
        }
    }

    /// The end of an `\output` routine: TeX ends the paragraph it may have
    /// left open, unwinds to the output group and keeps the routine's own
    /// list (tex.web:19920).  A routine that opened a group and never closed
    /// it is recovered the same way.
    ///
    /// What the routine contributed but did not ship is not thrown away: it
    /// goes after the insertions the fired page could not hold and before the
    /// contributions that were already waiting, so the routine can put
    /// material at the top of the next page (tex.web:19944).
    fn end_output_routine(&mut self) {
        // The closing brace of the routine has already resumed the page
        // builder; the synthetic terminator after it arrives when there is
        // no `output_group` left and has nothing to do.
        if !self.ex.eqtb().page().output_active && !matches!(self.groups.last(), Some(Group::Output)) {
            return;
        }
        if self.mode() == Mode::Horizontal
            && self.ex.eqtb().int_par(IntPar::PartokenContext) > 1
        {
            let span = self.ex.lexer().span();
            let par = Token::Cs(self.ex.partoken());
            let closing = Token::Cs(self.end_output);
            self.ex.push_back_all(vec![(par, span), (closing, span)]);
            return;
        }
        self.ex.eqtb_mut().page_mut().output_active = false;
        self.end_graf();
        // Whatever the routine left open inside its group is dropped.  Only
        // groups that own a nest level pop one: `{`/`\begingroup` are group
        // boundaries without a nest, and pairing every group with a level
        // would unwind the base level when an error left extra groups open.
        while !self.groups.is_empty() && !matches!(self.groups.last(), Some(Group::Output)) {
            let owns_level = matches!(
                self.groups.last(),
                Some(
                    Group::Math { .. }
                        | Group::MathChoice { .. }
                        | Group::Box { .. }
                        | Group::AlignNoAlign
                        | Group::Disc { .. }
                        | Group::Align
                )
            );
            self.pop_group();
            if owns_level {
                self.pop_level();
            }
            self.close_group();
        }
        let mut contributed = Vec::new();
        if matches!(self.groups.last(), Some(Group::Output)) {
            self.pop_group();
            if let Some(level) = self.pop_level() {
                contributed = level.list;
            }
            self.close_group();
        }
        for node in contributed.into_iter().rev() {
            self.resume.push_front(node);
        }
        // <Ensure that box 255 is empty after output> (tex.web:19966): the
        // routine was supposed to ship it.  Anything left is discarded, and
        // TeX says so.
        if self.ex.eqtb().box_register(255).is_some() {
            self.diag(DiagnosticKind::OutputRoutineDidNotUseAll);
            self.ex.eqtb_mut().set_box_register(255, None, true);
        }
        // The held-over insertions belonged to the page the routine just
        // handled (tex.web:19930).
        self.ex
            .eqtb_mut()
            .set_int_par(crate::eqtb::IntPar::InsertPenalties, 0, true);
        // The page's discards are done with once the routine has seen them
        // (etex.ch:2287); what resuming the page builder discards is the
        // next page's.
        self.page_discards.clear();
        // The closing brace ended the token list, but the synthetic guard
        // after it is still at its head.  TeX pops the list in
        // `<Resume the page builder...>` before the next page can fire;
        // consuming the guard here keeps the finished routine out of the
        // context of a page that fires while the builder resumes.
        if self.output_sentinel_pending() {
            let _ = self.ex.next_expanded();
        }
        self.resume_page_builder();
    }

    /// Whether the next token of the input stack is the guard that ends an
    /// output routine's token list.  Exhausted lists above it are skipped,
    /// as the lexer would skip them.
    fn output_sentinel_pending(&self) -> bool {
        for frame in self.ex.lexer().context_frames() {
            match frame {
                ContextFrame::Tokens { list, pos } => {
                    if let Some((token, _)) = list.get(pos) {
                        return *token == Token::Cs(self.end_output);
                    }
                }
                ContextFrame::File { .. } => return false,
            }
        }
        false
    }

    /// `line_break` (tex.web:16054) and `post_line_break` (tex.web:17260):
    /// The two dimensions hpack needs to mark an overfull box: the
    /// `\overfullrule` width and the `\hfuzz` that hides a small excess
    /// (tex.web:13132).
    fn overfull(&self) -> prelum_box::Overfull {
        prelum_box::Overfull {
            rule: self.ex.eqtb().dimen_par(DimenPar::OverfullRule),
            fuzz: self.ex.eqtb().dimen_par(DimenPar::HFuzz),
        }
    }

    /// The location suffix common_ending prints for a packing diagnostic
    /// (tex.web:13089).
    fn pack_context(&self, pack_begin_line: i32) -> String {
        let line = self.ex.lexer().line() as i32;
        if pack_begin_line > 0 {
            format!("in paragraph at lines {pack_begin_line}--{line}")
        } else {
            format!("detected at line {line}")
        }
    }

    /// e-TeX's hpack LR check (etex.ch:3954-3975): walk the line's direction
    /// nodes with a stack, turn an end that matches nothing into a zero kern,
    /// close what the line left open at its tail, and count missing
    /// (10000 each) and extra (1 each) problems.
    fn fix_line_lr(&mut self, nodes: &mut Vec<Node>) -> u32 {
        let mut stack: Vec<DirKind> = Vec::new();
        let mut problems = 0u32;
        let mut i = 0;
        while i < nodes.len() {
            let replace = match &nodes[i] {
                Node::Dir(
                    kind @ (DirKind::BeginL | DirKind::BeginR | DirKind::BeginM),
                ) => {
                    stack.push(*kind);
                    false
                }
                Node::Dir(kind @ (DirKind::EndL | DirKind::EndR | DirKind::EndM)) => {
                    let want = match kind {
                        DirKind::EndL => DirKind::BeginL,
                        DirKind::EndR => DirKind::BeginR,
                        _ => DirKind::BeginM,
                    };
                    if stack.last() == Some(&want) {
                        stack.pop();
                        false
                    } else {
                        if !matches!(kind, DirKind::EndM) {
                            problems += 1;
                        }
                        true
                    }
                }
                Node::Math(m) => {
                    if m.before {
                        stack.push(DirKind::BeginM);
                        false
                    } else if stack.last() == Some(&DirKind::BeginM) {
                        stack.pop();
                        false
                    } else {
                        true
                    }
                }
                _ => false,
            };
            if replace {
                nodes[i] = Node::Tag(crate::show::KERN_TAG_EXPLICIT);
                nodes.insert(i + 1, Node::kern(0));
                i += 1;
            }
            i += 1;
        }
        while let Some(open) = stack.pop() {
            let end = match open {
                DirKind::BeginL => DirKind::EndL,
                DirKind::BeginR => DirKind::EndR,
                _ => DirKind::EndM,
            };
            nodes.push(Node::Dir(end));
            problems += 10000;
        }
        problems
    }

    /// The overfull/underfull message hpack and vpackage print, including
    /// where the box came from (tex.web:13065-13320).  Every call also sets
    /// TeX's global `last_badness` (`\badness`), even when the box is
    /// within tolerance and nothing is printed.
    fn pack_warning_message(
        &mut self,
        vertical: bool,
        excess: i64,
        stretch: &[i64; 4],
        shrink: &[i64; 4],
        pack_begin_line: i32,
        has_list: bool,
    ) -> Option<String> {
        let kind = if vertical { "vbox" } else { "hbox" };
        let limit = self.ex.eqtb().int_par(if vertical {
            IntPar::VBadness
        } else {
            IntPar::HBadness
        });
        let fuzz = i64::from(self.ex.eqtb().dimen_par(if vertical {
            DimenPar::VFuzz
        } else {
            DimenPar::HFuzz
        }));
        // The highest order of infinity present, as hpack/vpackage choose it.
        let order = |totals: &[i64; 4]| (1..4).rev().find(|&i| totals[i] != 0).unwrap_or(0);
        let mut last_badness = 0i32;
        let mut base = None;
        if excess != 0 && has_list {
            if excess > 0 {
                if order(stretch) == 0 {
                    let b = badness(excess, stretch[0]);
                    last_badness = b;
                    if b > limit {
                        let word = if b > 100 { "Underfull" } else { "Loose" };
                        base = Some(format!("{word} \\{kind} (badness {b})"));
                    }
                }
            } else if order(shrink) == 0 {
                let need = -excess;
                let total = shrink[0];
                if total < need {
                    last_badness = 1_000_000;
                    let amount = need - total;
                    if amount > fuzz || limit < 100 {
                        let amount = i32::try_from(amount).unwrap_or(i32::MAX);
                        let what = if vertical { "too high" } else { "too wide" };
                        base = Some(format!(
                            "Overfull \\{kind} ({}pt {what})",
                            print_scaled(amount)
                        ));
                    }
                } else {
                    let b = badness(need, total);
                    last_badness = b;
                    if b > limit {
                        base = Some(format!("Tight \\{kind} (badness {b})"));
                    }
                }
            }
        }
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::Badness, last_badness, true);
        let base = base?;
        let line = self.ex.lexer().line() as i32;
        let context = if self.ex.eqtb().page().output_active {
            " has occurred while \\output is active".to_string()
        } else if pack_begin_line != 0 {
            let begin = pack_begin_line.abs();
            if vertical || pack_begin_line < 0 {
                format!(" in alignment at lines {begin}--{line}")
            } else {
                format!(" in paragraph at lines {begin}--{line}")
            }
        } else {
            format!(" detected at line {line}")
        };
        Some(format!("{base}{context}"))
    }

    /// The overfull/underfull report `hpack` prints as it packs a paragraph
    /// line (tex.web:13065-13150).  `pack_begin_line` is the line the
    /// paragraph began on, and `line` the one it ended on; TeX prints both.
    fn report_pack(&mut self, width: i32, line_box: &HList, pack_begin_line: i32) {
        let totals = hlist_totals(&line_box.list);
        let x = i64::from(width) - totals.width;
        if let Some(message) = self.pack_warning_message(
            false,
            x,
            &totals.stretch,
            &totals.shrink,
            pack_begin_line,
            !line_box.list.is_empty(),
        ) {
            self.report_box(message, line_box);
        }
    }

    /// Report a warning for a packed box: hpack prints its `short_display`
    /// before the dump, vpackage goes straight to the box dump.
    fn report_pack_node(&mut self, message: String, vertical: bool, node: &Node) {
        if vertical {
            self.write_line(&message);
            let dump = show::Printer::new(self.ex.lexer(), self.ex.eqtb()).box_dump(node);
            self.push_text(&dump);
            self.push_line_break();
        } else if let Node::HList(h) = node {
            self.report_box(message, h);
        } else {
            self.write_line(&message);
            let dump = show::Printer::new(self.ex.lexer(), self.ex.eqtb()).box_dump(node);
            self.push_text(&dump);
            self.push_line_break();
        }
    }

    /// The overfull/underfull `\halign` preamble warning: its box is the
    /// prototype list of `unset_node`s rather than a set of rows.
    fn report_alignment_preamble(
        &mut self,
        message: String,
        dims: Dimensions,
        list: &[Node],
    ) {
        self.write_line(&message);
        let short = show::short_display(self.ex.lexer(), self.ex.eqtb(), list);
        if !short.is_empty() {
            self.write_line(&short);
        }
        let dump =
            show::Printer::new(self.ex.lexer(), self.ex.eqtb()).alignment_dump(dims, list);
        self.push_text(&dump);
        self.push_line_break();
    }

    /// A packing warning: the message, `short_display` of the line, then the
    /// box itself (tex.web:13101-13102).
    fn report_box(&mut self, message: String, line_box: &HList) {
        self.write_line(&message);
        let short = show::short_display(self.ex.lexer(), self.ex.eqtb(), &line_box.list);
        if !short.is_empty() {
            self.write_line(&short);
        }
        let dump = show::Printer::new(self.ex.lexer(), self.ex.eqtb())
            .box_dump(&Node::HList(line_box.clone()));
        self.push_text(&dump);
        self.push_line_break();
    }

    /// cut the paragraph into lines and stack them.
    ///
    /// Returns where the last line box landed in the enclosing list, which is
    /// what a display needs to measure `\predisplaysize` (tex.web:21760).
    /// luaotfload's colour handler on a packed line: insert pdfcolorstack
    /// whatsits as the glyph font's colour changes.  Push enters a colour
    /// from none, set switches between colours, pop returns to none; a line
    /// ends with a pop when its last glyph was coloured.
    fn colorize_line_nodes(&self, nodes: &mut Vec<Node>) {
        let font_color = |font: u16| -> Option<String> {
            self.ex
                .eqtb()
                .font(font)
                .metrics
                .as_ref()
                .and_then(|metrics| metrics.open_type())
                .and_then(|otf| otf.color_rgb())
                .map(str::to_owned)
        };
        let mut out = Vec::with_capacity(nodes.len());
        let mut current: Option<String> = None;
        for node in nodes.drain(..) {
            let next = match &node {
                Node::Glyph(g) => Some(font_color(g.font)),
                Node::Word(w) => Some(font_color(w.font)),
                Node::Special(_) | Node::Write(_) | Node::SavePos => Some(None),
                _ => None,
            };
            if let Some(next) = next {
                if next != current {
                    match (&current, &next) {
                        (None, Some(color)) => {
                            out.push(Node::special(pdf_whatsit::colorstack(
                                0,
                                ColorStackCommand::Push,
                                color.as_bytes(),
                            )));
                        }
                        (Some(_), Some(color)) => {
                            out.push(Node::special(pdf_whatsit::colorstack(
                                0,
                                ColorStackCommand::Set,
                                color.as_bytes(),
                            )));
                        }
                        (Some(_), None) => {
                            out.push(Node::special(pdf_whatsit::colorstack(
                                0,
                                ColorStackCommand::Pop,
                                b"",
                            )));
                        }
                        (None, None) => {}
                    }
                    current = next;
                }
            }
            out.push(node);
        }
        if current.is_some() {
            out.push(Node::special(pdf_whatsit::colorstack(
                0,
                ColorStackCommand::Pop,
                b"",
            )));
        }
        *nodes = out;
    }

    fn break_paragraph(&mut self, display_widow: bool) -> Option<i32> {
        // The first line break of an iniTeX run packs the packed trie
        // (tex.web:17513); after it, saved hyph codes are in force.
        self.trie_not_ready = false;
        // `line_break` numbers the lines from `prev_graf+1` and leaves
        // `best_line-1` behind (tex.web:17272, 17283), so a paragraph that a
        // display interrupted keeps the lines the display counted: the value
        // is a running count, not just this segment's length.  The level's
        // own value is read before the pop, which restores the one the
        // enclosing level saved.
        let prev_graf = self.ex.eqtb().int_par(IntPar::PrevGraf);
        let level = self
            .pop_level()
            .expect("a paragraph level is always pushed");
        // `pack_begin_line:=mode_line` (tex.web:16057): the warning names the
        // line the paragraph began on.
        let pack_begin_line = level.line;
        let mut list = level.list;
        self.kern_lua_glyph_boundaries(&mut list);
        // `check_shrinkage` (tex.web:16281): a paragraph's glue may not have
        // infinite shrink, because that would let a line of any length fit.
        // TeX complains once and makes the shrink finite before breaking.
        let mut complained = false;
        for node in list.iter_mut() {
            if let Node::Glue(glue) = node {
                if glue.shrink_order != Order::Normal && glue.shrink != 0 {
                    if !complained {
                        self.diag(DiagnosticKind::InfiniteShrinkageInParagraph);
                        complained = true;
                    }
                    glue.shrink_order = Order::Normal;
                }
            }
        }
        let params = self.par_params();

        let mut lccode = [0u8; 256];
        for k in 0..=255u8 {
            lccode[usize::from(k)] = self.ex.eqtb().code(Code::Lower, k) as u8;
        }
        // e-TeX's `\savinghyphcodes`: `\patterns` may have kept the codes
        // that were in force when it ran, and they replace the current ones
        // (etex.ch:6289).
        let (language, left_min, right_min) =
            (level.para_lang, level.para_lhm, level.para_rhm);
        let metrics = ParagraphMetrics(self.ex.eqtb());
        let hyphenator = self.hyphen_glyph().map(|hyphen| prelum_par::Hyphenator {
            table: &self.hyphen,
            lccode: &lccode,
            language,
            left: left_min,
            right: right_min,
            hyphen,
            use_lua_hyphen_data: self.personality() == Personality::LuaTeX,
            metrics: Some(&metrics),
            reshape: Some(&metrics),
        });
        // The shape is copied out of the eqtb because packing the lines
        // needs the interpreter mutably.  It is one entry for the shape
        // LaTeX's lists set, so the copy is small.
        let shape_lines = self.ex.eqtb().par_shape().to_vec();
        let shape = prelum_par::Shape {
            lines: &shape_lines,
            hang_after: self.ex.eqtb().int_par(IntPar::HangAfter),
            hang_indent: self.ex.eqtb().dimen_par(DimenPar::HangIndent),
        };
        // LuaTeX prepends/appends the local boxes to every line; the line
        // breaker sees their width, so it must narrow each line's measure.
        let local_margins = self
            .local_left_box
            .as_ref()
            .map_or(0, |node| node.dims().width)
            .saturating_add(
                self.local_right_box
                    .as_ref()
                    .map_or(0, |node| node.dims().width),
            );
        let mut break_params = params;
        let mut break_shape_lines = shape_lines.clone();
        if local_margins != 0 {
            break_params.width = break_params.width.saturating_sub(local_margins);
            for (_, width) in &mut break_shape_lines {
                *width = width.saturating_sub(local_margins);
            }
        }
        let break_shape = prelum_par::Shape {
            lines: &break_shape_lines,
            hang_after: shape.hang_after,
            hang_indent: shape.hang_indent,
        };
        let looseness = self.ex.eqtb().int_par(IntPar::Looseness);
        let tracing_paragraphs =
            self.ex.eqtb().int_par(IntPar::TracingParagraphs) > 0;
        let protrude_level = self.ex.eqtb().int_par(IntPar::Pdfprotrudechars);
        let protrusion = FontProtrusion {
            eqtb: self.ex.eqtb(),
            line_breaking: protrude_level > 1,
        };
        let protrusion_ref = if protrude_level > 0 {
            Some(&protrusion as &dyn prelum_par::Protrusion)
        } else {
            None
        };
        let start_line = prev_graf.saturating_add(1).max(1);
        let (lines, lr_stack, trace, passes) = if tracing_paragraphs {
            let (lines, lr_stack, trace, passes) =
                prelum_par::break_lines_with_lr_looseness_from_traced_protrusion_passes(
                    &list,
                    &break_params,
                    break_shape,
                    hyphenator.as_ref(),
                    &self.lr_stack,
                    looseness,
                    start_line,
                    protrusion_ref,
                );
            (lines, lr_stack, Some(trace), passes)
        } else {
            let (lines, lr_stack, passes) =
                prelum_par::break_lines_with_lr_looseness_from_protrusion_passes(
                    &list,
                    &break_params,
                    break_shape,
                    hyphenator.as_ref(),
                    &self.lr_stack,
                    looseness,
                    start_line,
                    protrusion_ref,
                );
            (lines, lr_stack, None, passes)
        };
        self.lr_stack = lr_stack;
        if let Some(trace) = trace {
            for line in trace.lines() {
                self.write_line(line);
            }
        }
        // The glyphs made while reading the paragraph already warned once
        // (the first scanning pass); extra passes and line packing each
        // report the missing characters again in LuaTeX.
        self.warn_missing_in_scan(&list, passes.saturating_sub(1));

        let count = lines.len();
        // \prevgraf is the number of lines the paragraph made, and it
        // belongs to the list the lines went to: line_break pops the
        // paragraph before post_line_break sets it (tex.web:16088,
        // 17283).
        self.ex.eqtb_mut().set_int_par(
            IntPar::PrevGraf,
            i32::try_from(count)
                .unwrap_or(i32::MAX)
                .saturating_add(prev_graf),
            true,
        );
        let quad = self
            .ex
            .eqtb()
            .font(self.ex.eqtb().cur_font())
            .params
            .get(5)
            .copied()
            .unwrap_or(0);
        let mut last_line = None;
        for (i, line) in lines.into_iter().enumerate() {
            // Each line is packed to its own width and shifted right by its
            // own indent (tex.web:17433); with no shape both come from
            // \hsize and zero.
            let (indent, width) = shape.at(i as i32 + 1, params.width);
            let mut line_nodes = line.nodes;
            strip_ghost_tags(&mut line_nodes);
            if let Some(left) = &self.local_left_box {
                line_nodes.insert(0, left.clone());
            }
            if let Some(right) = &self.local_right_box {
                line_nodes.push(right.clone());
            }
            let lr_problems = if params.text_direction {
                self.fix_line_lr(&mut line_nodes)
            } else {
                0
            };
            self.colorize_line_nodes(&mut line_nodes);
            self.warn_missing_in_scan(&line_nodes, 1);
            let (mut line_box, hoisted) =
                HList::packed_detaching(line_nodes, Target::To(width), self.overfull());
            if lr_problems > 0 {
                let missing = lr_problems / 10000;
                let extra = lr_problems % 10000;
                let message = format!(
                    "\\endL or \\endR problem ({missing} missing, {extra} extra) {}",
                    self.pack_context(pack_begin_line)
                );
                self.report_box(message, &line_box);
            }
            self.report_pack(width, &line_box, pack_begin_line);
            line_box.shift = indent;
            // `\predisplaysize` needs the natural width of the final line
            // (`just_box`), which includes its shift and two quads
            // (tex.web:21781).  Measure the packed line before it leaves for
            // the contribution list: at the outermost level `push_node`
            // queues it as a page contribution, so it is no longer in
            // `self.list()` afterwards.
            if i + 1 == count {
                last_line = Some(natural_width(&line_box, quad));
            }
            self.append_to_vlist(Node::HList(line_box));
            // The insertions, marks and adjustments the line held follow it
            // on the vertical list, without interline glue of their own
            // (tex.web:17415).  Glue among them is measured at once, as TeX
            // adds it to the page total when it is contributed.
            let spliced = !hoisted.is_empty();
            for node in hoisted {
                self.push_node(node);
            }
            if spliced {
                self.flush_page_pending();
            }
            // The penalty between two lines: \interlinepenalty, plus
            // \clubpenalty on the first line, \widowpenalty before the last
            // and \brokenpenalty after a hyphen (tex.web:17449).
            if i + 1 < count {
                // e-TeX's penalty arrays replace the scalars entry by entry
                // (etex.ch:1985): the interline array by the line number,
                // the club array by the line number in the paragraph, and
                // the widow array by the lines still to come.
                let local_no = (i + 1) as i32;
                // `cur_line` in `post_line_break` is the paragraph-global
                // line number (`prev_graf` counts the lines before a display,
                // e.g.), while the club index is local (etex.ch:1985).
                let cur_line = prev_graf.saturating_add(local_no);
                let total = count as i32;
                let best_line = prev_graf.saturating_add(total).saturating_add(1);
                let e = self.ex.eqtb();
                let pick = |arr: &[i32], r: i32| -> Option<i32> {
                    if arr.is_empty() {
                        None
                    } else {
                        Some(arr[(r.min(arr.len() as i32) - 1) as usize])
                    }
                };
                let mut pen = match pick(e.penalty_array(PenaltyArray::Interline), cur_line) {
                    Some(v) => v,
                    None => e.int_par(IntPar::InterLinePenalty),
                };
                match pick(e.penalty_array(PenaltyArray::Club), local_no) {
                    Some(v) => pen += v,
                    None => {
                        if i == 0 {
                            pen += e.int_par(IntPar::ClubPenalty);
                        }
                    }
                }
                let widow_r = best_line - cur_line - 1;
                // e-TeX's `line_break(d)` (etex.ch:1822): a partial paragraph
                // cut off by a display uses the display widow array (and
                // scalar) for the penalty before its final line
                // (etex.ch:1999-2008).
                let (widow_array, widow_scalar) = if display_widow {
                    (
                        PenaltyArray::DisplayWidow,
                        IntPar::DisplayWidowPenalty,
                    )
                } else {
                    (PenaltyArray::Widow, IntPar::WidowPenalty)
                };
                match pick(e.penalty_array(widow_array), widow_r) {
                    Some(v) => pen += v,
                    None => {
                        if i + 2 == count {
                            pen += e.int_par(widow_scalar);
                        }
                    }
                }
                if line.hyphenated {
                    pen += e.int_par(IntPar::BrokenPenalty);
                }
                if pen != 0 {
                    self.push_node(Node::penalty(pen));
                }
            }
        }
        last_line
    }

    /// The paragraph parameters `line_break` reads.
    fn par_params(&self) -> prelum_par::Params {
        let e = self.ex.eqtb();
        prelum_par::Params {
            width: e.dimen_par(DimenPar::HSize),
            par_fillskip: box_glue(e.glue_par(GluePar::ParFillSkip)).named(b"parfillskip"),
            left_skip: box_glue(e.glue_par(GluePar::LeftSkip)).named(b"leftskip"),
            right_skip: box_glue(e.glue_par(GluePar::RightSkip)).named(b"rightskip"),
            pretolerance: e.int_par(IntPar::Pretolerance),
            tolerance: e.int_par(IntPar::Tolerance),
            line_penalty: e.int_par(IntPar::LinePenalty),
            hyphen_penalty: e.int_par(IntPar::HyphenPenalty),
            ex_hyphen_penalty: e.int_par(IntPar::ExHyphenPenalty),
            adj_demerits: e.int_par(IntPar::AdjDemerits),
            double_hyphen_demerits: e.int_par(IntPar::DoubleHyphenDemerits),
            final_hyphen_demerits: e.int_par(IntPar::FinalHyphenDemerits),
            emergency_stretch: e.dimen_par(DimenPar::EmergencyStretch),
            last_line_fit: e.int_par(IntPar::LastLineFit),
            text_direction: e.int_par(IntPar::TeXXeTstate) > 0,
        }
    }

    /// The glyph a hyphen break inserts: `\hyphenchar` of the current font,
    /// or nothing when it is negative or the font has no such character
    /// (tex.web:17558).
    /// Pair kerning between two adjacent LuaTeX glyph nodes that were
    /// shaped in separate runs (for instance the body of `\accent` and the
    /// following token).  HarfBuzz shapes a whole run of glyph nodes at
    /// once, so a kern crosses those run boundaries.
    fn lua_pair_kern(&self, font: u16, first: u32, second: u32) -> Option<prelum_box::Scaled> {
        let (Some(a), Some(b)) = (char::from_u32(first), char::from_u32(second)) else {
            return None;
        };
        let eqtb = self.ex.eqtb();
        let Some(FontMetrics::OpenType(otf)) = eqtb.font(font).metrics.as_ref() else {
            return None;
        };
        let glyph_a = otf.glyph(a)?;
        let glyph_b = otf.glyph(b)?;
        let shaped = crate::interp::lig::shape_native(otf, &[first, second]);
        if shaped.glyphs.len() != 2
            || shaped.glyphs[0].glyph != glyph_a
            || shaped.glyphs[1].glyph != glyph_b
        {
            return None;
        }
        let upem = f64::from(otf.font().units_per_em());
        let size = f64::from(otf.size_scaled());
        if size <= 0.0 || !otf.is_lua_scaling() {
            return None;
        }
        let advance_units =
            (f64::from(shaped.glyphs[0].advance) * upem / size).round() as i32;
        let width_units = otf.font().advance(glyph_a)?;
        (advance_units != width_units)
            .then(|| otf.scale_units(advance_units - width_units))
    }

    /// Apply kerning across adjacent LuaTeX glyph nodes that were shaped as
    /// separate words (LuaTeX's shaper processes the whole contiguous run).
    fn kern_lua_glyph_boundaries(&self, nodes: &mut Vec<Node>) {
        if self.personality() != Personality::LuaTeX {
            return;
        }
        let mut i = 0;
        while i + 1 < nodes.len() {
            let pair = match &nodes[i] {
                Node::Glyph(a) => {
                    let mut j = i + 1;
                    while j < nodes.len()
                        && matches!(nodes[j], Node::Tag(tag) if tag & 0xff00_0000 == 0x4c00_0000)
                    {
                        j += 1;
                    }
                    match nodes.get(j) {
                        Some(Node::Glyph(b)) if a.font == b.font => {
                            Some((j, a.font, a.ch, b.ch))
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some((j, font, first, second)) = pair {
                if let Some(kern) = self.lua_pair_kern(font, first, second) {
                    nodes.insert(j, Node::Kern(kern));
                    nodes.insert(j, Node::Tag(crate::show::KERN_TAG_FONT));
                    i = j + 2;
                    continue;
                }
            }
            i += 1;
        }
    }

    fn hyphen_glyph(&self) -> Option<Node> {
        let e = self.ex.eqtb();
        let font = e.cur_font();
        let ch = e.font(font).hyphen_char;
        self.hyphen_glyph_for(ch)
    }

    /// A glyph node for a character in the current font, used for LuaTeX's
    /// per-language hyphen characters.
    fn hyphen_glyph_for(&self, ch: i32) -> Option<Node> {
        let e = self.ex.eqtb();
        let font = e.cur_font();
        if !(0..=255).contains(&ch) {
            return None;
        }
        let code = u32::from(u8::try_from(ch).ok()?);
        let metrics = e.font(font).metrics.as_ref()?;
        let info = match metrics {
            FontMetrics::Tfm(_) => {
                u16::try_from(code).ok().and_then(|c| metrics.metrics().char_info(c))?
            }
            FontMetrics::OpenType(otf) => {
                let glyph = char::from_u32(code).and_then(|c| otf.glyph(c))?;
                otf.glyph_info(glyph)?
            }
        };
        Some(Node::glyph(
            font,
            code,
            Dimensions::new(info.width, info.height, info.depth),
        ))
    }

    /// `append_to_vlist` (tex.web:13310): put a box on a vertical list, with
    /// the glue that keeps its baseline \baselineskip from the one before.
    fn append_to_vlist(&mut self, node: Node) {
        let prev = self.ex.eqtb().dimen_par(DimenPar::Prevdepth);
        let depth = node.dims().depth;
        if prev > IGNORE_DEPTH {
            let baseline = self.ex.eqtb().glue_par(GluePar::BaselineSkip);
            let d = baseline.width - prev - node.dims().height;
            let limit = self.ex.eqtb().dimen_par(DimenPar::LineSkipLimit);
            let glue = if d < limit {
                box_glue(self.ex.eqtb().glue_par(GluePar::LineSkip)).named(b"lineskip")
            } else {
                let mut g = box_glue(baseline).named(b"baselineskip");
                g.width = d;
                g
            };
            // TeX links the glue and the box into the list and sets
            // \prevdepth before it calls build_page (tex.web:20896), so a page
            // that fires at the glue above leaves the box on the contribution
            // list, where the next page takes it.  Driving the page builder
            // from the glue alone would put the box in the output routine's
            // nest, and the routine's own \prevdepth would then be the box's
            // depth instead of "ignored".
            self.ex
                .eqtb_mut()
                .set_dimen_par(DimenPar::Prevdepth, depth, true);
            let active = self.ex.eqtb().page().output_active;
            self.push_node(Node::glue(glue));
            if !active && self.ex.eqtb().page().output_active {
                self.resume.push_back(node);
                return;
            }
            self.push_node(node);
            return;
        }
        self.ex
            .eqtb_mut()
            .set_dimen_par(DimenPar::Prevdepth, depth, true);
        self.push_node(node);
    }

    /// The token a character copied by `\let` stands for.  TeX's scanners
    /// read through `get_x_token`, which hands them the character command, so
    /// `\let\x=b` makes `\x` a letter inside `\patterns` too.
    fn char_token(&self, token: Token) -> Token {
        match token {
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::CharToken { ch, cat } => Token::Char(ch, cat),
                _ => token,
            },
            other => other,
        }
    }

    /// The language `\patterns` and `\hyphenation` work on: set_cur_lang
    /// maps a value outside 1..=255 to 0 (tex.web:18257).
    fn cur_lang(&self) -> u8 {
        match self.ex.eqtb().int_par(IntPar::Language) {
            n if (1..=255).contains(&n) => n as u8,
            _ => 0,
        }
    }

    /// `\patterns`: enter the patterns of the current language into the trie
    /// (tex.web:18727).
    ///
    /// The scanner reads expanded tokens, so a macro or `\the` contributes its
    /// characters.  A digit is a value unless the previous character was a
    /// digit, which is how digit_sensed lets `a12` mean "a, then the letter
    /// 1" (tex.web:18773).
    fn do_patterns(&mut self) {
        let language = self.cur_lang();
        if !self.scan_left_brace() {
            return;
        }
        let mut letters = [0u8; MAX_PATTERN];
        let mut values = [0u8; MAX_PATTERN + 1];
        let mut k = 0;
        let mut digit_sensed = false;
        loop {
            let Some((token, span)) = self.ex.next_expanded_spanned() else {
                return;
            };
            match self.char_token(token) {
                Token::Char(c, Catcode::Letter | Catcode::Other) => {
                    if digit_sensed || !c.is_ascii_digit() {
                        let ch = if c == '.' {
                            // The edge of the word (tex.web:18780).
                            0
                        } else {
                            let lc = u8::try_from(c)
                                .map_or(0, |code| self.ex.eqtb().code(Code::Lower, code));
                            if lc == 0 {
                                self.diag_at(DiagnosticKind::Nonletter, span);
                            }
                            lc as u8
                        };
                        if k < MAX_PATTERN {
                            letters[k] = ch;
                            k += 1;
                            values[k] = 0;
                            digit_sensed = false;
                        }
                    } else if k < MAX_PATTERN {
                        values[k] = c as u8 - b'0';
                        digit_sensed = true;
                    }
                }
                // An undefined name is complained about by the expansion and
                // then skipped (tex.web:7723); this engine stops the run on
                // one, so the scanner reports it and carries on.
                Token::Cs(cs) if matches!(self.ex.eqtb().get(cs), Meaning::Undefined) => {
                    let name = self.control_sequence_name(cs);
                    self.diag_at(DiagnosticKind::UndefinedControlSequence { name }, span);
                }
                Token::Char(_, Catcode::Space) => {
                    self.enter_pattern(language, &letters[..k], &values[..=k]);
                    k = 0;
                    values[0] = 0;
                    digit_sensed = false;
                }
                Token::Char(_, Catcode::EndGroup) => {
                    self.enter_pattern(language, &letters[..k], &values[..=k]);
                    self.save_hyph_codes(language);
                    return;
                }
                _ => self.diag_at(DiagnosticKind::BadPatterns, span),
            }
        }
    }

    /// e-TeX's `\savinghyphcodes` (etex.ch:6246): after `\patterns`, a
    /// positive value keeps the `\lccode` codes in force now, and the
    /// paragraph builder uses them instead of the document's (etex.ch:6289).
    fn save_hyph_codes(&mut self, language: u8) {
        if self.ex.eqtb().int_par(IntPar::SavingHyphcodes) <= 0 {
            return;
        }
        let mut codes = [0u8; 256];
        for k in 0..=255u8 {
            codes[usize::from(k)] = self.ex.eqtb().code(Code::Lower, k) as u8;
        }
        self.hyphen.set_hyph_codes(language, codes);
    }

    fn enter_pattern(&mut self, language: u8, letters: &[u8], values: &[u8]) {
        if letters.is_empty() {
            return;
        }
        if let Ok(prelum_hyphen::Inserted::Duplicate) =
            self.hyphen.insert_pattern(language, letters, values)
        {
            self.diag(DiagnosticKind::DuplicatePattern);
        }
    }

    /// `\hyphenation`: enter the exception words of the current language
    /// (tex.web:18265).
    /// LuaTeX's per-language hyphenation data assignments (texlang.c:
    /// `new_pre_hyphen_char`, `new_hj_code`, ...).  The settings are global
    /// and are mirrored into the expander for internal-quantity reads.
    fn do_hyphen_data(&mut self, which: Primitive) {
        let language = self.normalized_language();
        if matches!(which, Primitive::Hjcode) {
            let ch = self.ex.scan_int();
            self.maybe_equals();
            let value = self.ex.scan_int();
            self.hyphen.set_hj_code(language, ch as u32, value);
        } else if which == Primitive::Hyphenationmin {
            self.maybe_equals();
            let value = self.ex.scan_int();
            self.hyphen.set_hyphenation_min(language, value);
        } else {
            self.maybe_equals();
            let value = self.ex.scan_int();
            match which {
                Primitive::Prehyphenchar => self.hyphen.set_pre_hyphen_char(language, value),
                Primitive::Posthyphenchar => self.hyphen.set_post_hyphen_char(language, value),
                Primitive::Preexhyphenchar => {
                    self.hyphen.set_pre_exhyphen_char(language, value)
                }
                Primitive::Postexhyphenchar => {
                    self.hyphen.set_post_exhyphen_char(language, value)
                }
                _ => {}
            }
        }
        let data = self.hyphen.all_language_data().to_vec();
        self.ex.set_hyphen_data(&data);
    }

    fn do_hyphenation(&mut self) {
        let language = self.cur_lang();
        if !self.scan_left_brace() {
            return;
        }
        let mut word = Vec::new();
        let mut positions = Vec::new();
        loop {
            let Some((token, span)) = self.ex.next_expanded_spanned() else {
                return;
            };
            match self.char_token(token) {
                Token::Char(c, Catcode::Letter | Catcode::Other) => {
                    self.hyph_char(language, c, &mut word, &mut positions);
                }
                // A character command is a character: `\?` from `\chardef`
                // and `\char` followed by a number.
                Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                    Meaning::Primitive(Primitive::Char) => {
                        let n = self.ex.scan_int();
                        let c = self.ex.char_code(n);
                        self.hyph_char(language, c, &mut word, &mut positions);
                    }
                    Meaning::Char(c) => self.hyph_char(language, c, &mut word, &mut positions),
                    Meaning::Undefined => {
                        let name = self.control_sequence_name(cs);
                        self.diag_at(DiagnosticKind::UndefinedControlSequence { name }, span);
                    }
                    _ => self.diag_at(DiagnosticKind::ImproperHyphenation, span),
                },
                Token::Char(_, Catcode::Space) => {
                    self.enter_exception(language, &word, &positions);
                    word.clear();
                    positions.clear();
                }
                Token::Char(_, Catcode::EndGroup) => {
                    self.enter_exception(language, &word, &positions);
                    return;
                }
                _ => self.diag_at(DiagnosticKind::ImproperHyphenation, span),
            }
        }
    }

    /// One character of an exception: a hyphen records a position, anything
    /// else is lowercased and appended (tex.web:18290).
    fn hyph_char(
        &mut self,
        language: u8,
        ch: char,
        word: &mut Vec<u8>,
        positions: &mut Vec<u8>,
    ) {
        // Hyphenation is still byte-based: an exception is a word of bytes
        // (docs/12 phase 2 owns the Unicode case).
        let Ok(ch) = u8::try_from(ch) else {
            return;
        };
        if ch == b'-' {
            if word.len() < MAX_PATTERN {
                positions.push(word.len() as u8);
            }
            return;
        }
        // e-TeX's `set_lc_code` (etex.ch:6289): with `\savinghyphcodes` the
        // language's stored codes replace the document's, and a character
        // they leave out is not a letter.
        let lc = match self.hyphen.hyph_codes(language) {
            Some(codes) if !self.trie_not_ready => codes[usize::from(ch)],
            _ => self.ex.eqtb().code(Code::Lower, ch) as u8,
        };
        if lc == 0 {
            if !self.ini_build {
                self.diag(DiagnosticKind::NotALetter);
            }
        } else if word.len() < MAX_PATTERN {
            word.push(lc);
        }
    }

    fn enter_exception(&mut self, language: u8, word: &[u8], positions: &[u8]) {
        // A word of one letter cannot be hyphenated (tex.web:18286).
        if word.len() > 1 {
            self.hyphen.insert_exception(language, word, positions);
        }
    }

    /// Scanning lives in the expander, so its diagnostics are its own.  One log
    /// is easier to test than two, and TeX has one, so they are merged here
    /// after every step.
    fn absorb(&mut self) {
        self.drain_trace();
        self.trace_files_and_diagnostics();
        self.report_lexer_notices();
        // `\tracingassigns`: the eqtb reported each `{changing ...}` and
        // `{into ...}` line with its values, and the lexer renders them
        // (etex.ch:5365).  The queue is empty unless a document turned the
        // parameter on.
        self.drain_assigns();
    }

    /// Drain file notices and scanner diagnostics in the order they were
    /// raised.  A diagnostic from `expand` is reported at the point TeX
    /// would call `error` there, so it precedes a file close that only
    /// happens while the expansion loop asks for the next token.
    fn trace_files_and_diagnostics(&mut self) {
        let mut notices = self.ex.take_notices().into_iter().peekable();
        let mut diags = self.ex.take_diagnostics().into_iter().peekable();
        loop {
            let notice_first = match (notices.peek(), diags.peek()) {
                (Some((ns, _)), Some(d)) => *ns <= d.seq,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            if notice_first {
                let (_, notice) = notices.next().expect("peeked");
                self.trace_notice(notice);
            } else {
                let diagnostic = diags.next().expect("peeked");
                self.flush_diagnostic(diagnostic);
            }
        }
    }

    /// Append what `\tracingmacros` has written to the transcript, on a
    /// line of its own: `macro_call` starts with `print_nl`, so a message
    /// printed earlier in the same step does not share its line.
    fn drain_trace(&mut self) {
        let trace = self.ex.take_trace();
        if !trace.is_empty() {
            if self.column > 0 || self.term_column > 0 {
                self.push_line_break();
            }
            self.push_text(&trace);
        }
    }

    /// Report the warnings and errors the lexer queued while decoding input
    /// bytes: XeTeX's invalid-UTF-8 warning and TeX's invalid-character error.
    fn report_lexer_notices(&mut self) {
        let notices = self.ex.lexer_mut().take_notices();
        for notice in notices {
            match notice {
                LexerNotice::InvalidUtf8 { line } => {
                    self.write_line(&format!(
                        "Invalid UTF-8 byte or sequence at line {line} replaced by U+FFFD."
                    ));
                }
                LexerNotice::InvalidCharacter { line, text, loc } => {
                    let at = loc.min(text.len());
                    let before =
                        crate::expand::render_context_bytes(self.ex.lexer(), self.ex.eqtb(), &text[..at]);
                    let after =
                        crate::expand::render_context_bytes(self.ex.lexer(), self.ex.eqtb(), &text[at..]);
                    let entries = vec![crate::expand::ContextEntry {
                        description: format!("l.{line} "),
                        before,
                        after,
                        bottom: true,
                        top: true,
                    }];
                    let diagnostic = Diagnostic {
                        kind: DiagnosticKind::InvalidCharacter,
                        span: SourceSpan::SYNTHETIC,
                        context: Some(entries),
                        seq: 0,
                    };
                    self.complaints.push(diagnostic.kind.to_string());
                    self.report_diagnostic(&diagnostic);
                    self.diags.push(diagnostic);
                }
            }
        }
    }

    /// Print every diagnostic the expander raised since the last drain, with
    /// the context it captured when it was raised.
    fn report_pending_diagnostics(&mut self) {
        let diags = self.ex.take_diagnostics();
        for d in diags {
            self.flush_diagnostic(d);
        }
    }

    fn flush_diagnostic(&mut self, d: Diagnostic) {
        self.complaints.push(d.kind.to_string());
        self.report_diagnostic(&d);
        self.diags.push(d);
    }

    /// Render and write the `\tracingassigns` lines the eqtb has queued.
    /// The eqtb captured each value, so a line can still be printed after
    /// the slot has moved on (etex.ch:5365).
    fn drain_assigns(&mut self) {
        let events = self.ex.eqtb_mut().take_assign_events();
        for event in &events {
            let text =
                print::show_value(self.ex.lexer(), self.ex.eqtb(), &event.key, &event.value);
            let word = match event.verb {
                AssignVerb::Changing => "changing",
                AssignVerb::GloballyChanging => "globally changing",
                AssignVerb::Into => "into",
                AssignVerb::Reassigning => "reassigning",
            };
            self.write_line(&format!("{{{word} {text}}}"));
        }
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
        let old = self.ex.lexer().catcodes().get(u32::from(ch));
        let global = self.ex.take_global();
        self.ex
            .eqtb_mut()
            .assign_catcode(u32::from(ch), old, cat, global);
        self.ex.lexer_mut().catcodes_mut().set(u32::from(ch), cat);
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
        self.ex.eqtb_mut().assign_endlinechar(old, new, global);
        self.ex.lexer_mut().set_endlinechar(new);
    }

    /// The primitive `\afterassignment`: save one token, read unexpanded, for
    /// the next assignment to put back (tex.web:23470).
    fn do_afterassignment(&mut self) {
        self.after_token = self.ex.next_spanned();
    }

    fn maybe_equals(&mut self) {
        if let Some((token, span)) = self.ex.next_nonspace() {
            if token != Token::Char('=', Catcode::Other) {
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

    fn do_attribute(&mut self) {
        let i = self.ex.scan_register();
        self.do_count_assign(crate::eqtb::ATTRIBUTE_BASE + i);
    }

    fn do_attributedef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let i = self.ex.scan_register();
        self.ex
            .eqtb_mut()
            .set(cs, Meaning::Count(crate::eqtb::ATTRIBUTE_BASE + i), global);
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
        // shorthand_def reserves the name with a local/global relax first,
        // so a failed operand leaves a usable control sequence and
        // \tracingassigns shows both definitions (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let i = self.ex.scan_register();
        self.ex.eqtb_mut().set(cs, Meaning::Count(i), global);
    }

    /// \dimendef\cs<n>.
    fn do_dimendef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        // shorthand_def reserves the name with a local/global relax first,
        // so a failed operand leaves a usable control sequence and
        // \tracingassigns shows both definitions (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let i = self.ex.scan_register();
        self.ex.eqtb_mut().set(cs, Meaning::Dimen(i), global);
    }

    /// \chardef\cs<number> (\char_def_code\, tex.web:22911): give \cs the
    /// character as its meaning.  A number outside 0..=255 is reported by
    /// scan_char_num and becomes 0, as in TeX.
    fn do_chardef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        // shorthand_def reserves the name with a relax first (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let n = self.ex.scan_int();
        let ch = self.ex.char_code(n);
        self.ex.eqtb_mut().set(cs, Meaning::Char(ch), global);
    }

    /// \mathchardef\cs<number> (\math_char_def_code\, tex.web:22911): the
    /// number is fifteen bits — class, family and character — and a value
    /// outside that range is a bad mathchar, not a bad character code.
    /// scan_math_class_int (xetex.web:10338): 0..=7, or zero with a
    /// complaint.
    fn scan_math_class(&mut self) -> u32 {
        let v = self.ex.scan_int();
        if (0..=7).contains(&v) {
            v as u32
        } else {
            self.diag(DiagnosticKind::BadNumber(v));
            0
        }
    }

    /// scan_math_fam_int (xetex.web:10348): 0..=255.
    fn scan_math_fam(&mut self) -> u32 {
        let v = self.ex.scan_int();
        if (0..=255).contains(&v) {
            v as u32
        } else {
            self.diag(DiagnosticKind::BadNumber(v));
            0
        }
    }

    /// scan_usv_num (xetex.web:10295): one Unicode scalar.
    fn scan_usv(&mut self) -> u32 {
        let n = self.ex.scan_int();
        u32::from(self.ex.char_code(n))
    }

    /// One inter-character class: 0..=255, or zero with a complaint
    /// (xetex.web scan_char_class).
    fn scan_char_class(&mut self) -> u32 {
        let v = self.ex.scan_int();
        if (0..=255).contains(&v) {
            v as u32
        } else {
            self.diag(DiagnosticKind::BadNumber(v));
            0
        }
    }

    /// \XeTeXinterchartoks<before><after>=<list> (xetex.web:29686 and the
    /// assign_toks case that reads two classes).
    fn do_inter_char_toks(&mut self) {
        let before = self.scan_char_class();
        let after = self.scan_char_class();
        self.maybe_equals();
        let Some((value, _)) = self.scan_token_list() else {
            return;
        };
        let global = self.ex.take_global();
        self.ex
            .eqtb_mut()
            .set_inter_char_toks((before << 8) | after, value, global);
    }

    /// \Umathcode and \Umathcodenum (xetex.web:27905-27918).  The first
    /// reads class, family and scalar; the second reads one 32-bit number.
    fn do_umathcode(&mut self, numeric: bool) {
        let n = self.ex.scan_int();
        let ch = self.ex.char_code(n);
        self.maybe_equals();
        let value = if numeric {
            self.scan_math_code_number()
        } else {
            let class = self.scan_math_class();
            let family = self.scan_math_fam();
            let scalar = self.scan_usv();
            (class << 21) | (family << 24) | scalar
        };
        let global = self.ex.take_global();
        self.ex
            .eqtb_mut()
            .set_wide_math_code(u32::from(ch), value, global);
    }

    /// \Umathchardef and \Umathcharnumdef: the same two forms, defining a
    /// control sequence (xetex.web:27670-27685).
    fn do_umathchardef(&mut self, numeric: bool) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let value = if numeric {
            self.scan_math_code_number()
        } else {
            let class = self.scan_math_class();
            let family = self.scan_math_fam();
            let scalar = self.scan_usv();
            (class << 21) | (family << 24) | scalar
        };
        self.ex
            .eqtb_mut()
            .set(cs, Meaning::UMathChar(value), global);
    }

    /// A whole math code, validated the way scan_xetex_math_char_int is
    /// (xetex.web:10322): the active code, or a scalar that fits 21 bits.
    fn scan_math_code_number(&mut self) -> u32 {
        let v = self.ex.scan_int() as u32;
        if v != ACTIVE_MATH_CHAR && (v & CHAR_FIELD) > 0x10FFFF {
            self.diag(DiagnosticKind::BadMathChar(v as i32));
            0
        } else {
            v
        }
    }

    /// \Udelcode and \Udelcodenum (xetex.web:27904-27918).  A wide
    /// delimiter code is 0x40000000 plus family in bits 21..28 and the
    /// scalar in 0..20 (xetex.web:27954).
    fn do_udelcode(&mut self, numeric: bool) {
        let n = self.ex.scan_int();
        let ch = self.ex.char_code(n);
        self.maybe_equals();
        let value = if numeric {
            self.ex.scan_int() as u32
        } else {
            let family = self.scan_math_fam();
            let scalar = self.scan_usv();
            0x4000_0000 | (family << 21) | scalar
        };
        let global = self.ex.take_global();
        self.ex
            .eqtb_mut()
            .set_wide_del_code(u32::from(ch), value, global);
    }

    fn do_mathchardef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        // shorthand_def reserves the name with a relax first (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let n = self.ex.scan_int();
        let value = if (0..=0x7FFF).contains(&n) {
            n as u16
        } else {
            self.diag(DiagnosticKind::BadMathChar(n));
            0
        };
        self.ex.eqtb_mut().set(cs, Meaning::MathChar(u32::from(value)), global);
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
        let id = self.ex.scanned_glue_id();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_skip_with_id(i, g, id, global);
    }

    /// Assign one integer parameter.  The scanner is scan_int, so the `=` is
    /// optional and any integer constant is accepted (`tex.web:23253`).
    /// A `last_item` used as a command: forbidden in every mode, and it
    /// reads nothing, so the token after it is untouched (tex.web:20430).
    /// `report_illegal_case` (tex.web:20545): report the command as used in
    /// the list it does not belong to, naming the list the way `print_mode`
    /// does -- `\\hbox` is a *restricted* horizontal list and a `\\vbox` an
    /// internal vertical one.
    fn cant_use_here(&mut self, name: &'static str) {
        let kind = match self.mode() {
            Mode::Vertical => DiagnosticKind::CantUseInVerticalMode { name },
            Mode::InternalVertical => DiagnosticKind::CantUseInInternalVerticalMode { name },
            Mode::Horizontal => DiagnosticKind::CantUseInHorizontalMode { name },
            Mode::RestrictedHorizontal => {
                DiagnosticKind::CantUseInRestrictedHorizontalMode { name }
            }
            Mode::Math => DiagnosticKind::CantUseInMathMode { name },
        };
        self.diag(kind);
    }

    fn cant_use_last_item(&mut self, name: &'static str) {
        self.cant_use_here(name);
    }

    fn do_int_par_assign(&mut self, p: IntPar) {
        self.maybe_equals();
        let v = self.ex.scan_int();
        let global = self.ex.take_global();
        // \deadcycles and \insertpenalties are not kept in the table of
        // equivalents: `set_page_int` writes the program's own variables
        // (tex.web:23259), so a group cannot undo the assignment.  That is
        // what lets an output routine clear \deadcycles and end the loop.
        let global = global || matches!(p, IntPar::DeadCycles | IntPar::InsertPenalties);
        self.ex.eqtb_mut().set_int_par(p, v, global);
    }

    /// Assign one of the eight page quantities: alter_page_so_far
    /// (tex.web:23249).  The store goes straight into page_so_far, so a group
    /// does not undo it and \global has nothing to do; the prefix still has to
    /// be consumed.
    fn do_page_dimen(&mut self, p: Primitive) {
        let which = p.page_dimen().expect("the arm checked");
        self.maybe_equals();
        let v = self.ex.scan_dimen();
        self.ex.take_global();
        self.ex.eqtb_mut().page_mut().set(which, v);
    }

    /// Assign one dimension parameter.
    fn do_dimen_par_assign(&mut self, p: DimenPar) {
        // `alter_aux` (tex.web:23207): `\prevdepth` is written only in a
        // vertical list, and outside one TeX reports and reads nothing -- the
        // value that follows stays in the input, as it does for
        // `\spacefactor`.
        if p == DimenPar::Prevdepth && !self.mode().is_vertical() {
            self.cant_use_here("prevdepth");
            return;
        }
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
        let id = self.ex.scanned_glue_id();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_glue_par_with_id(p, g, id, global);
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
        let id = self.ex.scanned_glue_id();
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_mu_skip_with_id(i, g, id, global);
    }

    /// `\muskipdef\cs<n>`: give `\cs` the meaning of `\muskip<n>`.
    fn do_muskipdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        // shorthand_def reserves the name with a local/global relax first,
        // so a failed operand leaves a usable control sequence and
        // \tracingassigns shows both definitions (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let i = self.ex.scan_register();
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
                Meaning::Primitive(Primitive::Attribute) => {
                    Place::Count(crate::eqtb::ATTRIBUTE_BASE + self.ex.scan_register())
                }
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

    /// Read a font's bytes.  Under `xetex` a bracket name may leave the
    /// extension off -- `[lmroman10-regular]` names a font, not a TFM -- and
    /// the host that resolves the name has no way to know that, so the three
    /// OpenType extensions are tried here.  A name with an extension, and
    /// every TFM name (the whole `pdftex` path), is read once, as before.
    /// Resolve a LuaTeX `name:` font specification through the host's font
    /// name table: `name:Family`, `name:Family/B`, `/I`, `/BI`.  The options
    /// after the next colon (`:mode=node;...`) are not part of the name.
    fn read_named_font_file(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let spec = name.strip_prefix(b"name:")?;
        let end = spec.iter().position(|&b| b == b':').unwrap_or(spec.len());
        let family_part = &spec[..end];
        let (family, style) = match family_part.iter().rposition(|&b| b == b'/') {
            Some(i) => (&family_part[..i], Some(&family_part[i + 1..])),
            None => (family_part, None),
        };
        let family = std::str::from_utf8(family).ok()?;
        let style = match style {
            Some(bytes) => Some(std::str::from_utf8(bytes).ok()?),
            None => None,
        };
        self.font_source.as_mut()?.read_named_font(family, style)
    }

    fn read_font_file(&mut self, file: &[u8], native: bool) -> Option<Vec<u8>> {
        let source = self.font_source.as_mut()?;
        if !native || file.contains(&b'.') {
            return source.read(file);
        }
        for extension in ["otf", "ttf", "ttc"] {
            let mut name = file.to_vec();
            name.push(b'.');
            name.extend_from_slice(extension.as_bytes());
            if let Some(bytes) = source.read(&name) {
                return Some(bytes);
            }
        }
        source.read(file)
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
        // shorthand_def reserves the name with a local/global relax first,
        // so a failed operand leaves a usable control sequence and
        // \tracingassigns shows both definitions (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let i = self.ex.scan_register();
        self.ex.eqtb_mut().set(cs, Meaning::Skip(i), global);
    }

    /// LuaTeX's `combine_the_toks` (textoken.c): append or prepend the
    /// braced source to a token register.  The `e` forms expand the source,
    /// and the `g`/`x` forms assign globally.
    fn do_combine_tokens(&mut self, how: u8) {
        let append = matches!(how, 0 | 1 | 4 | 5);
        let expand = how % 2 == 1;
        let global = how > 3;
        // The target is a token register primitive, or a number.
        let target = match self.ex.next_expanded_spanned() {
            Some((Token::Cs(cs), _)) => match self.ex.eqtb().get(cs) {
                Meaning::Toks(i) => Some(i),
                _ => {
                    let span = self.ex.lexer().span();
                    self.ex.push_back((Token::Cs(cs), span));
                    None
                }
            },
            Some((token, span)) => {
                self.ex.push_back((token, span));
                None
            }
            None => None,
        };
        let i = target.unwrap_or_else(|| self.ex.scan_register());
        // The source: a braced token list, optionally expanded.
        let Some((token, span)) = self.ex.next_expanded_nonspace() else {
            return;
        };
        let begins_group = match token {
            Token::Char(_, cat) => cat == Catcode::BeginGroup,
            Token::Cs(cs) => matches!(
                self.ex.eqtb().get(cs),
                Meaning::CharToken {
                    cat: Catcode::BeginGroup,
                    ..
                }
            ),
            _ => false,
        };
        if !begins_group {
            self.ex.push_back((token, span));
            return;
        }
        self.ex.push_back((token, span));
        let source = self.ex.scan_tokens(expand);
        if source.is_empty() {
            return;
        }
        let mut value = self.ex.eqtb().toks(i).to_vec();
        if append {
            value.extend(source);
        } else {
            let mut combined = source;
            combined.extend(value);
            value = combined;
        }
        self.ex.eqtb_mut().set_toks(i, value, global);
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
        let Some((value, id)) = self.scan_token_list() else {
            return;
        };
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_toks_with_id(i, value, id, global);
    }

    /// Assign one token parameter (\everypar, \output, ...).  The list is
    /// stored unexpanded, and \output's list is enclosed in braces because
    /// the output routine is called with the page box as its argument
    /// (tex.web:22959).
    fn do_toks_par_assign(&mut self, p: ToksPar) {
        self.maybe_equals();
        let Some((mut value, _)) = self.scan_token_list() else {
            return;
        };
        if p == ToksPar::Output && !value.is_empty() {
            let span = value[0].1;
            value.insert(0, (Token::Char('{', Catcode::BeginGroup), span));
            value.push((Token::Char('}', Catcode::EndGroup), span));
        }
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set_toks_par(p, value, global);
    }

    /// The right-hand side of a token-list assignment: a braced list, or a
    /// token parameter or token register whose list is copied
    /// (@<If the right-hand side is a token parameter...@>, tex.web:22970).
    fn scan_token_list(&mut self) -> Option<(Vec<Spanned>, u32)> {
        let saved_warning = self
            .command_cs
            .map(|cs| self.ex.replace_warning_cs(cs));
        let result = self.scan_token_list_inner();
        if let Some(saved) = saved_warning {
            self.ex.restore_warning_cs(saved);
        }
        result
    }

    fn scan_token_list_inner(&mut self) -> Option<(Vec<Spanned>, u32)> {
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
        let braced = |this: &mut Self| -> (Vec<Spanned>, u32) {
            let value = this.ex.scan_tokens(false);
            let id = if value.is_empty() {
                0
            } else {
                this.ex.eqtb_mut().fresh_toks_id()
            };
            (value, id)
        };
        let (value, id) = match token {
            Token::Char(_, Catcode::BeginGroup) => {
                self.ex.push_back((token, span));
                braced(self)
            }
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Toks(j) => {
                    let id = self.ex.eqtb().toks_id(j);
                    let value = self.ex.eqtb().toks(j).to_vec();
                    (value, id)
                }
                Meaning::ToksPar(p) => (self.ex.eqtb().toks_par(p).to_vec(), 0),
                Meaning::Primitive(Primitive::Toks) => {
                    let j = self.ex.scan_register();
                    let id = self.ex.eqtb().toks_id(j);
                    let value = self.ex.eqtb().toks(j).to_vec();
                    (value, id)
                }
                _ => {
                    self.ex.push_back((token, span));
                    braced(self)
                }
            },
            _ => {
                self.ex.push_back((token, span));
                braced(self)
            }
        };
        Some((value, id))
    }

    /// \toksdef\cs<n>: give \cs the meaning of \toks<n>.
    fn do_toksdef(&mut self) {
        let Some(cs) = self.ex.scan_cs() else {
            return;
        };
        // shorthand_def reserves the name with a local/global relax first,
        // so a failed operand leaves a usable control sequence and
        // \tracingassigns shows both definitions (tex.web:22908).
        let global = self.ex.take_global();
        self.ex.eqtb_mut().set(cs, Meaning::Relax, global);
        self.maybe_equals();
        let i = self.ex.scan_register();
        self.ex.eqtb_mut().set(cs, Meaning::Toks(i), global);
    }

    /// \lccode, \uccode, \sfcode, \mathcode and \delcode (\def_code\,
    /// tex.web:23044).  Each table has its own range -- and under xetex the
    /// two case tables widen to every scalar (`xetex.web:27996`) -- so an
    /// illegal value is reported and 0 is stored instead.
    fn do_code(&mut self, kind: Code) {
        let n = self.ex.scan_int();
        let ch = self.ex.char_code(n);
        self.maybe_equals();
        let v = self.ex.scan_int();
        // The Unicode engines widen the two case mappings to any scalar
        // (`xetex.web:27996`); the other tables keep TeX's bound.
        let unicode = self.personality().is_unicode();
        let max = if unicode {
            kind.max_xetex()
        } else {
            kind.max()
        };
        let legal = if kind.allows_negative() {
            v <= max
        } else {
            (0..=max).contains(&v)
        };
        let value = if legal {
            v
        } else {
            self.diag(DiagnosticKind::InvalidCode {
                value: v,
                max,
                nonnegative: !kind.allows_negative(),
            });
            0
        };
        let global = self.ex.take_global();
        if self.personality() == Personality::XeTeX {
            match kind {
                // XeTeX keeps these two tables by scalar (xetex.web:27875-27894).
                Code::Math => {
                    let wide = crate::eqtb::pack_math_code(value);
                    self.ex
                        .eqtb_mut()
                        .set_wide_math_code(u32::from(ch), wide, global);
                    return;
                }
                Code::Delimiter => {
                    self.ex
                        .eqtb_mut()
                        .set_wide_del_code(u32::from(ch), value as u32, global);
                    return;
                }
                _ => {}
            }
        }
        // The other three tables are 256 entries under pdftex and scalar-keyed
        // under xetex, where `set_code_at` keeps the wide entries in a sparse
        // map; below 256 it is the same dense table as before.
        self.ex
            .eqtb_mut()
            .set_code_at(kind, u32::from(ch), value, global);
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
        // `define(u,set_font,null_font)` comes before the file name
        // (tex.web:23367): the name is scanned while the target already means
        // the null font, so `\font\a=cmr10 \a x` reads `\a` after the
        // name as a font identifier and puts it back, and the text is set in
        // the font that was just defined.
        self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
        self.maybe_equals();
        let name = self.ex.scan_font_file_name();
        if name.is_empty() {
            self.diag(DiagnosticKind::MissingFileName);
            self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
            return;
        }
        // `xetex` reads a quoted name as the name itself (`tex.ch:1670`),
        // which is how a native font with spaces in it can be named; the
        // brackets that mark a file are then the first thing inside the
        // quotes.  `pdftex` keeps the quotes in the name, as it always has.
        let unicode_engine = matches!(self.personality(), Personality::XeTeX | Personality::LuaTeX);
        let name = if unicode_engine
            && name.len() >= 2
            && name.first() == Some(&b'"')
            && name.last() == Some(&b'"')
        {
            name[1..name.len() - 1].to_vec()
        } else {
            name
        };
        let spec = if self.ex.scan_keyword(b"at") {
            SizeSpec::At(self.ex.scan_dimen())
        } else if self.ex.scan_keyword(b"scaled") {
            SizeSpec::Scaled(self.ex.scan_int())
        } else {
            SizeSpec::Design
        };
        // `@<Put the (positive) at size into s@>` (tex.web:23392): the size
        // is checked while it is scanned, before the file is looked for, so
        // an improper one is reported first and the load is tried at 10pt.
        let spec = match spec {
            SizeSpec::At(v) if v <= 0 || v >= 1_000_000_000 => {
                self.diag(DiagnosticKind::ImproperAtSize(v));
                SizeSpec::At(10 * 65_536)
            }
            other => other,
        };
        let size = match spec {
            SizeSpec::Design => String::new(),
            SizeSpec::At(v) => format!(" at {}pt", prelum_box::print_scaled(v)),
            SizeSpec::Scaled(n) => format!(" scaled {n}"),
        };
        // An active character names itself: `sprint_cs` prints it with no
        // escape in front (tex.web:5622), so `\catcode`?=13 \font?xyzzy`
        // says "Font ?=xyzzy", not "Font \\?=xyzzy".
        let escape = match self.ex.lexer().interner().kind(target) {
            Some(NameKind::Active) => None,
            _ => crate::print::escape_char(self.ex.eqtb()),
        };
        let shown = String::from_utf8_lossy(&name).into_owned();
        let target_name =
            String::from_utf8_lossy(self.ex.lexer().interner().name(target)).into_owned();
        // Under `xetex`, a name in brackets is a file: `\font\x="[lmmono12.otf]"`
        // (xetex.web:28340-28346).  The brackets are not part of the name the
        // host resolves; under `pdftex` they stay in it and the load fails, as
        // it did before the personality existed.
        // XeTeX's `[file]` may carry a feature list after it, separated by a
        // colon: LaTeX's TU branch asks for
        // `"[lmroman10-regular]:mapping=tex-text"` (xetex.web:28340-28346
        // parses the brackets and then the `:` list).  The port does not
        // apply OpenType features yet -- the shaper runs the font's default
        // lookups -- so the list is dropped here and the file between the
        // brackets is what the provider is asked for.  A name that is not
        // bracketed is a TFM name, colon and all.
        let named = unicode_engine && name.starts_with(b"name:");
        let bracketed = unicode_engine && name.starts_with(b"[");
        let native = named || bracketed;
        let file: &[u8] = if bracketed {
            let close = name.iter().position(|&b| b == b']').unwrap_or(name.len());
            &name[1..close]
        } else {
            &name[..]
        };
        let bytes = if named {
            self.read_named_font_file(&name)
        } else {
            self.read_font_file(file, native)
        };
        let Some(bytes) = bytes else {
            self.font_not_loadable(DiagnosticKind::FontNotLoadable {
                target: target_name,
                name: shown,
                found: false,
                size,
                escape,
            });
            self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
            return;
        };
        if native {
            let parsed = match prelum_font_otf::Font::parse(&bytes) {
                Ok(font) => font,
                Err(_) => {
                    self.font_not_loadable(DiagnosticKind::FontNotLoadable {
                        target: target_name,
                        name: shown,
                        found: true,
                        size,
                        escape,
                    });
                    self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
                    return;
                }
            };
            // XeTeX's design size is the OpenType `size` feature converted
            // from decipoints (10bp for Latin Modern, i.e. 10.0375pt), with
            // 10pt as the fallback (`getDesignSize`, XeTeXFontMgr.cpp:482).
            // `scaled n` multiplies it and an `at` size replaces it
            // (`load_native_font`, xetex.web:16766-16774).
            let design = parsed
                .native_design_size()
                .unwrap_or(prelum_font::DESIGN_SIZE);
            let at = match spec {
                SizeSpec::Design => design,
                SizeSpec::At(v) => v,
                SizeSpec::Scaled(n) if n > 0 && n <= 32_768 => {
                    ((i64::from(design) * i64::from(n)) / 1000) as i32
                }
                SizeSpec::Scaled(_) => {
                    self.diag(DiagnosticKind::IllegalMagnification);
                    design
                }
            };
            // XeTeX keeps the whole packed name as `font_name` -- features
            // after the colon included -- and resolves the file from the
            // bracketed part only (xetex.web:16805).
            let full_name = name.clone().into_boxed_slice();
            let file_name = file.to_vec().into_boxed_slice();
            if let Some(existing) = self.ex.eqtb().font_loaded(&full_name, at) {
                self.ex.eqtb_mut().font_mut(existing).id = Some(target);
                self.ex
                    .eqtb_mut()
                    .set(target, Meaning::Font(existing), global);
                return;
            }
            let features = prelum_font_otf::features_in_name(&name);
            let tex_ligatures = features
                .iter()
                .any(|&(tag, value)| tag == *b"tlig" && value != 0)
                || name
                    .windows(b"mapping=tex-text".len())
                    .any(|window| window == b"mapping=tex-text");
            let mut otf = prelum_font_otf::OtfFont::new(std::sync::Arc::new(parsed), at)
                .with_features(features)
                .with_tex_ligatures(tex_ligatures);
            if self.personality() == Personality::LuaTeX {
                otf = otf.with_lua_scaling();
                if let Some(rgb) = prelum_font_otf::color_in_name(&name) {
                    if !self.lua_color_handler_logged {
                        self.lua_color_handler_logged = true;
                        for callback in [
                            "post_linebreak_filter",
                            "hpack_filter",
                            "post_mlist_to_hlist_filter",
                        ] {
                            self.write_line(&format!(
                                "Inserting `luaotfload.color_handler' in `{callback}'."
                            ));
                        }
                    }
                    otf = otf.with_color(Some(color_command(rgb)));
                }
            }
            let metrics = FontMetrics::OpenType(std::sync::Arc::new(otf));
            let font = Font {
                id: Some(target),
                base_name: file_name,
                name: full_name,
                params: metrics.params(),
                hyphen_char: self.ex.eqtb().int_par(IntPar::DefaultHyphenchar),
                skew_char: self.ex.eqtb().int_par(IntPar::DefaultSkewchar),
                char_codes: std::collections::BTreeMap::new(),
                size: at,
                metrics: Some(metrics),
                letterspace: None,
            };
            let id = self.ex.eqtb_mut().add_font(font);
            self.ex.eqtb_mut().set(target, Meaning::Font(id), global);
            return;
        }
        let Ok(tfm) = prelum_font_tfm::Tfm::parse(&bytes) else {
            self.font_not_loadable(DiagnosticKind::FontNotLoadable {
                target: target_name,
                name: shown,
                found: true,
                size,
                escape,
            });
            self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
            return;
        };
        let design = tfm.design_size();
        let at = match spec {
            SizeSpec::Design => design,
            SizeSpec::At(v) => v,
            SizeSpec::Scaled(n) if n > 0 && n <= 32_768 => {
                ((i64::from(design) * i64::from(n)) / 1000) as i32
            }
            SizeSpec::Scaled(_) => {
                self.diag(DiagnosticKind::IllegalMagnification);
                design
            }
        };
        // @<If this font has already been loaded@> (tex.web:23408): a record
        // is identified by its file and the size it is used at, so a second
        // \font with the same name and size reuses the first one.  The
        // identifier is still replaced, because common_ending runs on both
        // paths (tex.web:23372) -- which is why \font\rip=trip makes the
        // record that \trip made answer to \rip.
        if let Some(existing) = self.ex.eqtb().font_loaded(&name, at) {
            self.ex.eqtb_mut().font_mut(existing).id = Some(target);
            self.ex
                .eqtb_mut()
                .set(target, Meaning::Font(existing), global);
            return;
        }
        let tfm = if at == design { tfm } else { tfm.at(at) };
        let metrics = FontMetrics::Tfm(tfm);
        let base_name = name.into_boxed_slice();
        let font = Font {
            id: Some(target),
            name: base_name.clone(),
            base_name,
            params: metrics.params(),
            hyphen_char: self.ex.eqtb().int_par(IntPar::DefaultHyphenchar),
            skew_char: self.ex.eqtb().int_par(IntPar::DefaultSkewchar),
            char_codes: std::collections::BTreeMap::new(),
            size: at,
            metrics: Some(metrics),
            letterspace: None,
        };
        let id = self.ex.eqtb_mut().add_font(font);
        self.ex.eqtb_mut().set(target, Meaning::Font(id), global);
    }

    /// `\letterspacefont` (pdftex.web:17819): a copy of a font whose
    /// characters are widened by `e` thousandths of an em, with each glyph
    /// shifted right by half that amount (pdftex.web:17724-17793).  The
    /// optional keyword `nolig` clears the ligature tags.
    fn do_letterspacefont(&mut self) {
        let global = self.ex.take_global();
        let Some(target) = self.ex.scan_definition_target() else {
            return;
        };
        self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
        self.maybe_equals();
        let source = self.ex.scan_font_ident();
        // `fix_int(cur_val, -1000, 1000)` clamps the requested amount.
        let amount = self.ex.scan_int().clamp(-1000, 1000);
        let no_lig = self.ex.scan_keyword(b"nolig");
        let (base_name, size, tfm) = {
            let font = self.ex.eqtb().font(source);
            let tfm = match font.metrics.as_ref() {
                Some(FontMetrics::Tfm(tfm)) => tfm.clone(),
                _ => return,
            };
            (font.base_name.clone(), font.size, tfm)
        };
        let quad = tfm.param(5).unwrap_or(0);
        let delta = round_xn_over_d(quad, amount, 1000);
        let shift = round_xn_over_d(quad, amount, 2000);
        let mut name = base_name.to_vec();
        if amount > 0 {
            name.push(b'+');
        }
        name.extend_from_slice(format!("{amount}ls").as_bytes());
        let metrics = FontMetrics::Tfm(tfm.letterspaced(delta, no_lig));
        let params = metrics.params();
        let hyphen_char = self.ex.eqtb().int_par(IntPar::DefaultHyphenchar);
        let skew_char = self.ex.eqtb().int_par(IntPar::DefaultSkewchar);
        let font = Font {
            id: Some(target),
            name: name.into_boxed_slice(),
            base_name,
            params,
            hyphen_char,
            skew_char,
            char_codes: std::collections::BTreeMap::new(),
            size,
            metrics: Some(metrics),
            letterspace: Some(Letterspace { delta, shift }),
        };
        let id = self.ex.eqtb_mut().add_font(font);
        self.ex.eqtb_mut().set(target, Meaning::Font(id), global);
    }

    /// LuaTeX's `\copyfont\new=\old`: add a copy of the source font's
    /// table entry under a new font number (texfont.c:1919).
    fn do_copy_font(&mut self) {
        let global = self.ex.take_global();
        let Some(target) = self.ex.scan_definition_target() else {
            return;
        };
        self.ex.eqtb_mut().set(target, Meaning::Font(0), global);
        self.maybe_equals();
        let source = self.ex.scan_font_ident();
        let mut font = self.ex.eqtb().font(source).clone();
        font.id = Some(target);
        let id = self.ex.eqtb_mut().add_font(font);
        self.ex.eqtb_mut().set(target, Meaning::Font(id), global);
    }

    /// Report a font that cannot be loaded, unless XeTeX's
    /// `\suppressfontnotfounderror` asks for silence.
    fn font_not_loadable(&mut self, kind: DiagnosticKind) {
        if self.ex.eqtb().int_par(IntPar::SuppressFontNotFoundError) <= 0 {
            self.diag(kind);
        }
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

    /// e-TeX's penalty arrays (`\clubpenalties` and friends, etex.ch:6336):
    /// an optional `=`, the count, and that many integers.  A count of zero
    /// or less makes the null array.
    fn do_penalty_array(&mut self, which: PenaltyArray) {
        self.maybe_equals();
        let n = self.ex.scan_int();
        let mut values = Vec::new();
        if n > 0 {
            for _ in 0..n {
                values.push(self.ex.scan_int());
            }
        }
        self.ex.eqtb_mut().set_penalty_array(which, values, false);
    }

    /// \lpcode and its relatives (`\assign_font_int`, pdftex web): a
    /// font, a character code and the value.  The codes live on the font, so
    /// every \font naming the same file at the same size shares them, and a
    /// group does not restore them.
    fn do_char_code(&mut self, kind: CharCodeKind) {
        let f = self.ex.scan_font_ident();
        let native = self
            .ex
            .eqtb()
            .font(f)
            .metrics
            .as_ref()
            .and_then(|metrics| metrics.open_type())
            .is_some();
        let ch = if native && matches!(kind, CharCodeKind::Lp | CharCodeKind::Rp) {
            self.ex.scan_glyph_number(f)
        } else {
            self.ex.scan_int()
        };
        if ch < 0 {
            self.diag(DiagnosticKind::BadCharacterCode(ch));
            return;
        }
        self.maybe_equals();
        let raw = self.ex.scan_int();
        let v = match kind {
            CharCodeKind::Ef => raw.clamp(0, 1000),
            CharCodeKind::Tag => raw,
            _ => raw.clamp(-1000, 1000),
        };
        self.ex.eqtb_mut().font_mut(f).set_char_code(kind, ch as u32, v);
    }

    /// \errorstopmode, \scrollmode, \nonstopmode and \batchmode
    /// (\new_interaction\, tex.web:23452): print a line break, then set the
    /// mode.  The engine never stops at the terminal, so the mode is a value
    /// it records rather than one that changes the run.
    fn do_interaction(&mut self, mode: Interaction) {
        self.push_line_break();
        self.ex.eqtb_mut().set_interaction(mode);
    }

    /// `\interactionmode<number>` (pdftex.web:37739): the same setting, as a
    /// number.  A value outside 0 to 3 is reported and ignored, and the mode
    /// keeps the value it had (pdftex.web:37753).
    fn do_interaction_mode(&mut self) {
        self.maybe_equals();
        let n = self.ex.scan_int();
        match Interaction::from_index(n) {
            // `alter_integer` for `set_page_int` calls `new_interaction`
            // (pdftex.web:37760), which prints a line break first
            // (pdftex.web:32462), just like the mode primitives.
            Some(mode) => {
                self.push_line_break();
                self.ex.eqtb_mut().set_interaction(mode);
            }
            None => self.diag(DiagnosticKind::BadInteractionMode(n)),
        }
    }

    // ------------------------------------------------------------
    // Printing
    // ------------------------------------------------------------

    /// \message<token list> (\issue_message\, tex.web:23542).  The argument is
    /// scanned *with* expansion, so \message{\the\count0} prints the number.
    fn do_message(&mut self) {
        let tokens = self.ex.scan_tokens(true);
        // A macro call while the text is expanded prints its trace before
        // the message text is written.
        self.drain_trace();
        // `\input` inside the argument opens the file while it is being
        // scanned, so TeX's `(name)` trace precedes the message text.
        self.trace_files();
        self.report_pending_diagnostics();
        let text = print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &tokens);
        // @<Print string |s| on the terminal@> (tex.web:23556): a new line
        // first when the message would run past `max_print_line`, else a
        // space, unless the terminal is already at the start of a line.
        let max_print = max_print_line(self.ex.lexer().has_file_source());
        if self.term_column + text.chars().count() > max_print - 2 {
            if self.term_column > 0 || self.column > 0 {
                self.push_line_break();
            }
        } else if self.term_column > 0 || self.column > 0 {
            self.push_text(" ");
        }
        self.push_text(&text);
    }

    /// Append to the transcript and keep `column` in step with its last line.
    fn push_text(&mut self, text: &str) {
        self.transcript.push_str(text);
        match text.rsplit_once('\n') {
            Some((_, tail)) => {
                let width = tail.chars().count();
                self.column = width;
                self.term_column = width;
            }
            None => {
                let width = text.chars().count();
                self.column += width;
                self.term_column += width;
            }
        }
    }

    fn push_char(&mut self, c: char) {
        self.transcript.push(c);
        if c == '\n' {
            self.column = 0;
            self.term_column = 0;
        } else {
            self.column += 1;
            self.term_column += 1;
        }
    }

    fn push_line_break(&mut self) {
        self.transcript.push('\n');
        self.column = 0;
        self.term_column = 0;
    }

    fn push_log_line_break(&mut self) {
        self.transcript.push('\n');
        self.column = 0;
    }

    /// \openin<n> [=] name (tex.web:10440): the file becomes stream n.
    ///
    /// A name that does not resolve leaves the stream closed and says
    /// nothing, which is what TeX does: the test that follows is \ifeof.
    fn do_openin(&mut self) {
        let number = self.scan_stream_number();
        let at = stream_index(number).expect("a stream number is 0 to 15");
        self.skip_optional_equals();
        let Some(name) = self.scan_file_name() else {
            self.diag(DiagnosticKind::MissingFileName);
            return;
        };
        match self.ex.file_source_mut().and_then(|s| s.read(&name)) {
            Some(bytes) => self.ex.open_read(at, &bytes),
            None => self.ex.close_read(at),
        }
    }

    /// \closein<n>.
    /// `\initcatcodetable` and `\savecatcodetable` (maincontrol.c:636):
    /// a number between 0 and 0x7FFF, and never the table in force.
    fn do_catcode_table(&mut self, init: bool) {
        let number = self.ex.scan_int();
        let Ok(number) = u16::try_from(number) else {
            self.diag(DiagnosticKind::InvalidCatcodeTable);
            return;
        };
        if number > 0x7FFF || number == self.ex.lexer().catcode_table() {
            self.diag(DiagnosticKind::InvalidCatcodeTable);
            return;
        }
        if init {
            self.ex.lexer_mut().init_catcode_table(number);
        } else {
            self.ex.lexer_mut().save_catcode_table(number);
        }
    }

    fn do_closein(&mut self) {
        let number = self.scan_stream_number();
        let at = stream_index(number).expect("a stream number is 0 to 15");
        self.ex.close_read(at);
    }

    /// \read<n> to <control sequence> (tex.web:22928): the next line of the
    /// stream becomes the body of a macro with no parameters.  The line is
    /// stored unexpanded, so a macro on it is not called until the
    /// definition is used.
    ///
    /// `\readline` is the same command with `chr_code=1`
    /// (pdftex.web:31850): the line is taken literally, character by
    /// character, which is how expl3 reads a data file.
    fn terminal_read_context(&self) -> Vec<crate::expand::ContextEntry> {
        let mut entries = vec![crate::expand::ContextEntry {
            description: "<read *> ".to_string(),
            before: String::new(),
            after: String::new(),
            bottom: false,
            top: true,
        }];
        if let Some(mut bottom) = self
            .ex
            .context_entries()
            .into_iter()
            .find(|entry| entry.bottom)
        {
            bottom.top = false;
            entries.push(bottom);
        }
        entries
    }

    fn do_read(&mut self, raw: bool) {
        // \read takes any integer (tex.web:22937): a number that is not a
        // stream reads the terminal, which this engine does not have, and TeX
        // makes that fatal in the nonstop modes.  latex.ltx relies on it: the
        // \read -1 in its "LaTeX requires expl3" branch is there to stop the
        // run.
        let number = self.ex.scan_int();
        // `to` is a keyword, not a command: it is letters, scanned and
        // dropped, and a missing one is reported and skipped over
        // (tex.web:22928).
        if !self.ex.scan_keyword(b"to") {
            self.diag(DiagnosticKind::MissingTo);
        }
        let Some((token, _)) = self.ex.next_r_token() else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let Token::Cs(cs) = token else {
            self.diag(DiagnosticKind::NotACommand);
            return;
        };
        // `\read` with a number outside the streams reads the terminal
        // (tex.web:9455): `read_toks` begins a file-reading level named
        // `*`, then `get_next` makes that fatal in the nonstop modes
        // (tex.web:9495).  This engine has no terminal, so it is fatal in
        // every mode.
        if !(0..=15).contains(&number) {
            let entries = self.terminal_read_context();
            self.fatal_error(
                "*** (cannot \\read from terminal in nonstop modes)",
                Some(entries),
            );
            return;
        }
        let at = stream_index(number).expect("a stream number is 0 to 15");
        let body = if raw {
            self.ex.read_line_raw(at)
        } else {
            self.ex.read_line(at)
        };
        self.ex.define_read(cs, body);
    }
    /// `\errmessage{text}` (tex.web:1315): the text is expanded, printed
    /// after a `!`, and `\errhelp` follows it.
    ///
    /// TeX stops and waits for a response in the interactive modes.  This
    /// engine has no keyboard, so the message is a diagnostic and the run
    /// goes on -- what TeX does in `\nonstopmode`.
    fn do_errmessage(&mut self) {
        let tokens = self.ex.scan_tokens(true);
        self.report_pending_diagnostics();
        let text = print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &tokens);
        let err_help = self.ex.eqtb().toks_par(ToksPar::ErrHelp).to_vec();
        let help = if !err_help.is_empty() {
            Some(print::show_tokens(
                self.ex.lexer(),
                self.ex.eqtb(),
                &err_help,
            ))
        } else if self.long_help_seen {
            Some(String::from("(That was another \\errmessage.)"))
        } else {
            if self.ex.eqtb().interaction() != Interaction::ErrorStop {
                self.long_help_seen = true;
            }
            Some(String::from(
                "This error message was generated by an \\errmessage\n\
                 command, so I can't give any explicit help.\n\
                 Pretend that you're Hercule Poirot: Examine all clues,\n\
                 and deduce the truth by order and method.",
            ))
        };
        // `error` prints a period after the message before the context
        // (tex.web:1884).
        self.write_line(&format!("! {text}."));
        // `show_context` comes before the help text (tex.web:1884-1892).
        if self.show_context() {
            self.push_line_break();
        }
        if let Some(help) = help {
            self.write_line(&help);
        }
        self.diag(DiagnosticKind::ErrorMessage(text));
    }

    /// `\write` (tex.web:24847): a stream number, then the token list.
    ///
    /// The list is expanded as it is scanned, which is what `\immediate`
    /// writes.  A deferred `\write` keeps its tokens in a whatsit until the
    /// page is shipped, and this engine has no whatsit yet, so it writes now
    /// and says so.
    fn do_write(&mut self, immediate: bool) {
        let stream = self.scan_write_stream();
        // `\write` scans its list without expanding it (tex.web:24708): the
        // macros are expanded when the text is written, which is now for
        // `\immediate` and at shipout for a whatsit.
        // `old_mode:=mode; mode:=0` around the scan (tex.web:24881): the
        // text is not in any list, and a `\tracingcommands` line says
        // `no mode` until the braces are balanced again.
        self.ex.set_no_mode(true);
        let tokens: Vec<Token> = self
            .ex
            .scan_tokens(false)
            .into_iter()
            .map(|(token, _)| token)
            .collect();
        self.ex.set_no_mode(false);
        if immediate {
            self.write_token_list(stream, &tokens);
        } else {
            self.append_whatsit(Node::write(stream, tokens));
        }
    }

    /// Put a stored `\write` list on its stream: `write_out`
    /// (tex.web:24847).  The tokens are expanded here, so a deferred write
    /// sees the meanings \protect and its macros have when the page ships,
    /// which is what LaTeX's `\protected@write` relies on.
    fn write_token_list(&mut self, stream: i32, tokens: &[Token]) {
        self.ex.set_no_mode(true);
        let expanded = self.ex.expand_token_list(tokens);
        self.ex.set_no_mode(false);
        self.drain_trace();
        self.report_pending_diagnostics();
        let text = print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &expanded);
        self.write_to(stream, &text);
    }

    /// `\shipout` (tex.web:12640): the page joins the output list, and every
    /// deferred \write inside it runs now, in the order the page would draw
    /// them.
    fn ship(&mut self, node: Node) {
        self.ex.prepare_mag();
        // \count0 through \count9 are read now, not when the file is written:
        // an output routine sets them per page (tex.web:12650).
        let mut counts = [0i32; 10];
        for (index, slot) in counts.iter_mut().enumerate() {
            *slot = self
                .ex
                .eqtb()
                .count(u16::try_from(index).expect("ten counters"));
        }
        // `ship_out` prints the tracing header and box before it ships the
        // box, whose whatsits then run the deferred writes (tex.web:12687).
        let tracing = self.ex.eqtb().int_par(IntPar::TracingOutput) > 0;
        if tracing {
            self.trace_shipout(&node, &counts);
        } else if self.ex.lexer().has_file_source() {
            self.print_shipout_page(&counts);
        }
        self.warn_missing_in_shipped_box(&node);
        let mut actions = Vec::new();
        {
            /// `4736286 = 1in, the funny DVI origin offset` (pdftex.web:36175).
            const INCH: i32 = 4_736_286;
            let dims = node.dims();
            let eqtb = self.ex.eqtb();
            let h_offset = eqtb.dimen_par(DimenPar::HOffset);
            let v_offset = eqtb.dimen_par(DimenPar::VOffset);
            let page_height = match eqtb.dimen_par(DimenPar::PdfPageHeight) {
                0 => dims
                    .height
                    .saturating_add(dims.depth)
                    .saturating_add(v_offset.saturating_mul(2))
                    .saturating_add(INCH.saturating_mul(2)),
                height => height,
            };
            visit_positions_with_context(&node, &mut |node, h, v, in_leaders| match node {
                Node::Write(w) if !in_leaders => {
                    if w.stream == show::LATE_LUA_CODE_STREAM {
                        actions.push(ShipWrite::LateLua {
                            tokens: w.tokens.clone(),
                        });
                    } else if w.stream == show::LATE_LUA_FUNCTION_STREAM {
                        let digits: String = w
                            .tokens
                            .iter()
                            .filter_map(|token| match token {
                                Token::Char(ch, _) => Some(*ch),
                                _ => None,
                            })
                            .collect();
                        if let Ok(id) = digits.parse::<i32>() {
                            actions.push(ShipWrite::LateLuaFunction { id });
                        }
                    } else if w.stream >= show::CLOSEOUT_STREAM_BASE {
                        actions.push(ShipWrite::CloseOut {
                            number: w.stream - show::CLOSEOUT_STREAM_BASE,
                        });
                    } else if w.stream >= show::OPENOUT_STREAM_BASE {
                        actions.push(ShipWrite::OpenOut {
                            number: w.stream - show::OPENOUT_STREAM_BASE,
                            name: w.tokens.clone(),
                        });
                    } else {
                        actions.push(ShipWrite::Write {
                            stream: w.stream,
                            tokens: w.tokens.clone(),
                        });
                    }
                }
                Node::SavePos => actions.push(ShipWrite::SavePos {
                    x: h.saturating_add(h_offset).saturating_add(INCH),
                    y: page_height.saturating_sub(v).saturating_sub(INCH),
                }),
                Node::Special(special) => actions.push(ShipWrite::Special {
                    text: special.text.clone(),
                }),
                _ => {}
            });
        }
        for action in actions {
            match action {
                ShipWrite::OpenOut { number, name } => {
                    let name: String = name
                        .iter()
                        .filter_map(|token| match token {
                            Token::Char(ch, _) => Some(*ch),
                            _ => None,
                        })
                        .collect();
                    self.open_write_stream(number, open_name(name));
                }
                ShipWrite::Write { stream, tokens } => {
                    self.write_token_list(stream, &tokens);
                }
                ShipWrite::CloseOut { number } => self.close_write_stream(number),
                ShipWrite::SavePos { x, y } => {
                    self.last_x_pos = x;
                    self.last_y_pos = y;
                    self.ex.set_last_position(x, y);
                }
                ShipWrite::Special { text } => self.warn_non_pdf_special(&text),
                ShipWrite::LateLua { tokens } => {
                    let expanded = self.ex.expand_token_list(&tokens);
                    let code = print::tokens_to_string(self.ex.lexer(), self.ex.eqtb(), &expanded);
                    self.ex.run_lua_code(code.as_bytes());
                }
                ShipWrite::LateLuaFunction { id } => self.ex.run_lua_function(id, false),
            }
        }
        if !tracing && self.ex.lexer().has_file_source() {
            self.push_char(']');
            // With `\tracingstats>1` TeX's ship_out ends the page marker line
            // with the memory report (`tex.web:12713`); the gate filters that
            // report away, but its newline is what separates `[1]` from the
            // next page's `[1]`.
            if self.ex.eqtb().int_par(IntPar::TracingStats) > 1 {
                self.push_line_break();
            }
        }
        self.page_counts.push(counts);
        self.pages.push(node);
    }

    /// LuaTeX's PDF backend reports a missing glyph while writing it out
    /// (`output_one_char`, luatexdir/pdf/pdffont.c:46, which calls
    /// `char_warning` through `lua_glyph_not_found_callback`).  The test
    /// suite compares that transcript while this engine writes DVI, so mirror
    /// the warning for every missing glyph in the shipped box.
    fn warn_missing_in_shipped_box(&mut self, node: &Node) {
        if self.ex.lexer().personality() != Personality::LuaTeX
            || self.ex.eqtb().int_par(IntPar::TracingLostChars) <= 0
        {
            return;
        }
        let mut missing = Vec::new();
        self.collect_missing_glyphs_in_box(node, &mut missing);
        for (font, ch) in missing {
            self.emit_missing_character_in(font, ch);
        }
    }

    fn collect_missing_glyphs_in_box(&self, node: &Node, out: &mut Vec<(u16, u32)>) {
        match node {
            Node::HList(h) => {
                for child in &h.list {
                    self.collect_missing_glyphs_in_box(child, out);
                }
            }
            Node::VList(v) => {
                for child in &v.list {
                    self.collect_missing_glyphs_in_box(child, out);
                }
            }
            Node::Glyph(g) if self.glyph_is_missing(g.font, g.ch) => {
                out.push((g.font, g.ch));
            }
            _ => {}
        }
    }

    /// pdfTeX's `pdf_special` with a non-PDF special in PDF mode
    /// (`pdftex.web:16436, 18723`): the page writer ignores it and writes the
    /// warning, with the first 65 characters of its text after `<special>`.
    fn warn_non_pdf_special(&mut self, text: &[u8]) {
        if self.ex.lexer().personality() != Personality::PdfTeX
            || self.ex.eqtb().int_par(IntPar::Pdfoutput) <= 0
        {
            return;
        }
        let starts = |prefix: &[u8]| text.starts_with(prefix);
        if text.is_empty()
            || starts(pdf_whatsit::PREFIX)
            || starts(b"PDF:")
            || starts(b"pdf:")
            || starts(b"SRC:")
            || starts(b"src:")
        {
            return;
        }
        self.write_line("Non-PDF special ignored!");
        let shown = String::from_utf8_lossy(&text[..text.len().min(65)]).into_owned();
        if text.len() > 65 {
            self.write_line(&format!("<special> {shown}..."));
        } else {
            self.write_line(&format!("<special> {shown}"));
        }
    }

    /// The `[count0.count1...` progress line `ship_out` always writes
    /// (tex.web:12690): a separating space when the transcript is mid-line,
    /// and a new line when the bracket would run past `max_print_line`.
    fn print_shipout_page(&mut self, counts: &[i32; 10]) {
        let max_print = max_print_line(self.ex.lexer().has_file_source());
        if self.term_column > max_print - 9 {
            self.push_line_break();
        } else if self.term_column > 0 || self.column > 0 {
            self.push_char(' ');
        }
        self.push_char('[');
        let mut last = 9;
        while last > 0 && counts[last] == 0 {
            last -= 1;
        }
        for (index, &value) in counts[..=last].iter().enumerate() {
            if index > 0 {
                self.push_char('.');
            }
            self.push_text(&value.to_string());
        }
    }

    /// The `\tracingoutput>0` part of `ship_out` (tex.web:12687): a blank
    /// line, `Completed box being shipped out [count0.count1...]`, then
    /// `show_box` at `\showboxdepth`/`\showboxbreadth`, and the blank line
    /// `end_diagnostic(true)` adds after it (tex.web:5284).
    fn trace_shipout(&mut self, node: &Node, counts: &[i32; 10]) {
        /// `max_print_line` (tex.web:402), also used by `\message`.
        const MAX_PRINT_LINE: usize = 79;
        // `print_nl(""); print_ln` before the header (tex.web:12688).
        self.write_line("");
        self.push_text("Completed box being shipped out");
        if self.term_column > MAX_PRINT_LINE - 9 {
            self.push_line_break();
        } else if self.term_column > 0 || self.column > 0 {
            self.push_text(" ");
        }
        // The counter list runs from count0 through the last nonzero
        // count(j), with a period between them and trailing zeros omitted
        // (tex.web:12694).
        let mut last = 9;
        while last > 0 && counts[last] == 0 {
            last -= 1;
        }
        self.push_text("[");
        for (index, &value) in counts[..=last].iter().enumerate() {
            if index > 0 {
                self.push_text(".");
            }
            self.push_text(&value.to_string());
        }
        self.push_text("]");
        let dump = show::Printer::new(self.ex.lexer(), self.ex.eqtb()).box_dump(node);
        self.push_text(&dump);
        // `show_box` ends with `print_ln`, and `end_diagnostic(true)` then
        // starts the blank line after the listing (tex.web:3897, 5284).
        self.push_line_break();
        self.push_line_break();
    }

    /// One line to stream `number`.
    ///
    /// Streams 0 to 15 are files; a number below zero, and 16 and up, are the
    /// log and the terminal, which this engine has as one transcript
    /// (tex.web:24856).  A file that is not open is the terminal too, and TeX
    /// says nothing about it: `write_out` (tex.web:24852) only checks
    /// `write_open` and falls through to the terminal.  LaTeX depends on
    /// that -- its `\immediate\write` to a stream it never opened is meant to
    /// be a message, not an error.
    fn write_to(&mut self, number: i32, text: &str) {
        // web2c's `\write18` runs (or refuses) a shell command and logs it
        // (tex.ch:4501).  Prelum runs no shell; in TeX Live's default
        // restricted mode a command that is not on the allowed list reports
        // `disabled (restricted)`.
        if number == 18 {
            let line = format!("runsystem({text})...disabled (restricted).");
            self.write_log_only(&line);
            self.push_log_line_break();
            return;
        }
        if let Some(at) = stream_index(number) {
            if let Some(stream) = &mut self.streams[at] {
                stream.text.push_str(text);
                stream.text.push('\n');
                return;
            }
        }
        if number == 17 {
            self.write_log_only(text);
        } else {
            self.write_out(text);
        }
    }

    /// A `\write` to the log-only pseudo-stream (tex.web:24855): it ends the
    /// transcript line but does not touch the terminal's line offset.
    fn write_log_only(&mut self, text: &str) {
        if self.term_column > 0 || self.column > 0 {
            self.push_log_line_break();
        }
        let max = max_print_line(self.ex.lexer().has_file_source());
        for c in text.chars() {
            self.transcript.push(c);
            if c == '\n' {
                self.column = 0;
            } else {
                self.column += 1;
                if max > 0 && self.column >= max {
                    self.push_log_line_break();
                }
            }
        }
        self.push_log_line_break();
    }

    /// The stream number of `\openout` and `\openin`: `scan_four_bit_int`
    /// (tex.web:8643).  A number that is not one is reported and becomes
    /// zero, and the name after it is still read — which is why
    /// `\openout-'78terminal` opens stream 0 on `8terminal` rather than
    /// leaving the word to be typeset.
    fn scan_stream_number(&mut self) -> i32 {
        let number = self.ex.scan_int();
        if (0..=15).contains(&number) {
            number
        } else {
            self.diag(DiagnosticKind::BadNumber(number));
            0
        }
    }

    /// The stream number of `\write`, `\closeout` and `\closein`:
    /// below zero is 17 and above 15 is 16, the two pseudo-streams that
    /// stand for the log and the terminal, and no number is ever wrong
    /// (tex.web:24685).
    fn scan_write_stream(&mut self) -> i32 {
        let number = self.ex.scan_int();
        if number < 0 {
            17
        } else if number > 15 && number != 18 {
            16
        } else {
            number
        }
    }

    /// \openout (tex.web:24930): `\openout<number>=<file name>`.
    fn do_openout(&mut self, immediate: bool) {
        let number = self.scan_stream_number();
        self.skip_optional_equals();
        let Some(name) = self.scan_file_name() else {
            self.diag(DiagnosticKind::MissingFileName);
            return;
        };
        // TeX opens the file when the page ships, through a whatsit.
        // `\immediate` opens it now; otherwise the whatsits node carries the
        // name as written until the page is shipped (and the `.tex`
        // extension and the already-open check happen then, in
        // `open_write_stream`).
        if immediate {
            let name = open_name(name);
            self.open_write_stream(number, name);
        } else {
            let tokens: Vec<Token> = name
                .chars()
                .map(|ch| Token::Char(ch, Catcode::Other))
                .collect();
            self.append_whatsit(Node::write(show::OPENOUT_STREAM_BASE + number, tokens));
        }
    }

    /// Open an output stream: the `\openout` whatsit's action at ship time.
    fn open_write_stream(&mut self, number: i32, name: String) {
        let at = stream_index(number).expect("a stream number is 0 to 15");
        if self.streams[at].is_some() {
            self.diag(DiagnosticKind::StreamAlreadyOpen { number });
            return;
        }
        let trace_name = name.clone();
        self.streams[at] = Some(Stream {
            name,
            text: String::new(),
        });
        if log_openout_enabled() {
            self.trace_openout(number, &trace_name);
        }
    }

    /// web2c's log_openout trace (`tex.ch:4572`): after the stream opens,
    /// the log gets `\openout<n> = `name'.` followed by a blank line.
    /// With tracingonline <= 0 the selector is log_only, so the line breaks
    /// end the transcript line without moving the terminal's column.
    fn trace_openout(&mut self, number: i32, name: &str) {
        let line = format!("\\openout{number} = `{name}'.");
        let max = max_print_line(self.ex.lexer().has_file_source());
        if self.ex.eqtb().int_par(IntPar::TracingOnline) > 0 {
            if self.term_column > 0 || self.column > 0 {
                self.push_line_break();
            }
            for c in line.chars() {
                self.push_char(c);
                if max > 0 && self.column >= max {
                    self.push_line_break();
                }
            }
            self.push_line_break();
            self.push_line_break();
        } else {
            if self.term_column > 0 || self.column > 0 {
                self.push_log_line_break();
            }
            for c in line.chars() {
                self.transcript.push(c);
                self.column += 1;
                if max > 0 && self.column >= max {
                    self.push_log_line_break();
                }
            }
            self.push_log_line_break();
            self.push_log_line_break();
        }
    }

    /// Close an output stream: the `\closeout` whatsit's action at ship time.
    fn close_write_stream(&mut self, number: i32) {
        let Some(at) = stream_index(number) else {
            return;
        };
        if let Some(stream) = self.streams[at].take() {
            self.flush(stream);
        }
    }

    /// \insert<n>{<vertical material>} (tex.web:21191): the material becomes
    /// an insertion of class n, which shrinks the page's goal by its height
    /// instead of joining the page.
    fn do_insert(&mut self) {
        let number = self.ex.scan_int();
        let class = match u8::try_from(number) {
            Ok(class) if class < 255 => class,
            Ok(_) => {
                // Box 255 is the page itself, so TeX changes it to 0.
                self.diag(DiagnosticKind::Insert255);
                0
            }
            Err(_) => {
                self.diag(DiagnosticKind::BadRegisterCode(number));
                return;
            }
        };
        let line = self.ex.lexer().line();
        if !self.scan_left_brace() {
            return;
        }
        self.push_level(Mode::InternalVertical, self.ex.lexer().line() as i32);
        self.ex.begin_group();
        // The insertion's own list starts a fresh paragraph shape
        // (tex.web:21209).
        self.normal_paragraph();
        self.push_group_with(
            Group::Box {
                target: BoxTarget::Insert {
                    class,
                    spec: Target::Natural,
                    split_top: box_glue(self.ex.eqtb().glue_par(GluePar::SplitTopSkip)),
                    split_depth: self.ex.eqtb().dimen_par(DimenPar::SplitMaxDepth),
                    float_cost: self.ex.eqtb().int_par(IntPar::FloatingPenalty),
                },
                kind: BoxKind::Vbox,
            },
            GroupInfo {
                code: 11,
                line,
                show: GroupShow::Insert { class },
            },
        );
    }

    /// \closeout (tex.web:24956): the stream's file is written and the number
    /// is free again.
    ///
    /// Closing a stream that is not open is not an error: TeX closes only
    /// when `write_open[j]` is true and says nothing otherwise
    /// (tex.web:24923), which is what latex.ltx relies on when it closes
    /// stream 15 a second time.
    fn do_closeout(&mut self, immediate: bool) {
        let number = self.scan_write_stream();
        // 16 and 17 are the log and the terminal, which this engine has as
        // one transcript that is never closed, so there is nothing to do.
        if let Some(at) = stream_index(number) {
            if immediate {
                if let Some(stream) = self.streams[at].take() {
                    self.flush(stream);
                }
            } else {
                self.append_whatsit(Node::write(
                    show::CLOSEOUT_STREAM_BASE + number,
                    Vec::new(),
                ));
            }
        }
    }

    /// Hand one finished stream to the host.
    fn flush(&mut self, stream: Stream) {
        let written = match &mut self.sink {
            Some(sink) => sink.write(&stream.name, &stream.text),
            // With no sink there is nowhere to put it, and nothing is wrong:
            // the engine was used as a library and did not ask for files.
            None => true,
        };
        if !written {
            self.diag(DiagnosticKind::WriteFailed { name: stream.name });
        }
    }

    /// Close every open stream, as `close_files` does at `\end`
    /// (tex.web:20490).
    fn close_streams(&mut self) {
        for at in 0..self.streams.len() {
            if let Some(stream) = self.streams[at].take() {
                self.flush(stream);
            }
        }
    }

    /// The `=` between a stream number and a file name, if there is one.
    fn skip_optional_equals(&mut self) {
        if let Some(token) = self.ex.next_expanded() {
            if !matches!(token, Token::Char('=', _)) {
                let span = self.ex.lexer().span();
                self.ex.push_back((token, span));
            }
        }
    }

    /// `start_input`/`end_file_reading` (tex.web:10392, 7572): the transcript
    /// names a file as `(name` when it opens and closes it with `)`.
    fn trace_files(&mut self) {
        let notices: Vec<crate::expand::Notice> = self
            .ex
            .take_notices()
            .into_iter()
            .map(|(_, notice)| notice)
            .collect();
        for notice in notices {
            self.trace_notice(notice);
        }
    }

    fn trace_notice(&mut self, notice: crate::expand::Notice) {
        let stack_levels = self.ex.eqtb().int_par(IntPar::TracingStackLevels);
        match notice {
            crate::expand::Notice::Warning { text, context } => {
                self.write_line(&text);
                if let Some(context) = &context {
                    self.show_context_with(Some(context));
                }
            }
            crate::expand::Notice::FileOpen(name) => {
                if let Some(traced) = crate::expand::pseudo_file_traced(&name) {
                    if traced {
                        let max_print = max_print_line(self.ex.lexer().has_file_source());
                        if self.term_column > max_print.saturating_sub(3) {
                            if self.column > 0 || self.term_column > 0 {
                                self.push_line_break();
                            }
                        } else if self.term_column > 0 || self.column > 0 {
                            self.push_char(' ');
                        }
                        self.push_text("( ");
                    }
                    return;
                }
                let max_print = max_print_line(self.ex.lexer().has_file_source());
                if self.term_column + name.chars().count() > max_print - 2 {
                    self.push_line_break();
                } else if self.term_column > 0 || self.column > 0 {
                    self.push_char(' ');
                }
                self.push_char('(');
                self.push_text(&name);
                if stack_levels > 0 {
                    // tracingstacklevels.ch: after `(name`, print_ln, then
                    // `~` with `input_ptr-1` dots (or a second `~` when
                    // the depth reaches the threshold) and `INPUT name`.
                    self.push_line_break();
                    let depth = self.ex.lexer().depth() as i32;
                    let v = (depth - 1).max(0);
                    let mut line = String::from("~");
                    if v < stack_levels {
                        for _ in 0..v {
                            line.push('.');
                        }
                    } else {
                        line.push('~');
                    }
                    line.push_str("INPUT ");
                    line.push_str(name.strip_prefix("./").unwrap_or(&name));
                    self.push_text(&line);
                    self.push_line_break();
                }
            }
            crate::expand::Notice::FileClose {
                lines,
                context,
                prints_paren,
            } => {
                for line in lines {
                    self.write_line(&line);
                }
                if let Some(context) = &context {
                    self.show_context_with(Some(context));
                }
                if prints_paren {
                    self.push_char(')');
                }
            }
        }
    }

    /// `final_cleanup` (tex.web:24386): a file still open when the run ends
    /// is closed with ` )` -- the space is TeX's.
    fn trace_open_files_at_end(&mut self) {
        let open = self.ex.open_paren_file_count();
        for _ in 0..open {
            self.push_text(" )");
        }
    }

    /// `show_context` (tex.web:6765): print where the scanner is.
    ///
    /// The current level is always shown; with `\errorcontextlines<0`
    /// (LaTeX's `test2e.tex` sets -1) the bottom file line follows and the
    /// intermediate levels are omitted, which is the common case.  The
    /// pseudoprint widths are TeX's `error_line` and `half_error_line`
    /// (72 and 42, tex.web:399-400).
    fn show_context(&mut self) -> bool {
        self.show_context_with(None)
    }

    fn show_context_with(&mut self, context: Option<&[crate::expand::ContextEntry]>) -> bool {
        // A saved context can outlive the file level: an error raised at the
        // end of an input file is reported after the lexer has popped it.
        if context.is_none() && !self.ex.lexer().has_file_source() {
            return false;
        }
        let entries = match context {
            Some(entries) => entries.to_vec(),
            None => self.ex.context_entries(),
        };
        if entries.is_empty() {
            return false;
        }
        let limit = self.ex.eqtb().int_par(IntPar::ErrorContextLines);
        let mut nn: i32 = -1;
        for entry in &entries {
            let bottom = entry.bottom;
            if entry.top || bottom || nn < limit {
                self.show_context_entry(entry);
                nn += 1;
            } else if nn == limit {
                self.write_line("...");
                nn += 1;
            }
            if bottom {
                break;
            }
        }
        // `show_context` leaves the second line of the last entry without a
        // newline.  Callers that print a following line use `write_line`
        // (which starts a fresh line when needed); a file closing right after
        // its warning appends `)` on the current line (tex.web:6772).
        true
    }

    fn show_context_entry(&mut self, entry: &crate::expand::ContextEntry) {
        let error_line = error_line();
        let half_error_line = half_error_line(error_line);
        let before = entry.before.clone();
        let after = entry.after.clone();
        let first_count = before.chars().count();
        let chars: Vec<char> = format!("{before}{after}").chars().collect();
        let total = chars.len();
        let first_count = first_count.min(total);
        let l = entry.description.chars().count();
        let mut line = entry.description.clone();
        let n = if l + first_count <= half_error_line {
            line.extend(&chars[..first_count]);
            l + first_count
        } else {
            line.push_str("...");
            let start = (l + first_count - half_error_line + 3).min(first_count);
            line.extend(&chars[start..first_count]);
            half_error_line
        };
        self.write_line(&line);
        let trick_count = (first_count + 1 + error_line - half_error_line).max(error_line);
        let m = trick_count.min(total).saturating_sub(first_count);
        let mut second = " ".repeat(n);
        if n + m <= error_line {
            second.extend(&chars[first_count..(first_count + m).min(total)]);
        } else {
            let take = error_line.saturating_sub(n + 3);
            second.extend(&chars[first_count..(first_count + take).min(total)]);
            second.push_str("...");
        }
        let max = max_print_line(self.ex.lexer().has_file_source());
        for c in second.chars() {
            self.push_char(c);
            if c != '\n' && max > 0 && self.column >= max {
                self.push_line_break();
            }
        }
    }

    /// `fatal_error` (tex.web:2062): `! Emergency stop.`, the context, and
    /// the one-line help, then the run ends.
    fn fatal_error(
        &mut self,
        help: &str,
        context: Option<Vec<crate::expand::ContextEntry>>,
    ) {
        self.write_line("! Emergency stop.");
        if self.show_context_with(context.as_deref()) {
            self.push_line_break();
        }
        self.write_line(help);
        self.stop = Some(Stop::Fatal);
    }

    /// Print one diagnostic in TeX's error shape, then the context.
    ///
    /// `\errmessage` has already printed its own text, so its
    /// `ErrorMessage` diagnostic is not printed again.
    fn report_error(&mut self, kind: &DiagnosticKind) {
        self.report_error_with(kind, None);
    }

    fn report_diagnostic(&mut self, diagnostic: &Diagnostic) {
        self.report_error_with(&diagnostic.kind, diagnostic.context.as_deref());
    }

    fn report_error_with(
        &mut self,
        kind: &DiagnosticKind,
        context: Option<&[crate::expand::ContextEntry]>,
    ) {
        if matches!(kind, DiagnosticKind::ErrorMessage(_)) {
            return;
        }
        // `char_warning` is a diagnostic, not an error while
        // `\tracinglostchars` is 1 or 2: it prints the message between
        // `begin_diagnostic` and `end_diagnostic(false)` (tex.web:11299),
        // with no `!` prefix and no context lines.  At 3 and above the
        // TeX Live change promotes it to a full error with the character
        // code in hex (char-warning-pdftex.ch:33).
        if let DiagnosticKind::MissingCharacter { ch, font, suffix } = kind {
            let level = self.ex.eqtb().int_par(IntPar::TracingLostChars);
            let is_error = if self.personality() == Personality::LuaTeX {
                level == 3 || level > 4
            } else {
                level > 2
            };
            if is_error {
                let text = format!(
                    "! Missing character: There is no {}{} in font {}.",
                    crate::diag::print_ascii(*ch),
                    suffix,
                    font
                );
                self.write_line(&text);
                if self.show_context_with(context) {
                    self.push_line_break();
                }
            } else {
                self.write_line(&kind.to_string());
            }
            return;
        }
        if !self.ex.lexer().has_file_source() && context.is_none() {
            return;
        }
        if let DiagnosticKind::ParagraphEnded { runaway, .. } = kind {
            self.write_line("Runaway argument?");
            if !runaway.is_empty() {
                self.write_line(runaway);
            }
        }
        if let DiagnosticKind::FileEndedScanningDefinition { runaway, .. } = kind {
            self.write_line("Runaway definition?");
            if !runaway.is_empty() {
                self.write_line(&format!("->{runaway}"));
            }
        }
        let mut message = kind.to_string();
        if !matches!(message.chars().last(), Some('.' | '!' | '?')) {
            message.push('.');
        }
        self.write_line(&format!("! {message}"));
        if self.show_context_with(context) {
            self.push_line_break();
        }
        // `<Put help message on the transcript file>` (tex.web:2022-2032):
        // the help lines follow the context, and in batch mode they go to the
        // transcript without the terminal.
        let help = match kind {
            DiagnosticKind::XeTeXImageError { .. } => Some(
                "The requested image couldn't be read because\n\
                 it was not a recognized image format.",
            ),
            DiagnosticKind::UndefinedControlSequence { .. } => Some(
                "The control sequence at the end of the top line\n\
                 of your error message was never \\def'ed. If you have\n\
                 misspelled it (e.g., `\\hobx'), type `I' and the correct\n\
                 spelling (e.g., `I\\hbox'). Otherwise just continue,\n\
                 and I'll forget about whatever was undefined.",
            ),
            DiagnosticKind::ImproperDirection(_) => {
                Some("Sorry, this optional e-TeX feature has been disabled.")
            }
            DiagnosticKind::MissingEndCsname => Some(
                "The control sequence marked <to be read again> should\n\
                 not appear between \\csname and \\endcsname.",
            ),
            DiagnosticKind::BadRegisterCode(_) => Some(
                "A register number must be between 0 and 32767.\n\
                 I changed this one to zero.",
            ),
            DiagnosticKind::ExtraConditionalDelimiter { .. } => {
                Some("I'm ignoring this; it doesn't match any \\if.")
            }
            DiagnosticKind::MisplacedAlignCommand { command } => match *command {
                "\\noalign" => Some(
                    "I expect to see \\noalign only after the \\cr of\n\
                     an alignment. Proceed, and I'll ignore this case.",
                ),
                "\\omit" => Some(
                    "I expect to see \\omit only after tab marks or the \\cr of\n\
                     an alignment. Proceed, and I'll ignore this case.",
                ),
                _ => Some(
                    "I can't figure out why you would want to use a tab mark\n\
                     or \\cr or \\span just now. If something like a right brace\n\
                     up above has ended a previous alignment prematurely,\n\
                     you're probably due for more error messages, and you\n\
                     might try typing `S' now just to see what is salvageable.",
                ),
            },
            DiagnosticKind::InvalidCharacter => Some(
                "A funny symbol that I can't read has just been input.\n\
                 Continue, and I'll forget that it ever happened.",
            ),
            DiagnosticKind::ArgumentExtraBrace { .. } => Some(
                "I've run across a `}' that doesn't seem to match anything.\n\
                 For example, `\\def\\a#1{...}' and `\\a}' would produce\n\
                 this error. If you simply proceed now, the `\\par' that\n\
                 I've just inserted will cause me to report a runaway\n\
                 argument that might be the root of the problem. But if\n\
                 your `}' was spurious, just type `2' and it will go away.",
            ),
            DiagnosticKind::BadInteractionMode(_) => Some(
                "Modes are 0=batch, 1=nonstop, 2=scroll, and\n\
                 3=errorstop. Proceed, and I'll ignore this case.",
            ),
            DiagnosticKind::MissingMathShiftInserted => Some(
                "I've inserted a begin-math/end-math symbol since I think\n\
                 you left one out. Proceed, with fingers crossed.",
            ),
            DiagnosticKind::MissingRightBrace => Some(
                "I've inserted something that you may have forgotten.\n\
                 (See the <inserted text> above.)\n\
                 With luck, this will get me unwedged. But if you\n\
                 really didn't forget anything, try typing `2' now; then\n\
                 my insertion and my current dilemma will both disappear.",
            ),
            DiagnosticKind::MissingCrInserted => {
                Some("I'm guessing that you meant to end an alignment here.")
            }
            DiagnosticKind::InfiniteGlueShrinkageInSplit => Some(
                "The box you are \\vsplitting contains some infinitely\n\
                 shrinkable glue, e.g., `\\vss' or `\\vskip 0pt minus 1fil'.\n\
                 Such glue doesn't belong there; but you can safely proceed,\n\
                 since the offensive shrinkability has been made finite.",
            ),
            DiagnosticKind::OutputLoop { .. } => Some(
                "I've concluded that your \\output is awry; it never does a\n\
                 \\shipout, so I'm shipping \\box255 out myself. Next time\n\
                 increase \\maxdeadcycles if you want me to be more patient!",
            ),
            DiagnosticKind::AccentInMath => Some(
                "I'm changing \\accent to \\mathaccent here; wish me luck.\n\
                 (Accents are not the same in formulas as they are in text.)",
            ),
            DiagnosticKind::TooManyRightBraces => Some(
                "You've closed more groups than you opened.\n\
                 Such booboos are generally harmless, so keep going.",
            ),
            DiagnosticKind::ExtraBrace { .. } => Some(
                "I've deleted a group-closing symbol because it seems to be\n\
                 spurious, as in `$x}$'. But perhaps the } is legitimate and\n\
                 you forgot something else, as in `\\hbox{$x}'. In such cases\n\
                 the way to recover is to insert both the forgotten and the\n\
                 deleted material, e.g., by typing `I$}'.",
            ),
            DiagnosticKind::MissingDelimiter => Some(
                "I was expecting to see something like `(' or `\\{' or\n\
                 `\\}' here. If you typed, e.g., `{' instead of `\\{', you\n\
                 should probably delete the `{' by typing `1' now, so that\n\
                 braces don't get unbalanced. Otherwise just proceed.\n\
                 Acceptable delimiters are characters whose \\delcode is\n\
                 nonnegative, or you can use `\\delimiter <delimiter code>'.",
            ),
            DiagnosticKind::IllegalParameter { .. } => Some(
                "You meant to type ## instead of #, right?\n\
                 Or maybe a } was forgotten somewhere earlier, and things\n\
                 are all screwed up? I'm going to assume that you meant ##.",
            ),
            DiagnosticKind::ExtraMiddle => {
                Some("I'm ignoring a \\middle that had no matching \\left.")
            }
            DiagnosticKind::ExtraRight => {
                Some("I'm ignoring a \\right that had no matching \\left.")
            }
            DiagnosticKind::IncompleteConditional { .. } => Some(
                "The file ended while I was skipping conditional text.\n\
                 This kind of error happens when you say `\\if...' and forget\n\
                 the matching `\\fi'. I've inserted a `\\fi'; this might work.",
            ),
            DiagnosticKind::FileEndedScanningDefinition { .. } => Some(
                "I suspect you have forgotten a `}', causing me\n\
                 to read past where you wanted me to stop.\n\
                 I'll try to recover; but if the error is serious,\n\
                 you'd better type `E' or `X' now and fix your file.",
            ),
            DiagnosticKind::DelimiterNotFound { .. } => Some(
                "If you say, e.g., `\\def\\a1{...}', then you must always\n\
                 put `1' after `\\a', since control sequence names are\n\
                 made up of letters only. The macro here has not been\n\
                 followed by the required stuff, so I'm ignoring it.",
            ),
            DiagnosticKind::ParagraphEnded { .. } => Some(
                "I suspect you've forgotten a `}', causing me to apply this\n\
                 control sequence to too much text. How can we recover?\n\
                 My plan is to forget the whole thing and hope for the best.",
            ),
            DiagnosticKind::CantUseTokenInMode { .. }
            | DiagnosticKind::CantUseInMode { .. }
            | DiagnosticKind::CantUseInVerticalMode { .. }
            | DiagnosticKind::CantUseInHorizontalMode { .. }
            | DiagnosticKind::CantUseInMathMode { .. } => Some(
                "Sorry, but I'm not programmed to handle this case;\n\
                 I'll just pretend that you didn't ask for it.\n\
                 If you're in the wrong mode, you might be able to\n\
                 return to the right one by typing `I}' or `I$' or `I\\par'.",
            ),
            DiagnosticKind::MissingFontIdentifier => Some(
                "I was looking for a control sequence whose\n\
                 current meaning has been defined by \\font.",
            ),
            DiagnosticKind::MissingNumber => Some(
                "A number should have been here; I inserted `0'.\n\
                 (If you can't figure out why I needed to see a number,\n\
                 look up `weird error' in the index to The TeXbook.)",
            ),
            DiagnosticKind::BadCharacterCode(_) => Some(
                "A character number must be between 0 and 255.\n\
                 I changed this one to zero.",
            ),
            DiagnosticKind::BadGlyphNumber(_) => Some(
                "A glyph number must be between 0 and 65535.\n\
                 I changed this one to zero.",
            ),
            DiagnosticKind::BadMathChar(_) => Some(
                "A mathchar number must be between 0 and 32767.\n\
                 I changed this one to zero.",
            ),
            DiagnosticKind::MissingRightParen => Some(
                "I was expecting to see `+', `-', `*', `/', or `)'. Didn't.",
            ),
            DiagnosticKind::DimensionTooLarge => Some(
                "I can't work with sizes bigger than about 19 feet.\n\
                 Continue and I'll use the largest value I can.",
            ),
            DiagnosticKind::ArithmeticOverflow => Some(
                "I can't evaluate this expression,\nsince the result is out of range.",
            ),
            DiagnosticKind::IncompatibleGlueUnits => {
                Some("I'm going to assume that 1mu=1pt when they're mixed.")
            }
            _ => None,
        };
        if let Some(help) = help {
            self.write_line(help);
        }
    }

    /// Send one line to the transcript (`write_out`, tex.web:24847): text
    /// is printed through `print_char`, so it breaks at `max_print_line`
    /// wherever the boundary falls.
    fn write_out(&mut self, text: &str) {
        if self.column > 0 || self.term_column > 0 {
            self.push_line_break();
        }
        let max = max_print_line(self.ex.lexer().has_file_source());
        for c in text.chars() {
            self.push_char(c);
            if c != '\n' && max > 0 && self.column >= max {
                self.push_line_break();
            }
        }
        self.push_line_break();
    }

    /// `\input` (tex.web:10260): read a file name and push that file.
    fn do_input(&mut self) {
        let Some(name) = self.scan_file_name() else {
            self.diag(DiagnosticKind::MissingFileName);
            return;
        };
        let Some((resolved, bytes)) = self
            .ex
            .file_source_mut()
            .and_then(|s| s.read_resolved(&name))
        else {
            self.diag(DiagnosticKind::FileNotFound { name });
            return;
        };
        // TeX appends `.tex` to a name with no extension (tex.web:10260), and
        // the transcript prints the name the file was found under.
        let display = crate::expand::file_display_name(&resolved);
        let bytes = crate::expand::trim_trailing_blanks(&bytes);
        self.push_source(Box::new(BytesSource::file(display, bytes)));
    }

    /// `scan_file_name` (tex.web:10260): the name is the characters up to a
    /// space, and the first token that is not a character is backed up.
    /// `scan_file_name` (tex.web:10206), with the two additions TeX Live
    /// makes: a `{` begins a token list whose text is the name
    /// (tex.ch:1998), and `"` quotes a name that may contain spaces
    /// (tex.ch:1670).
    ///
    /// The driver resolves the name, so the engine only assembles it: no
    /// area, no extension and no search path are added here.
    fn scan_file_name(&mut self) -> Option<String> {
        let was = self.ex.name_in_progress();
        self.ex.set_name_in_progress(true);
        let result = self.scan_file_name_inner();
        self.ex.set_name_in_progress(was);
        result
    }

    fn scan_file_name_inner(&mut self) -> Option<String> {
        // `@<Get the next non-blank non-call token@>`: the first token is
        // read expanded and put back, because only a brace changes how the
        // rest is scanned.
        let (first, span) = self.ex.next_expanded_nonspace()?;
        if matches!(first, Token::Char(_, Catcode::BeginGroup)) {
            // `scan_file_name_braced` scans the group itself (tex.ch:1998),
            // so the opening brace goes back before it looks for one.
            self.ex.push_back((first, span));
            return self.scan_braced_file_name();
        }
        self.ex.push_back((first, span));
        let mut name = String::new();
        let mut quoted = false;
        while let Some(token) = self.ex.next_expanded() {
            match token {
                // A quote delimits the name and is not part of it; inside a
                // quoted name a space is a character.
                Token::Char('"', _) => quoted = !quoted,
                // A space ends the name, and leading spaces are skipped.
                Token::Char(' ', _) if !quoted => {
                    if !name.is_empty() {
                        break;
                    }
                }
                Token::Char(c, Catcode::Letter | Catcode::Other | Catcode::Space) => {
                    name.push(c);
                }
                // Not a character: it ends the name and is put back, so a
                // `\relax` after the name is executed next (tex.ch:1994).
                other => {
                    let span = self.ex.lexer().span();
                    self.ex.push_back((other, span));
                    break;
                }
            }
        }
        (!name.is_empty()).then_some(name)
    }

    /// A `{`-delimited file name (tex.ch:4808): the token list is expanded
    /// and printed the way it would be written out, and every character of
    /// that text is a name character, spaces included.
    fn scan_braced_file_name(&mut self) -> Option<String> {
        let tokens = self.ex.scan_tokens(true);
        let text = print::tokens_to_string(self.ex.lexer(), self.ex.eqtb(), &tokens);
        // `stop_at_space` is false and a quote is a delimiter, so the name is
        // the text with the quotes removed.
        let name: String = text.chars().filter(|&c| c != '"').collect();
        (!name.is_empty()).then_some(name)
    }

    /// The open write stream `\showstream` selects, if any.  showstream.ch:
    /// a value in `0..no_print` (0..=15) naming an open stream redirects the
    /// show output there; -1 (the default), 16 and above, and a closed
    /// stream leave it on the terminal/log transcript.
    fn show_stream_index(&self) -> Option<usize> {
        let n = self.ex.eqtb().int_par(IntPar::ShowStream);
        let at = usize::try_from(n).ok()?;
        if at < 16 && self.streams[at].is_some() {
            Some(at)
        } else {
            None
        }
    }

    fn push_show_stream(&mut self, at: usize, text: &str) {
        if let Some(stream) = self.streams.get_mut(at).and_then(Option::as_mut) {
            stream.text.push_str(text);
        }
    }

    /// \show<token> (\show_whatever\, tex.web:23664): the meaning of a token.
    fn do_show(&mut self) {
        // `get_token` (tex.web:23696) reads one token without expanding or
        // skipping blanks: `\show\test` shows a control sequence that was
        // `\let` to a character, which `next_nonspace` would skip over.
        let Some(token) = self.ex.next_token() else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let mut body = String::new();
        let shown = match token {
            Token::Char(ch, Catcode::Active) => Token::Cs(
                self.ex
                    .lexer_mut()
                    .interner_mut()
                    .intern_active(u32::from(ch)),
            ),
            other => other,
        };
        if let Token::Cs(cs) = shown {
            body.push_str(&print::sprint_cs(self.ex.lexer(), self.ex.eqtb(), cs));
            body.push('=');
            body.push_str(&print::meaning(self.ex.lexer(), self.ex.eqtb(), cs));
        } else {
            body.push_str(&print::describe_token(
                self.ex.lexer(),
                self.ex.eqtb(),
                shown,
            ));
        }
        if let Some(at) = self.show_stream_index() {
            // showstream.ch: print_nl("> ") in a write-stream selector always
            // emits a newline first, and common_ending ends the line without
            // calling error(), so there is no trailing period or context.
            let mut out = String::from("\n> ");
            out.push_str(&body);
            out.push('\n');
            self.push_show_stream(at, &out);
        } else {
            let mut line = String::from("> ");
            line.push_str(&body);
            line.push('.');
            self.write_line(&line);
            if self.show_context() {
                self.push_line_break();
            }
        }
    }

    /// `\beginL`, `\endL`, `\beginR`, `\endR` (etex.ch:3873-3882): a
    /// directive appends a marker where it stands, and the writers order the
    /// runs around it.  It is only legal while `\TeXXeTstate` is positive;
    /// with the switch off e-TeX reports `Improper \beginL` and appends
    /// nothing, which is what this does.
    ///
    /// In a vertical mode the primitive is an `hmode` command and starts a
    /// paragraph first (`vmode+valign` in tex.web:21106), putting itself back
    /// on the input so `\everypar` runs before it appends its marker.
    fn do_direction(&mut self, kind: DirKind, cs: Cs) {
        if self.ex.eqtb().int_par(IntPar::TeXXeTstate) <= 0 {
            self.diag(DiagnosticKind::ImproperDirection(kind.name()));
            return;
        }
        if matches!(self.mode(), Mode::Vertical | Mode::InternalVertical) {
            let span = self.ex.lexer().span();
            self.ex.push_back((Token::Cs(cs), span));
            self.new_graf(true);
            return;
        }
        self.append_whatsit(Node::Dir(kind));
    }

    /// The box packaging `to`/`spread` that `\showgroups` prints after a
    /// box or alignment name (etex.ch:3601).  A zero dimension prints
    /// nothing, because TeX tests `saved(-2)<>0` before deciding `to` over
    /// `spread`.
    fn show_packaging(spec: Target) -> String {
        match spec {
            Target::To(v) if v != 0 => {
                format!(" to{}pt", prelum_box::print_scaled(v))
            }
            Target::Spread(v) if v != 0 => {
                format!(" spread{}pt", prelum_box::print_scaled(v))
            }
            _ => String::new(),
        }
    }

    /// What `<Show the box context>` prints for a box group's saved context
    /// (etex.ch:3608): `\setbox<n>=`, a shift, or a leaders command.
    fn show_box_context(context: BoxContext) -> String {
        match context {
            BoxContext::Plain => String::new(),
            BoxContext::Shift { amount, vertical } => {
                let name = match (vertical, amount > 0) {
                    (true, true) => "moveright",
                    (true, false) => "moveleft",
                    (false, true) => "lower",
                    (false, false) => "raise",
                };
                format!(
                    "\\{name}{}pt",
                    prelum_box::print_scaled(amount.abs())
                )
            }
            BoxContext::SetBox { index, global } => {
                if global {
                    format!("\\global\\setbox{index}=")
                } else {
                    format!("\\setbox{index}=")
                }
            }
            BoxContext::Ship => "\\shipout".to_string(),
            BoxContext::Leader(kind) => match kind {
                LeaderKind::Normal => "\\leaders".to_string(),
                LeaderKind::Centered => "\\cleaders".to_string(),
                LeaderKind::Expanded => "\\xleaders".to_string(),
                LeaderKind::Global => "\\gleaders".to_string(),
            },
        }
    }

    /// The parenthesised annotation `\showgroups` prints after one level
    /// (etex.ch:3541-3590).  The alignment cases are handled by the caller,
    /// which carries TeX's `a` state across levels.
    fn show_group_annotation(show: GroupShow) -> String {
        match show {
            GroupShow::Simple => "({)".to_string(),
            GroupShow::Begingroup => "(\\begingroup)".to_string(),
            GroupShow::Output => "(\\output)".to_string(),
            GroupShow::Math => "({)".to_string(),
            GroupShow::MathShift(kind) => match kind {
                MathShiftKind::Inline => "($)".to_string(),
                MathShiftKind::Display => "($$)".to_string(),
            },
            GroupShow::MathLeft { middle } => {
                if middle {
                    "(\\middle)".to_string()
                } else {
                    "(\\left)".to_string()
                }
            }
            GroupShow::MathChoice { which } => {
                let mut out = String::from("(\\mathchoice");
                for _ in 0..which.min(3) {
                    out.push_str("{}");
                }
                out.push_str("{)");
                out
            }
            GroupShow::Disc { which } => {
                let mut out = String::from("(\\discretionary");
                for _ in 0..which.min(3) {
                    out.push_str("{}");
                }
                out.push_str("{)");
                out
            }
            GroupShow::Insert { class } => {
                if class == 255 {
                    "(\\vadjust{)".to_string()
                } else {
                    format!("(\\insert{class}{{)")
                }
            }
            GroupShow::Vcenter { spec } => {
                format!("(\\vcenter{}{{)", Self::show_packaging(spec))
            }
            GroupShow::Box {
                context,
                spec,
                kind,
                ..
            } => {
                let name = match kind {
                    BoxKind::Hbox => "hbox",
                    BoxKind::Vbox => "vbox",
                    BoxKind::Vtop => "vtop",
                };
                format!(
                    "({}\\{name}{}{{)",
                    Self::show_box_context(context),
                    Self::show_packaging(spec)
                )
            }
            // Handled by `group_stack_lines`, which carries `a`.
            GroupShow::AlignOuter { .. } | GroupShow::AlignInner => String::new(),
            GroupShow::NoAlign => "(\\noalign{)".to_string(),
        }
    }

    /// `\showgroups` (etex.ch:3490): a blank line, then one line per open
    /// grouping level, innermost first, then the bottom level.
    fn group_stack_lines(&self) -> Vec<String> {
        let mut lines = vec![String::new()];
        let mut align_seen = 1i32;
        for (index, info) in self.group_infos.iter().rev().enumerate() {
            let level = self.group_infos.len() - index;
            let line_part = if info.line != 0 {
                format!(" entered at line {}", info.line)
            } else {
                String::new()
            };
            let annotation = match info.show {
                GroupShow::AlignInner | GroupShow::AlignOuter { .. } => {
                    let inner = if align_seen == 0 {
                        align_seen = 1;
                        if let GroupShow::AlignOuter { halign, spec } = info.show {
                            let name = if halign { "halign" } else { "valign" };
                            format!("(\\{name}{}{{)", Self::show_packaging(spec))
                        } else {
                            "(\\cr)".to_string()
                        }
                    } else {
                        let out = if align_seen == 1 {
                            "(align entry)".to_string()
                        } else {
                            "(\\cr)".to_string()
                        };
                        align_seen = 0;
                        out
                    };
                    inner
                }
                GroupShow::NoAlign => {
                    align_seen = -1;
                    "(\\noalign{)".to_string()
                }
                other => Self::show_group_annotation(other),
            };
            lines.push(format!(
                "### {} group (level {level}){line_part} {annotation}",
                group_code_name(info.code)
            ));
        }
        lines.push("### bottom level".to_string());
        lines
    }

    /// \showthe<internal quantity>: the printed form of a value, shown rather
    /// than inserted.
    fn do_showthe(&mut self) {
        let text = match self.ex.the_toks() {
            Some(Value::Int(v)) => print::print_int(v),
            Some(Value::Dimen(v)) => {
                let mut s = prelum_box::print_scaled(v);
                s.push_str("pt");
                s
            }
            Some(Value::Ident(cs)) => print::print_cs(self.ex.lexer(), self.ex.eqtb(), cs),
            Some(Value::Tokens(list)) => print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &list),
            Some(Value::Glue(g)) => print::print_glue(&g),
            Some(Value::MuGlue(g)) => print::print_mu_glue(&g),
            None => String::new(),
        };
        if let Some(at) = self.show_stream_index() {
            let out = format!("\n> {text}\n");
            self.push_show_stream(at, &out);
        } else {
            self.write_line(&format!("> {text}."));
            if self.show_context() {
                self.push_line_break();
            }
        }
    }

    /// `\dump` (tex.web:20471): the tables are written by the host and the
    /// run ends.  A dump inside a group is refused, because the format would
    /// capture half of a group (tex.web:23821).
    fn do_dump(&mut self) {
        if !self.groups.is_empty() {
            self.diag(DiagnosticKind::CantDumpInGroup);
            return;
        }
        self.stop = Some(Stop::Dumped);
    }

    /// `\showbox<n>` (tex.web:23714): the box in register n, or "void".
    fn do_showbox(&mut self) {
        let n = self.ex.scan_register();
        self.report_pending_diagnostics();
        let text = {
            let node = self.ex.eqtb().box_register(n);
            show::Printer::new(self.ex.lexer(), self.ex.eqtb()).show_box(n, node)
        };
        if let Some(at) = self.show_stream_index() {
            let mut out = String::from("\n");
            out.push_str(&text);
            out.push_str("\n\n\n! OK\n");
            self.push_show_stream(at, &out);
        } else {
            self.write_line(&text);
            // `show_whatever` falls through to <Complete a potentially long
            // \show command> for \showbox, which prints "! OK." (tex.web:23729).
            self.finish_show_with_ok();
        }
    }

    /// The `! OK.` and context after `\showbox`, `\showlists`, `\showgroups`
    /// and `\showifs` (tex.web:23729).  A redirected stream gets its own
    /// `! OK` without a period or context, handled by the caller.
    fn finish_show_with_ok(&mut self) {
        if self.ex.lexer().has_file_source() {
            self.write_line("! OK.");
            if self.show_context() {
                self.push_line_break();
            }
        }
        self.complaints.push("OK".to_string());
    }

    /// `\showlists` (show_activities, tex.web:4394): every level of the nest.
    fn do_showlists(&mut self) {
        // `\prevdepth` is one value, kept where `\prevdepth` can read it;
        // the enclosing lists show the value they had when they were pushed.
        let current = self.ex.eqtb().dimen_par(DimenPar::Prevdepth);
        let prev_graf = self.ex.eqtb().int_par(IntPar::PrevGraf);
        let last = self.levels.len().saturating_sub(1);
        // The page's totals, and one line for each insertion class it has
        // taken (tex.web:19290).
        let mut inserts = Vec::new();
        for entry in &self.page_inserts {
            let count = self.ex.eqtb().count(u16::from(entry.class));
            let adds = page::scale(entry.height, count);
            // The count runs from the head of the page through the insertion
            // that was split, which is the one that did not fit
            // (tex.web:19302).
            let split_after = entry.broken.map(|(at, _)| {
                let end = (at + 1).min(self.levels[0].list.len());
                self.levels[0].list[..end]
                    .iter()
                    .filter(|node| matches!(node, Node::Ins(ins) if ins.class == entry.class))
                    .count()
            });
            inserts.push((entry.class, adds, split_after));
        }
        let page = {
            let page = self.ex.eqtb().page();
            if self.levels[0].list.is_empty() {
                None
            } else {
                Some(show::PageView {
                    held_over: self.ex.eqtb().page().output_active,
                    measured: !page.contents.is_empty(),
                    total: page.total,
                    stretch: page.stretch,
                    shrink: page.shrink,
                    goal: page.goal,
                    inserts,
                })
            }
        };
        // The contributions are what a fire left over: while the output
        // routine runs they are the only thing on the outermost level, since
        // `fire_up` has already taken the page (tex.web:4415).
        let contributions: Vec<&Node> = self
            .resume
            .iter()
            .chain(self.pending_contrib.iter())
            .collect();
        // show_activities prints the nest from the top down, so the output
        // routine comes before the list it fired from (tex.web:4403).  A
        // level's own \prevdepth and \prevgraf are the values the level above
        // it saved when it was pushed, since the tables hold the innermost
        // level's.
        let views: Vec<show::LevelView<'_>> = self
            .levels
            .iter()
            .enumerate()
            .rev()
            .map(|(i, level)| show::LevelView {
                mode: level.mode,
                line: level.line,
                prevdepth: if i == last {
                    current
                } else {
                    self.levels[i + 1].saved_prevdepth
                },
                space_factor: level.space_factor,
                prev_graf: if i == last {
                    prev_graf
                } else {
                    self.levels[i + 1].saved_prev_graf
                },
                list: &level.list,
                contributions: if i == 0 { &contributions } else { &[] },
                page: if i == 0 { page.clone() } else { None },
                math: level.math.as_ref().map(|state| show::MathView {
                    display: state.display,
                    items: &state.items,
                    numerator: state.numerator.as_deref(),
                    bar: state.bar,
                    delims: state.delims,
                    left: state.left,
                }),
            })
            .collect();
        let text = show::Printer::new(self.ex.lexer(), self.ex.eqtb()).show_lists(&views);
        if let Some(at) = self.show_stream_index() {
            let adjusted = text
                .replace("\nprevdepth ", "\n\nprevdepth ")
                .replace("\ntotal height ", "\n\ntotal height ");
            let mut out = String::from("\n\n");
            out.push_str(&adjusted);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str("\n\n! OK\n");
            self.push_show_stream(at, &out);
        } else {
            self.write_line(&text);
            self.finish_show_with_ok();
        }
    }

    /// `show_cur_cmd_chr` for a token about to run (`if
    /// tracing_commands>0`, tex.web:20074).  A token that a prefix command
    /// or `\immediate` reads for itself is not traced: TeX never fetches
    /// it at `big_switch`.
    fn trace_command(&mut self, token: &Token) {
        let level = self.ex.eqtb().int_par(IntPar::TracingCommands);
        if level <= 0 {
            return;
        }
        // `\endtemplate` is converted to the internal `endv` command by
        // `get_x_token` and never reaches `main_control` as itself
        // (tex.web:7833); `endv` is the token that is traced, and
        // `align_intercept` prints its line.
        if matches!(
            token,
            Token::Cs(cs)
                if matches!(
                    self.ex.eqtb().get(*cs),
                    Meaning::Primitive(Primitive::EndTemplate)
                )
        ) {
            return;
        }
        // A tab or `\cr` that ends an alignment entry is consumed by
        // `get_next` (`@<If an alignment entry has just ended...@>`,
        // tex.web:7264), so `main_control` never traces it.
        if self.ex.align_state() == 0 && !self.aligns.is_empty() {
            let ends_entry = matches!(token, Token::Char(_, Catcode::AlignTab))
                || matches!(
                    token,
                    Token::Cs(cs)
                        if matches!(
                            self.ex.eqtb().get(*cs),
                            Meaning::Primitive(
                                Primitive::Cr | Primitive::Crcr | Primitive::Span
                            )
                        )
                );
            if ends_entry {
                return;
            }
        }
        let is_prefix = matches!(
            token,
            Token::Cs(cs)
                if matches!(
                    self.ex.eqtb().get(*cs),
                    Meaning::Primitive(
                        Primitive::Global
                            | Primitive::Long
                            | Primitive::Outer
                            | Primitive::Protected
                    )
                )
        );
        // `prefixed_command` reads the assignment (and any further prefix)
        // itself.  e-TeX traces the assignment it finally runs
        // (etex.ch:2743), but never a second prefix.
        if self.ex.prefix_pending() && (is_prefix || level <= 2) {
            return;
        }
        if self.immediate && !is_prefix {
            // `do_extension` reads the `\write` or `\openout` itself.
            return;
        }
        // The glue after a `\leaders` is read by `scan_glue`, not by
        // `main_control` (tex.web:20902), so it has no trace line.
        if self.pending_leader.is_some()
            && matches!(
                token,
                Token::Cs(cs)
                    if matches!(
                        self.ex.eqtb().get(*cs),
                        Meaning::Primitive(
                            Primitive::Hskip
                                | Primitive::Vskip
                                | Primitive::Hfil
                                | Primitive::Hfill
                                | Primitive::Hss
                                | Primitive::Hfilneg
                                | Primitive::Vfil
                                | Primitive::Vfill
                                | Primitive::Vss
                                | Primitive::Vfilneg
                                | Primitive::Kern
                        )
                    )
            )
        {
            return;
        }
        if matches!(token, Token::DontExpand | Token::Param(_)) {
            return;
        }
        // The synthetic token that ends the output routine has no command
        // in TeX's table.
        if matches!(token, Token::Cs(cs) if *cs == self.end_output) {
            return;
        }
        let text = print::trace_token(self.ex.lexer(), self.ex.eqtb(), *token);
        let prefix = self.ex.trace_prefix();
        self.write_line(&format!("{{{prefix}{text}}}"));
    }

    /// The line for `endv`, the command `get_x_token` makes out of
    /// `\endtemplate`: `print_cmd_chr` prints `end of alignment template`
    /// with no escape (tex.web:6410).  `align_intercept` runs that command,
    /// so it prints the line before it does.
    fn trace_alignment_end(&mut self) {
        if self.ex.eqtb().int_par(IntPar::TracingCommands) <= 0 {
            return;
        }
        let prefix = self.ex.trace_prefix();
        self.write_line(&format!("{{{prefix}end of alignment template}}"));
    }

    /// `\showtokens` (etex.ch:3662): a general text, displayed unexpanded
    /// the way `\show` displays a token list.
    fn do_show_tokens(&mut self) {
        let tokens = self.ex.scan_tokens(false);
        let text = print::show_tokens(self.ex.lexer(), self.ex.eqtb(), &tokens);
        if let Some(at) = self.show_stream_index() {
            let out = format!("\n> {text}\n");
            self.push_show_stream(at, &out);
        } else {
            self.write_line(&format!("> {text}."));
            if self.show_context() {
                self.push_line_break();
            }
        }
    }

    /// `print_nl` plus `print_ln` (tex.web:1464): a diagnostic starts on a
    /// fresh line and ends with one.
    fn write_line(&mut self, line: &str) {
        if self.column > 0 || self.term_column > 0 {
            self.push_line_break();
        }
        // `print_char` breaks a line after `max_print_line` characters
        // wherever they fall (tex.web:1492): TeX has no word wrapping.
        let max = max_print_line(self.ex.lexer().has_file_source());
        for c in line.chars() {
            self.push_char(c);
            if c != '\n' && max > 0 && self.column >= max {
                self.push_line_break();
            }
        }
        self.push_line_break();
    }

    /// A control sequence's name, without the escape character.
    fn control_sequence_name(&self, cs: Cs) -> String {
        String::from_utf8_lossy(self.ex.lexer().interner().name(cs)).into_owned()
    }

    fn diag(&mut self, kind: DiagnosticKind) {
        let span = self.ex.lexer().span();
        self.diag_at(kind, span);
    }

    fn diag_at(&mut self, kind: DiagnosticKind, span: SourceSpan) {
        // The scanners report into the expander's own list, which reaches this
        // one when `absorb` runs -- a coarser step than the scan itself.  Take
        // them first, so that `complaints` is in the order TeX reports: a
        // scanner's "Missing number" comes before the error the caller raises
        // after the scan returns.
        let earlier = self.ex.take_diagnostics();
        for d in earlier {
            self.complaints.push(d.kind.to_string());
            self.report_diagnostic(&d);
            self.diags.push(d);
        }
        self.complaints.push(kind.to_string());
        self.report_error(&kind);
        self.diags.push(Diagnostic {
            kind,
            span,
            context: None,
            seq: 0,
        });
    }
}

// PORT STATUS: confidence=medium todos=0 spec=spec/interp.allium

/// web2c's `log_openout` setting (`tex.ch:4572`), overridable from the
/// environment like the transcript widths.  Modern web2c defaults it on.
fn log_openout_enabled() -> bool {
    match std::env::var("log_openout") {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "f" | "no" | "n" | "off"
        ),
        Err(_) => true,
    }
}

/// `max_print_line` (tex.web:402), with web2c's environment override as
/// l3build sets it (`max_print_line=9999`).  A file-backed run is the
/// transcript-suite shape, whose reference logs are generated with the
/// l3build width; an in-memory source keeps TeX's compiled default of 79.
fn max_print_line(file_backed: bool) -> usize {
    std::env::var("max_print_line")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&value| value >= 60)
        .unwrap_or(if file_backed { 9999 } else { 79 })
}

/// `error_line` (tex.web:399-400) with web2c's environment override.  The
/// LaTeX test suite uses 79; the e-Trip configuration uses 64.
fn error_line() -> usize {
    std::env::var("error_line")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&value| value >= 60)
        .unwrap_or(79)
}

/// `half_error_line`: l3build uses 50, e-Trip 32.
fn half_error_line(error_line: usize) -> usize {
    std::env::var("half_error_line")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&value| value >= 30 && value < error_line)
        .unwrap_or(50)
}

/// pdfTeX's `round_xn_over_d` (pdftex.web:15856): `x*n/d`, rounded half up
/// away from zero, computed in 64 bits so no TeX magnitude overflows.
fn round_xn_over_d(x: i32, n: i32, d: i32) -> i32 {
    let negative = (x < 0) != (n < 0);
    let value = ((i64::from(x).abs() * i64::from(n).abs() + i64::from(d).abs() / 2)
        / i64::from(d).abs()) as i32;
    if negative {
        -value
    } else {
        value
    }
}

/// The natural width a paragraph's final line reaches right of the
/// reference point, plus two ems: `\predisplaysize` (tex.web:21781).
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
/// what makes a line's natural width meaningless (tex.web:21821).
fn stretches(glue: &BoxGlue, setting: GlueSetting) -> bool {
    match setting.sign {
        Sign::Stretching => glue.stretch_order == setting.order && glue.stretch != 0,
        Sign::Shrinking => glue.shrink_order == setting.order && glue.shrink != 0,
        Sign::Normal => false,
    }
}

fn image_node(width: i32, height: i32, depth: i32, special: Vec<u8>) -> Node {
    let width = width.max(0);
    let height = height.max(0);
    let depth = depth.max(0);
    Node::HList(HList {
        list: vec![Node::special(special)],
        dims: Dimensions::new(width, height, depth),
        shift: 0,
        setting: GlueSetting::NORMAL,
    })
}

fn scale_ximage(
    width: i32,
    height: i32,
    depth: i32,
    natural_w: i32,
    natural_h: i32,
) -> (i32, i32, i32) {
    let width = width.max(0);
    let height = height.max(0);
    let depth = depth.max(0);
    if width == 0 && height == 0 && depth == 0 {
        return (natural_w.max(1), natural_h.max(1), 0);
    }
    let scale = |value: i32, from: i32, to: i32| -> i32 {
        let result =
            (f64::from(value) * f64::from(to) / f64::from(from.max(1))).round();
        if result.is_finite() {
            result.clamp(0.0, f64::from(i32::MAX)) as i32
        } else {
            0
        }
    };
    if width > 0 && height > 0 {
        (width, height, depth)
    } else if width > 0 {
        let height = scale(width, natural_w, natural_h);
        (width, height.saturating_sub(depth).max(0), depth)
    } else if height > 0 {
        (scale(height, natural_h, natural_w), height, depth)
    } else {
        (natural_w.max(1), natural_h.max(1).saturating_sub(depth).max(0), depth)
    }
}

/// Remove the temporary markers LuaTeX's ghost glyphs leave behind after the
/// ligature and kerning stages have run.
fn strip_ghost_tags(nodes: &mut Vec<Node>) {
    nodes.retain(|node| !matches!(node, Node::Tag(prelum_box::GHOST_TAG)));
}

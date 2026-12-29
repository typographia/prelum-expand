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
use crate::eqtb::{
    CharCodeKind, PenaltyArray,
    Code, DimenPar, Eqtb, FontMetrics, Glue, GluePar, IntPar, Macro, MacroId, Meaning, Primitive,
    MarkKind, ToksPar, Undo, ACTIVE_MATH_CHAR, CHAR_FIELD, REGISTERS,
};
use crate::interp::{
    ChunkDestination, FileSource, LuaHostChanges, LuaHostSnapshot, LuaInput, LuaOutput,
    LuaMacroBody, LuaPushToken, LuaScanRequest, LuaScanValue, LuaScannedToken, LuaSource, Mode,
};
use crate::print::{print_glue, print_int, print_mu_glue, print_roman_int};
use md5::{Digest, Md5};
use prelum_input::MEM_MAX;
use prelum_box::{print_scaled, Node};
use prelum_par::{margin_kern_at, margin_kern_ending_at, protrusion_skipable, MarginSide};
use prelum_input::{
    push_char_code, BytesSource, Catcode, CatcodeTable, ContextFrame, Cs, Lexer, Personality,
    Source, SourceId, SourceSpan, Spanned, Token, SYNTHETIC_EOF_LINE, SYNTHETIC_EOF_NAME,
};
use std::rc::Rc;
use std::sync::OnceLock;

fn flag_enabled(name: &str, cell: &OnceLock<bool>) -> bool {
    *cell.get_or_init(|| std::env::var_os(name).is_some())
}

/// A language tag argument to `\XeTeXOTcountfeatures` and friends: zero is
/// the default language system, a nonzero integer is the four-byte tag.
fn ot_language_arg(value: i32) -> Option<[u8; 4]> {
    let tag = value as u32;
    (tag != 0).then(|| tag.to_be_bytes())
}

pub(crate) fn trace_scan_enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    flag_enabled("PRELUM_TRACE_SCAN", &FLAG)
}

pub(crate) fn trace_expansion_enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    flag_enabled("PRELUM_TRACE_EXPANSION", &FLAG)
}

pub(crate) fn trace_groups_enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    flag_enabled("PRELUM_TRACE_GROUPS", &FLAG)
}

pub(crate) fn timing_enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    flag_enabled("PRELUM_TIMING", &FLAG)
}

/// Which of the four definition commands was read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DefKind {
    /// `\def`: local, body stored unexpanded.
    Def,
    /// `\gdef`: global, body stored unexpanded.
    Gdef,
    /// `\edef`: local, body expanded as it is scanned.
    Edef,
    /// `\xdef`: global, body expanded as it is scanned.
    Xdef,
}

/// What an internal quantity turned out to be: the `cur_val`/`cur_val_level`
/// pair of `tex.web:8296`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    /// An integer: a count, `\catcode`, `\badness`, ...
    Int(i32),
    /// A dimension, in scaled points.
    Dimen(i32),
    /// A font identifier.  Only `\the` may produce one.
    Ident(Cs),
    /// A token list, from a token register.  Only `\the` may produce one.
    Tokens(Vec<Spanned>),
    /// A glue specification, from a glue register.
    Glue(Glue),
    /// A muglue specification, whose numbers are in mu (`cur_val_level=mu_val`,
    /// `tex.web:8312`).  It prints with mu where a glue prints with pt.
    MuGlue(Glue),
}

/// The highest kind of quantity a scanner may return (`tex.web:8305`).  The
/// order is TeX's: a value may be converted down, never up, without a report.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Level {
    Int,
    Dimen,
    Glue,
    Mu,
    Tok,
}

/// The unit at the end of a dimension.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unit {
    /// `sp`: the number is already in scaled points, and any fraction is lost.
    Sp,
    /// A conversion ratio: so many scaled points per unit, as num/denom.
    Ratio(i64, i64),
    /// `fil`, `fill` or `filll`: a unit of infinite stretch, with its order
    /// (1, 2 or 3).  Only glue stretch and shrink may use it.
    Fil(u8),
    /// An internal quantity used as the unit (`\vskip 2\p@`): so many scaled
    /// points per unit (tex.web:8963).  `space` says whether the optional
    /// space after the unit is scanned: TeX scans it for `em` and `ex` but
    /// not for a register.  The register's own number has already ended on
    /// that space, and the code reaches `attach_sign` directly
    /// (`goto attach_sign`, tex.web:8983), which is *after* the optional
    /// space scan.  The difference is observable: `\dimen@=0\dimen1 \ifdim`
    /// leaves the `\ifdim` to the main loop, while scanning the optional
    /// space would expand it from inside the assignment.
    Internal { size: i64, space: bool },
}

/// Which branch of a conditional we are in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cond {
    /// Executing.
    True,
    /// Skipping the rest of this branch.
    Skipping,
    /// Pushed, but the condition is still being scanned.  A delimiter that
    /// arrives now is put back with a `\relax` in front (`insert_relax`).
    Pending,
    /// `\ifcase` with a case selected: an `\or` ends the branch and skips to
    /// the `\fi`, the way `\else` does for the other conditionals.
    Case,
}

/// The number `\currentiftype` reports for a conditional: the command code
/// in tex.web/etex.ch plus one (etex.ch:3378).
fn is_if_test(p: Primitive) -> bool {
    if_type_code(p) != 0
}

fn if_type_code(p: Primitive) -> i32 {
    match p {
        Primitive::If => 1,
        Primitive::Ifcat => 2,
        Primitive::Ifnum => 3,
        Primitive::Ifdim => 4,
        Primitive::Ifodd => 5,
        Primitive::Ifvmode => 6,
        Primitive::Ifhmode => 7,
        Primitive::Ifmmode => 8,
        Primitive::Ifinner => 9,
        Primitive::Ifvoid => 10,
        Primitive::Ifhbox => 11,
        Primitive::Ifvbox => 12,
        Primitive::Ifx => 13,
        Primitive::Ifeof => 14,
        Primitive::Iftrue => 15,
        Primitive::Iffalse => 16,
        Primitive::Ifcase => 17,
        Primitive::Ifdefined => 18,
        Primitive::Ifcsname => 19,
        Primitive::Iffontchar => 20,
        Primitive::Ifincsname => 21,
        Primitive::Ifpdfprimitive | Primitive::Ifprimitive => 22,
        Primitive::Ifpdfabsnum => 23,
        Primitive::Ifpdfabsdim => 24,
        Primitive::Ifcondition => 25,
        _ => 0,
    }
}

/// A file time as a PDF date string in UTC, with the explicit `+00'00'`
/// offset.  The engine does not read the host timezone; a host that needs a
/// local offset supplies a file time already shifted, as with any machine fact.
fn pdf_date(time: std::time::SystemTime) -> String {
    let dt = chrono::DateTime::<chrono::Utc>::from(time);
    format!("D:{}+00'00'", dt.format("%Y%m%d%H%M%S"))
}

/// Which delimiter `pass_text` stopped at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Delim {
    Or,
    Else,
    Fi,
}

/// TeX's `scanner_status` (tex.web:6597): what the expander is currently
/// scanning.  An `\outer` macro is forbidden while this is not `Normal`, and
/// `\suppressoutererror` turns that error off.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum ScanStatus {
    Normal,
    Skipping,
    Defining,
    Matching,
    Aligning,
    Absorbing,
}

/// TeX's `long_state` (tex.web:8009): what a macro call's parameter scanner
/// does when it meets `\par`.  `OuterCall` is the state an outer-control-
/// sequence recovery leaves behind: the error was already reported, so the
/// next `\par` aborts the call without reporting again (tex.web:8083).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LongState {
    Call,
    LongCall,
    OuterCall,
}

/// pdfTeX's lagged-Fibonacci random numbers (pdftex web, line 2545).
struct Randoms {
    values: [i32; 55],
    /// How many of the 55 have not been consumed.
    j: usize,
    seed: i32,
}

const FRACTION_ONE: i64 = 1 << 28;
const FRACTION_HALF: i64 = 1 << 27;

/// `take_frac` (tex.web:2652): `round(q*f/2^28)`, with pdfTeX's clamping.
fn take_frac(q: i32, f: i32) -> i32 {
    let product = i64::from(q) * i64::from(f);
    let rounded = if product >= 0 {
        (product + FRACTION_HALF) >> 28
    } else {
        -((-product + FRACTION_HALF) >> 28)
    };
    rounded.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

const FRACTION_FOUR: i64 = 1 << 30;
const LOG_UNITY: i64 = 1 << 16;

/// `spec_log` (tex.web:2706), 1-based in the reference.
const SPEC_LOG: [i64; 28] = [
    93032640, 38612034, 17922280, 8662214, 4261238, 2113709, 1052693, 525315, 262400, 131136,
    65552, 32772, 16385, 8192, 4096, 2048, 1024, 512, 256, 128, 64, 32, 16, 8, 4, 2, 1, 1,
];

/// `make_frac` (tex.web:2603): `round(2^28*p/q)`, with the reference's
/// saturation at `el_gordo`.
fn make_frac(p: i32, q: i32) -> i32 {
    let mut negative = p < 0;
    let mut p = i64::from(p).abs();
    let mut q = i64::from(q);
    if q <= 0 {
        q = -q;
        negative = !negative;
    }
    let mut n = p / q;
    p %= q;
    if n >= 8 {
        return if negative { -i32::MAX } else { i32::MAX };
    }
    n = (n - 1) * FRACTION_ONE;
    // @<Compute f=floor(2^28(1+p/q)+1/2)@>
    let mut f: i64 = 1;
    loop {
        let careful = p - q;
        p += careful;
        if p >= 0 {
            f = f * 2 + 1;
        } else {
            f *= 2;
            p += q;
        }
        if f >= FRACTION_ONE {
            break;
        }
    }
    if p - q + p >= 0 {
        f += 1;
    }
    let result = f + n;
    let result = result.clamp(i64::from(-i32::MAX), i64::from(i32::MAX)) as i32;
    if negative {
        -result
    } else {
        result
    }
}

/// `m_log` (tex.web:2730): `round(2^24*ln(x/2^24))`, by the reference's
/// table-driven iteration.
fn m_log(x: i32) -> i32 {
    let mut x = i64::from(x);
    if x <= 0 {
        return 0;
    }
    let mut y: i64 = 1_302_456_956 + 4 - 100;
    let mut z: i64 = 27_595 + 6_553_600;
    while x < FRACTION_FOUR {
        x *= 2;
        y -= 93_032_639;
        z -= 48_782;
    }
    y += z / LOG_UNITY;
    let mut k = 2usize;
    while x > FRACTION_FOUR + 4 {
        let mut zz = (x - 1) / (1 << k) + 1;
        while x < FRACTION_FOUR + zz {
            zz = (zz + 1) / 2;
            k += 1;
        }
        y += SPEC_LOG[k - 1];
        x -= zz;
    }
    (y / 8).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl Randoms {
    fn new(seed: i32) -> Self {
        let mut randoms = Self {
            values: [0; 55],
            j: 0,
            seed,
        };
        randoms.init();
        randoms
    }

    /// `init_randoms` (pdftex web, line 2832).
    fn init(&mut self) {
        let mut j = i64::from(self.seed).abs();
        while j >= FRACTION_ONE {
            j /= 2;
        }
        let mut k: i64 = 1;
        for i in 0..55 {
            let jj = k;
            k = j - k;
            j = jj;
            if k < 0 {
                k += FRACTION_ONE;
            }
            self.values[(i * 21) % 55] = j as i32;
        }
        self.new_batch();
        self.new_batch();
        self.new_batch();
    }

    /// `new_randoms` (pdftex web, line 2814): x_n = (x_{n-55}-x_{n-31}) mod 2^28.
    fn new_batch(&mut self) {
        for k in 0..24 {
            let mut x = self.values[k] - self.values[k + 31];
            if x < 0 {
                x += FRACTION_ONE as i32;
            }
            self.values[k] = x;
        }
        for k in 24..55 {
            let mut x = self.values[k] - self.values[k - 24];
            if x < 0 {
                x += FRACTION_ONE as i32;
            }
            self.values[k] = x;
        }
        self.j = 54;
    }

    fn next(&mut self) -> i32 {
        if self.j == 0 {
            self.new_batch();
        } else {
            self.j -= 1;
        }
        self.values[self.j]
    }

    /// `norm_rand` (pdftex web, line 2866): a normal deviate of mean zero and
    /// unit standard deviation, by Algorithm 3.4.1R.
    fn normal(&mut self) -> i32 {
        loop {
            let mut x;
            let mut u;
            loop {
                x = take_frac(112_429, self.next() - FRACTION_HALF as i32);
                u = self.next();
                if i64::from(x).abs() < i64::from(u) {
                    break;
                }
            }
            x = make_frac(x, u);
            let l = 139_548_960 - m_log(u);
            if 1024_i128 * i128::from(l) >= i128::from(x) * i128::from(x) {
                return x;
            }
        }
    }

    /// `unif_rand` (pdftex web, line 2855): a uniform value in the range of
    /// `x`, with the sign of `x`.
    fn uniform(&mut self, x: i32) -> i32 {
        let y = take_frac(x.abs(), self.next());
        if y == x.abs() {
            0
        } else if x > 0 {
            y
        } else {
            -y
        }
    }
}

/// The alignment token that ended a column, as the scanner's alignment
/// intercept saw it (`etex.ch:1785`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AlignScanEnd {
    Tab,
    Span,
    Cr,
}

#[derive(Clone)]
struct AlignScanHook {
    v: Vec<Token>,
    end: AlignScanEnd,
}

/// What one input level came from, for `show_context` (tex.web:6765).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TokenListKind {
    Inserted,
    BackedUp,
    Deferred,
    Template,
    Mark,
    Output,
    Write,
    EveryPar,
    EveryMath,
    EveryDisplay,
    EveryHbox,
    EveryVbox,
    EveryJob,
    EveryCr,
    EveryEof,
}

impl TokenListKind {
    fn marker(self) -> &'static str {
        match self {
            Self::Inserted => "<inserted text> ",
            Self::BackedUp => "<recently read> ",
            Self::Deferred => "",
            Self::Template => "<template> ",
            Self::Mark => "<mark> ",
            Self::Output => "<output> ",
            Self::Write => "<write> ",
            Self::EveryPar => "<everypar> ",
            Self::EveryMath => "<everymath> ",
            Self::EveryDisplay => "<everydisplay> ",
            Self::EveryHbox => "<everyhbox> ",
            Self::EveryVbox => "<everyvbox> ",
            Self::EveryJob => "<everyjob> ",
            Self::EveryCr => "<everycr> ",
            Self::EveryEof => "<everyeof> ",
        }
    }

    /// The parameter name `begin_token_list` prints before `->` when
    /// `\tracingmacros>1` shows this token list (tex.web:1990, 6832-6840).
    /// Macro bodies are traced by `macro_call`, not here.
    fn trace_name(self) -> Option<&'static str> {
        match self {
            Self::Mark => Some("mark"),
            Self::Write => Some("write"),
            Self::Output => Some("output"),
            Self::EveryPar => Some("everypar"),
            Self::EveryMath => Some("everymath"),
            Self::EveryDisplay => Some("everydisplay"),
            Self::EveryHbox => Some("everyhbox"),
            Self::EveryVbox => Some("everyvbox"),
            Self::EveryJob => Some("everyjob"),
            Self::EveryCr => Some("everycr"),
            Self::EveryEof => Some("everyeof"),
            Self::Inserted | Self::BackedUp | Self::Deferred | Self::Template => None,
        }
    }
}

/// Which part of a macro call produced a token in a flattened macro frame.
#[derive(Clone, Copy, Debug)]
enum SegmentBody {
    Body { body_start: usize },
    Argument { body_after: usize },
}

#[derive(Clone, Copy, Debug)]
struct Segment {
    start: usize,
    len: usize,
    body: SegmentBody,
}

#[derive(Clone, Debug)]
enum TokenContextKind {
    List(TokenListKind),
    Macro {
        name: Option<Cs>,
        param_text: Rc<[Token]>,
        body: Rc<[Spanned]>,
    },
}

#[derive(Clone, Debug)]
struct TokensMeta {
    kind: TokenContextKind,
    segments: Vec<Segment>,
}

impl TokensMeta {
    fn list(kind: TokenListKind) -> Self {
        Self {
            kind: TokenContextKind::List(kind),
            segments: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
enum FrameMeta {
    File,
    Tokens(TokensMeta),
}

/// One logical input context as `show_context` prints it.
///
/// `before` is the text printed on the first line after the descriptive
/// prefix (up to TeX's `loc`), and `after` is the rest of the line's
/// contents, printed on the second line after the indentation (tex.web:6890).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ContextEntry {
    pub description: String,
    pub before: String,
    pub after: String,
    pub bottom: bool,
    pub top: bool,
}

/// Whether a file name already has an extension: TeX adds `.tex` only when
/// the file part has no period at all, so a leading dot such as `.tex`
/// names the extension rather than a hidden stem (tex.web:10374).
#[must_use]
pub fn has_file_extension(name: &str) -> bool {
    let file = name.rsplit(['/', '\\', ':']).next().unwrap_or(name);
    file.contains('.')
}

/// The name TeX appends when a file name has no extension (tex.web:10374).
#[must_use]
pub fn tex_file_name(name: &str) -> String {
    if has_file_extension(name) {
        name.to_string()
    } else {
        format!("{name}.tex")
    }
}

/// The name as `start_input` prints it: the file actually opened, with
/// `./` in front when it is a bare relative name.
pub(crate) fn file_display_name(file: &str) -> String {
    if std::path::Path::new(file).is_absolute() || file.starts_with("../") {
        return file.to_string();
    }
    if file.starts_with("./") {
        let rest = file.trim_start_matches("./");
        return format!("./{rest}");
    }
    format!("./{file}")
}

/// Render one line of source bytes the way `context_entries` shows it: a
/// bytes-per-character pdfTeX line, or UTF-8 under the Unicode engines, with
/// TeX's `print_char` escaping and `\newlinechar` handling.
pub(crate) fn render_context_bytes(lexer: &Lexer, eqtb: &Eqtb, bytes: &[u8]) -> String {
    if !lexer.personality().is_unicode() {
        return bytes
            .iter()
            .map(|&b| crate::print::print_char_with(eqtb, u32::from(b)))
            .collect();
    }
    let mut out = String::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let lead = rest[0];
        let len = match lead {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        let decoded = rest
            .get(..len)
            .and_then(|slice| std::str::from_utf8(slice).ok())
            .and_then(|text| text.chars().next());
        match decoded {
            Some(c) => {
                out.push_str(&crate::print::print_char_with(eqtb, c as u32));
                at += len;
            }
            None => {
                out.push_str(&crate::print::print_char_with(eqtb, u32::from(lead)));
                at += 1;
            }
        }
    }
    out
}

pub(crate) const PSEUDO_FILE_PREFIX: &str = "\u{0}scantokens";

pub(crate) fn pseudo_file_name(traced: bool) -> String {
    format!("{PSEUDO_FILE_PREFIX}:{}", u8::from(traced))
}

pub(crate) fn pseudo_file_traced(name: &str) -> Option<bool> {
    match name.strip_prefix(PSEUDO_FILE_PREFIX)? {
        ":1" => Some(true),
        ":0" => Some(false),
        _ => None,
    }
}

#[derive(Default)]
struct SourceTail {
    line: u32,
    eof_line: Option<u32>,
    last_line: Vec<u8>,
}

struct TrackedSource {
    inner: Box<dyn Source>,
    tail: std::rc::Rc<std::cell::RefCell<SourceTail>>,
    sentinel_sent: bool,
}

impl Source for TrackedSource {
    fn read_line(&mut self, out: &mut Vec<u8>) -> std::io::Result<Option<u32>> {
        let result = self.inner.read_line(out)?;
        let mut tail = self.tail.borrow_mut();
        match &result {
            Some(_) => {
                tail.line += 1;
                tail.last_line.clear();
                tail.last_line.extend_from_slice(out);
            }
            None => {
                if tail.eof_line.is_none() {
                    tail.eof_line = Some(tail.line + 1);
                }
                if !self.sentinel_sent {
                    self.sentinel_sent = true;
                    out.clear();
                    out.extend_from_slice(SYNTHETIC_EOF_LINE);
                    return Ok(Some(0));
                }
            }
        }
        Ok(result)
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn synthetic_eof_marker(&self, line: &[u8]) -> bool {
        line == SYNTHETIC_EOF_LINE
    }

    fn is_file(&self) -> bool {
        self.inner.is_file()
    }
}

#[derive(Clone)]
pub(crate) struct FileFrame {
    pub id: Option<SourceId>,
    pub group_mark: usize,
    pub if_mark: usize,
    pub pseudo: Option<bool>,
    pub outer_context: Vec<ContextEntry>,
    eof_seen: bool,
    tail: std::rc::Rc<std::cell::RefCell<SourceTail>>,
}

impl FileFrame {
    pub(crate) fn prints_paren(&self) -> bool {
        self.pseudo != Some(false)
    }

    fn is_fake_eof_line(&self, line: u32) -> bool {
        self.eof_seen && self.tail.borrow().eof_line == Some(line)
    }

    pub(crate) fn eof_context_line(&self) -> (u32, String) {
        let tail = self.tail.borrow();
        let line = tail.eof_line.unwrap_or(tail.line + 1);
        let text = String::from_utf8_lossy(&tail.last_line)
            .trim_end_matches([' ', '\t'])
            .to_string();
        (line, text)
    }
}

pub(crate) enum Notice {
    Warning {
        text: String,
        context: Option<Vec<ContextEntry>>,
    },
    FileOpen(String),
    FileClose {
        lines: Vec<String>,
        context: Option<Vec<ContextEntry>>,
        prints_paren: bool,
    },
}

pub(crate) fn trim_trailing_blanks(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut line_start = 0;
    for (at, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            let mut end = at;
            while end > line_start && matches!(bytes[end - 1], b' ' | b'\t') {
                end -= 1;
            }
            out.extend_from_slice(&bytes[line_start..end]);
            out.push(b'\n');
            line_start = at + 1;
        }
    }
    if line_start < bytes.len() {
        let mut end = bytes.len();
        while end > line_start && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
        out.extend_from_slice(&bytes[line_start..end]);
    }
    out
}

/// Tokens in, expanded tokens out.
struct PdfLastMatch {
    subcount: usize,
    text: Vec<u8>,
    captures: Option<crate::regex::Captures>,
}

pub struct Expander {
    lexer: Lexer,
    eqtb: Eqtb,
    /// One entry per lexer input level, in the same order.  The tokenizer
    /// flattens macro bodies, arguments and backed-up tokens into one kind of
    /// level; this shadow stack keeps the token-list type TeX's `show_context`
    /// distinguishes (`<argument>`, `<recently read>`, `<macro>`).
    context_meta: Vec<FrameMeta>,
    /// The macro whose arguments are being scanned, TeX's `warning_index`
    /// (tex.web:7952): error messages name it (`\foo was complete`).
    warning_cs: Option<Cs>,
    /// The context outside an isolated token list (`\write` expansion), so a
    /// diagnostic raised inside it still ends at the enclosing file line.
    isolated_context: Option<Vec<ContextEntry>>,
    /// The file line outside an isolated token list, so `\inputlineno` in a
    /// `\write` expansion still names the line that wrote it.
    isolated_line: Option<u32>,
    /// The primitive meaning `\primitive`/`\pdfprimitive` installed on the
    /// next token, whatever name it carries: TeX's `frozen_primitive`
    /// (pdftex web, line 6872).
    primitive_override: Option<Meaning>,
    diags: Vec<Diagnostic>,
    /// A pending `\global`.
    global: bool,
    /// A pending `\long`.
    long: bool,
    /// A pending `\outer`.
    outer: bool,
    /// A pending `\protected`.
    protected: bool,
    /// The last delimiter put back with a `\relax` in front, and how deep
    /// the conditional stack was then.  Seeing the same one again means the
    /// scanner did not eat the relax, so `insert_relax` would loop.
    relax_guard: Option<(Token, usize)>,
    /// Set when an expression step went out of range (`arith_error`).
    arith_error: bool,
    /// `mag_set` (tex.web:6124): the magnification frozen by `prepare_mag`.
    mag_set: i32,
    /// How deep the expression scanner is nested.
    expr_depth: u32,
    /// How many parentheses are open in the current `scan_expr` call.  Each
    /// nested expression primitive starts its own stack, so a `)` at its top
    /// level is put back for the enclosing expression rather than consumed
    /// (`scan_expr` keeps `p` local, etex.ch:5009).
    expr_paren_depth: u32,
    /// Pointer identity of the glue specification most recently scanned or
    /// read, which is what TeX compares for `{reassigning ...}`.
    glue_id: u32,
    /// The control sequence `\relax`, which `insert_relax` puts before a
    /// conditional delimiter that a scanner met too early.
    relax: Cs,
    /// TeX's `name_in_progress` (tex.web:10208): set while a file name is
    /// scanned, so an `\input` that turns up there inserts a `\relax`
    /// instead of recursively opening another file.
    name_in_progress: bool,
    /// The last control sequences expanded, kept only when
    /// `PRELUM_TRACE_EXPANSION` is set: a runaway names itself in the
    /// diagnostic instead of stopping the run with no clue.
    trace: Option<(Vec<Cs>, usize)>,
    /// The last tokens read, when `PRELUM_TRACE_SCAN` asks for them: a
    /// diagnostic that says only "missing number" leaves nothing to go on.
    scan_trace: Option<std::collections::VecDeque<(Token, SourceSpan)>>,
    /// What `\tracingmacros` and `\tracingcommands` have printed, waiting
    /// for the interpreter to move it into the transcript.
    trace_log: String,
    /// The last successful `\pdfmatch` result for `\pdflastmatch`.
    pdf_last_match: Option<PdfLastMatch>,
    /// The mode of the last `{...}` line `\tracingcommands` printed, TeX's
    /// `shown_mode` (tex.web:4346).  Zero in TeX means "no mode shown yet";
    /// `None` here.  The interpreter prints its own lines through this
    /// field too, so the mode prefix is shared between the command traces
    /// and the expansion traces.
    shown_mode: Option<(Mode, bool, bool)>,
    /// Whether the innermost formula is displayed, which decides between
    /// TeX's `display math mode` and `math mode` prefixes.  `Mode::Math`
    /// stands for both `mmode` and `-mmode`.
    display_math: bool,
    /// Whether TeX's `mode` is zero: the scanning of a `\write` text sets
    /// `mode:=0` (`scan_toks` from tex.web:24881), and a trace line then
    /// says `no mode`.
    no_mode: bool,
    /// Whether the last `scan_int` ended by dropping a space (`tex.web:8770`).
    /// `scan_dimen` needs it: a space ends a number, so no point may follow.
    int_ended_on_space: bool,
    /// The radix of the last `scan_int` (`tex.web:8760`).  `scan_dimen` may
    /// not scan a fraction after a hexadecimal or octal constant.
    radix: u32,
    /// The kind of the innermost open group, in e-TeX's numbering, kept up
    /// to date by the interpreter because `\currentgrouptype` is read while
    /// tokens expand, where the group stack is not in reach.
    group_type: i32,
    group_depth: usize,
    group_meta: Vec<(u8, u32)>,
    file_frames: Vec<FileFrame>,
    notices: Vec<(u64, Notice)>,
    event_seq: u64,
    skip_line: u32,
    closed_outer_context: Option<Vec<ContextEntry>>,
    runaway_definition: Vec<Spanned>,
    eof_sentinel: Cs,
    /// Where the last shipped `\pdfsavepos` sat, kept up to date by the
    /// interpreter for the same reason as `group_type`: `\pdflastxpos` is
    /// read while tokens expand, where the page list is not in reach.
    last_x_pos: i32,
    last_y_pos: i32,
    /// LuaTeX's current math style while a formula is scanned, for
    /// `\mathstyle` (`None` outside math mode).
    math_style: Option<u8>,
    /// The height of each insertion class on the current page, kept in step
    /// with the page builder for LuaTeX's `\insertht<n>`.
    insert_heights: [i32; 256],
    /// Snapshot of the per-language hyphenation settings for reading
    /// `\prehyphenchar` and friends while values are scanned.
    hyphen_data: Vec<prelum_hyphen::LanguageData>,
    /// Expansions performed since the last token was returned.  TeX has no such
    /// limit — it runs until memory is exhausted — but a self-reproducing macro
    /// must not hang the process.
    budget: u32,
    /// Set when the budget ran out: the run is over, the way TeX's
    /// overflow ends it (tex.web:1183).
    limit_hit: bool,
    /// Set by the extra-right-brace recovery: the call being scanned is
    /// abandoned (tex.web:8085).
    args_aborted: bool,
    /// Whether the parameter scan in progress accepts `\par` and whether a
    /// runaway argument was already reported (tex.web:8009, 8083).
    long_state: LongState,
    /// Reused argument buffers for macro calls, emptied after each call.
    arg_buffers: Vec<Vec<Spanned>>,
    /// The conditionals that are open, innermost last.
    cond: Vec<Cond>,
    /// The conditional command and whether it was `\unless`, one per entry
    /// of `cond`: what `\currentiftype` reports.
    cond_kind: Vec<(Primitive, bool)>,
    /// Whether each open conditional is executing its `\else` branch, for
    /// `\currentifbranch`.
    cond_else: Vec<bool>,
    /// The line each conditional was entered on, for `\showifs`.
    cond_line: Vec<u32>,
    /// The base of `\pdfelapsedtime`, made lazily on first timer use so a
    /// document that never asks never reads the host clock.
    timer_start: Option<std::time::Instant>,
    /// The random state, made on first use from the clock the way pdfTeX's
    /// default seed is.
    randoms: Option<Randoms>,
    /// The conditional whose entry `push_cond` is about to make.
    pending_if: Option<Primitive>,
    /// The tokens saved by `\aftergroup`, and where each open group's run
    /// begins.  TeX keeps one `after_token` list and saves it per level.
    after_tokens: Vec<Spanned>,
    after_marks: Vec<usize>,
    /// Scanner-side mirror of each open alignment's current `v` template,
    /// for `get_next`'s alignment intercept (`tex.web:7264`).
    align_hooks: Vec<AlignScanHook>,
    /// `\unless` was read and the conditional it names is to be inverted.
    /// The negation belongs to the conditional's own entry, because the
    /// scan of its operands may expand other conditionals in between
    /// (etex.ch:4743 adds `unless_code` to the conditional token itself).
    unless_next: bool,
    /// The entry `unless_next` belongs to, once that conditional is pushed.
    unless_at: Option<usize>,
    /// The sixteen read streams, `\openin` to `\closein`.
    reads: [Option<ReadStream>; 16],
    /// Where `\input`, `\openin` and `\pdffilesize` read their files.
    file_source: Option<Box<dyn FileSource>>,
    /// Where `\directlua` runs its chunk, when the host has Lua.
    lua: Option<Rc<dyn LuaSource>>,
    /// The shared name/meaning table handed to Lua host snapshots.
    lua_tokens: crate::interp::LuaTokenSnapshot,
    /// Glyph nodes a Lua chunk wrote with `node.write`, waiting to be
    /// appended to the current list by the interpreter.
    lua_writes: Vec<Node>,
    /// The boxes a chunk has copied out, by the handle it was given.  They
    /// outlive the chunk: pgf copies a node's box in one `\directlua` and
    /// ships it in a later one.
    lua_boxes: Vec<Option<prelum_box::Node>>,
    /// The mode the current list is being built in (`tex.web:20320`).
    ///
    /// The interpreter owns the list stack, but the four mode tests
    /// (`\ifvmode`, `\ifhmode`, `\ifmmode`, `\ifinner`) are expandable, so
    /// the expander has to be able to answer them.  The interpreter copies
    /// the mode here whenever it pushes or pops a list, and the value starts
    /// at vertical mode, which is where a run begins.
    mode: Mode,
    /// `\spacefactor` of the current horizontal list.  The interpreter owns
    /// it (it lives on the list level); this copy is what `\the\spacefactor`
    /// reads, the same way `mode` is mirrored for the mode tests.
    space_factor: i32,
    /// `\csname` is being read, which is what `\ifincsname` reports
    /// (pdftex.web:9109).
    in_csname: bool,
    /// `\jobname` (tex.web:9273): the name of the run, as the host set it.
    /// TeX falls back to `texput` when it was never given one
    /// (tex.web:10319).
    jobname: Vec<u8>,
    /// The control sequence TeX emits where it inserts an automatic
    /// paragraph token (web2c `par_token`): `\par` unless `\partokenname`
    /// changed it.  The setting is global, as it is in partoken.ch.
    partoken: Cs,
    /// The control sequence the last `\ifcsname` tested, for LuaTeX's
    /// `\lastnamedcs`.
    last_named_cs: Option<Cs>,
    /// What the scanners are reading, for `\outer` validity
    /// (`scanner_status`, tex.web:6572).
    scanner: ScanStatus,
    /// e-TeX's `\predisplaydirection` (etex.ch:3847): the text direction
    /// before the last display, -1 right-to-left, 0 none, +1 left-to-right.
    predisplay_direction: i32,
}

/// One open read stream: the file's lines and how many have been read.
struct ReadStream {
    lines: Vec<Vec<u8>>,
    at: usize,
    /// TeX's `read_open[m]=closed`: set when a read reaches past the last
    /// line.  Until then `\ifeof` stays false, so the read that reaches the
    /// end still returns the empty line TeX appends to a read file.
    closed: bool,
}

/// How many expansions one token may cost before we give up.
const EXPANSION_BUDGET: u32 = 1_000_000;

/// What one step of `@<Expand the next part of the input@>` produced.
enum Part {
    /// A token read from the input, which the caller still interprets.
    One(Spanned),
    /// A list linked in whole by `\the`, `\unexpanded` or `\detokenize`.
    Spliced(Vec<Spanned>),
}

/// The pdfTeX version Prelum claims: pdfTeX 1.40 (`pdftex.web:309`).
///
/// A format asks who the engine is before it uses an extension, and LaTeX
/// asks by testing `\pdffilesize` (latex.ltx:1117).  The acceptance oracle is
/// `pdflatex -output-format=dvi`, so the claim is pdfTeX's, and this constant
/// and its revision are the only place the claim is made.
pub const PDFTEX_VERSION: i32 = 140;

/// LuaTeX's version, as `\luatexversion` reports it: 122 is LuaTeX 1.22,
/// the release this engine's Lua personality follows.  It is a number and
/// not a string, because a package tests it with `\ifnum`.
pub const LUATEX_VERSION: i32 = 122;

/// `\luatexrevision`, as characters: LuaTeX 1.22's is `0`.
pub const LUATEX_REVISION: &str = "0";
/// `\luatexbanner`, as characters: LuaTeX prints this banner when it starts.
pub const LUATEX_BANNER: &str = "This is LuaTeX, Version 1.22";

/// The revision the engine reports, as `\pdftexrevision` prints it.
///
/// `pdftex.web:310` in the reference tree already says 29, but the oracle,
/// TeX Live 2025's pdfTeX 1.40.28, says 28, and a revision is a claim about
/// what the engine prints.
pub const PDFTEX_REVISION: &str = "28";

/// `\pdftexbanner`, the complete banner pdfTeX prints at startup.
pub const PDFTEX_BANNER: &str =
    "This is pdfTeX, Version 3.141592653-2.6-1.40.28 (TeX Live 2025/Debian) kpathsea version 6.4.1";

/// XeTeX's version, as `\XeTeXversion` reports it: `XeTeX_version` is 0
/// (xetex.web:321), which is what XeTeX releases print.
pub const XETEX_VERSION: i32 = 0;

/// `\XeTeXrevision`, as characters: `.999998` (xetex.web:322).  The
/// leading dot is part of the value, as it is for `\eTeXrevision`.
pub const XETEX_REVISION: &str = ".999998";

/// What `\pdfcreationdate` reports: noon on 4 July 1776, UTC, in pdfTeX's
/// `D:YYYYMMDDHHmmSS+HH'MM'` form.  The engine must not read the host clock
/// (RULEBOOK §2), and iniTeX's date parameters say the same thing.
pub const PDFTEX_CREATION_DATE: &str = "D:17760704120000+00'00'";

/// `\eTeXversion` (etex.ch:3219, `eTeX_version_code`): an internal integer,
/// not a convert, so `\number\eTeXversion` reads it and `\message` prints the
/// control sequence itself.
pub const ETEX_VERSION: i32 = 2;

/// `eTeX_revision` (etex.ch:196): the other half of the e-TeX identity a
/// format tests before it trusts the extensions.
pub const ETEX_REVISION: &str = ".6";

/// What `\pdfoutput` says (`pdftex.web:5683`): 0, DVI output.
///
/// This is the one place the answer lives, the way `PDFTEX_VERSION` is for
/// the version.  The acceptance oracle is `pdflatex -output-format=dvi`, and
/// it reports 0; a run that says 1 while writing DVI would disagree with the
/// thing it is measured against.  It becomes 1 when `-T xdv` exists, since
/// that is the target where 1 is true (docs/08-open-decisions.md, B2).
pub const PDFOUTPUT: i32 = 0;

/// One byte of `\luaescapestring`'s output: the characters Lua reads
/// specially inside a string literal get a backslash in front, and a line
/// ending becomes the two characters `\n` or `\r` (luatex: `lua_str_toks`).
fn escape_lua(out: &mut Vec<u8>, byte: u8) {
    match byte {
        b'\\' | b'"' | b'\'' => {
            out.push(b'\\');
            out.push(byte);
        }
        b'\n' => out.extend_from_slice(b"\\n"),
        b'\r' => out.extend_from_slice(b"\\r"),
        _ => out.push(byte),
    }
}

/// The margin protrusion kern pdfTeX's margin-kern readers find on `side`:
/// skipable nodes and the corresponding `leftskip`/`rightskip` glue are
/// skipped from that margin, and the first remaining node must be the
/// matching `margin_kern_node` (pdftex.web:11371).
fn hlist_margin_kern(nodes: &[Node], side: MarginSide) -> i32 {
    match side {
        MarginSide::Left => {
            let mut i = 0;
            while i < nodes.len() {
                if let Some((found, width)) = margin_kern_at(nodes, i) {
                    return if found == side { width } else { 0 };
                }
                let skip = protrusion_skipable(nodes, i)
                    || matches!(nodes.get(i), Some(Node::Glue(g)) if g.name == Some(b"leftskip"));
                if !skip {
                    return 0;
                }
                i += 1;
            }
            0
        }
        MarginSide::Right => {
            let mut i = nodes.len();
            while i > 0 {
                i -= 1;
                if let Some((found, width)) = margin_kern_ending_at(nodes, i) {
                    return if found == side { width } else { 0 };
                }
                let skip = protrusion_skipable(nodes, i)
                    || matches!(nodes.get(i), Some(Node::Glue(g)) if g.name == Some(b"rightskip"));
                if !skip {
                    return 0;
                }
            }
            0
        }
    }
}

impl Expander {
    /// A pdfTeX expander: the personality every existing document runs under.
    #[must_use]
    pub fn new(catcodes: CatcodeTable) -> Self {
        Self::with_personality(Personality::PdfTeX, catcodes)
    }

    #[must_use]
    pub fn with_personality(personality: Personality, catcodes: CatcodeTable) -> Self {
        let mut lexer = Lexer::with_personality(personality, catcodes);
        let personality = lexer.personality();
        let mut eqtb = Eqtb::new();
        // Every primitive is a meaning in the eqtb, as in TeX
        // (`primitive`, `tex.web:12480`), so `\let` copies behaviour rather
        // than a name.
        for &primitive in Primitive::ALL {
            // `\mbox` is plain.tex's `\leavevmode\hbox`, not a primitive:
            // without the deprecated `native-plain` feature it is left
            // undefined here and comes from `plain.tex` when a plain engine
            // starts.
            if primitive == Primitive::Mbox && !cfg!(feature = "native-plain") {
                continue;
            }
            // The table's mask says which personalities bind a name: the
            // LuaTeX names exist only where a Lua does (`install_luatex`
            // puts them back), and the pdfTeX and XeTeX identities exclude
            // each other (docs/08 F1, F4).
            if !primitive.mask().allows(personality) {
                continue;
            }
            // `\ ` is a control symbol, so the name goes to the single-character
            // namespace; every other primitive name is longer.
            let cs = lexer.interner_mut().intern(primitive.name());
            eqtb.set(cs, Meaning::Primitive(primitive), true);
        }
        // XeTeX binds both spellings of each extended math command to the
        // same command and character (xetex.web:27875-27895), so \Umathcode
        // and \XeTeXmathcode are the same meaning, as \ifx says they are.
        // LuaTeX has the same Unicode math names without the XeTeX prefixes
        // (luatexdir/tex/commands.c:670-673); latex.ltx's fonttext.ltx uses
        // \ifx\Umathcode\@undefined to choose the TU/Latin Modern defaults.
        if matches!(personality, Personality::XeTeX | Personality::LuaTeX) {
            for (name, primitive) in [
                (b"Umathcodenum".as_slice(), Primitive::XeTeXmathCodeNum),
                (b"Umathcode", Primitive::XeTeXmathCode),
                (b"Umathchardef", Primitive::XeTeXmathCharDef),
                (b"Umathcharnumdef", Primitive::XeTeXmathCharNumDef),
                (b"Umathchar", Primitive::XeTeXmathChar),
                (b"Umathcharnum", Primitive::XeTeXmathCharNum),
                (b"Umathaccent", Primitive::XeTeXmathAccent),
                (b"Uradical", Primitive::XeTeXradical),
                (b"Udelcodenum", Primitive::XeTeXdelCodeNum),
                (b"Udelcode", Primitive::XeTeXdelCode),
                (b"Udelimiter", Primitive::XeTeXdelimiter),
            ] {
                let cs = lexer.interner_mut().intern_multi(name);
                eqtb.set(cs, Meaning::Primitive(primitive), true);
            }
        }
        // The parameters are meanings too, one per named slot, so that \let
        // copies the parameter and \ifx compares two of them (tex.web:5109).
        for &p in IntPar::ALL {
            // `\pdfoutput` does not exist under `xetex` (docs/08 F4), and
            // `\catcodetable` is LuaTeX's; `install_luatex` enters it.
            if !p.mask().allows(personality) {
                continue;
            }
            let cs = lexer.interner_mut().intern_multi(p.name());
            eqtb.set(cs, Meaning::IntPar(p), true);
        }
        for &p in DimenPar::ALL {
            if !p.mask().allows(personality) {
                continue;
            }
            let cs = lexer.interner_mut().intern_multi(p.name());
            eqtb.set(cs, Meaning::DimenPar(p), true);
        }
        for &p in GluePar::ALL {
            if !p.mask().allows(personality) {
                continue;
            }
            let cs = lexer.interner_mut().intern_multi(p.name());
            eqtb.set(cs, Meaning::GluePar(p), true);
        }
        for &p in ToksPar::ALL {
            if !p.mask().allows(personality) {
                continue;
            }
            let cs = lexer.interner_mut().intern_multi(p.name());
            eqtb.set(cs, Meaning::ToksPar(p), true);
        }
        if personality == Personality::PdfTeX {
            // pdfTeX binds both names to `pdf_minor_version_code`
            // (`pdftex.web:6087`).
            let alias = lexer
                .interner_mut()
                .intern_multi(b"pdfoptionpdfminorversion");
            eqtb.set(alias, Meaning::IntPar(IntPar::PdfMinorVersion), true);
        }
        // `\relax` is always defined, and it is what `\csname` gives an
        // undefined name (`tex.web:7866`).
        let relax = lexer.interner_mut().intern_multi(b"relax");
        eqtb.set(relax, Meaning::Relax, true);
        let partoken = lexer.par_cs();
        let eof_sentinel = lexer.interner_mut().intern_multi(SYNTHETIC_EOF_NAME);
        Self {
            lexer,
            eqtb,
            primitive_override: None,
            diags: Vec::new(),
            global: false,
            long: false,
            outer: false,
            protected: false,
            relax_guard: None,
            name_in_progress: false,
            group_type: 0,
            group_depth: 0,
            group_meta: Vec::new(),
            file_frames: Vec::new(),
            notices: Vec::new(),
            event_seq: 0,
            skip_line: 0,
            closed_outer_context: None,
            runaway_definition: Vec::new(),
            eof_sentinel,
            last_x_pos: 0,
            last_y_pos: 0,
            math_style: None,
            insert_heights: [0; 256],
            hyphen_data: vec![prelum_hyphen::LanguageData::default(); prelum_hyphen::LANGUAGES],
            arith_error: false,
            mag_set: 0,
            expr_depth: 0,
            expr_paren_depth: 0,
            glue_id: 0,
            relax,
            scan_trace: trace_scan_enabled().then(std::collections::VecDeque::new),
            trace: if trace_expansion_enabled() || trace_scan_enabled() {
                Some((Vec::with_capacity(32), 0))
            } else {
                None
            },
            trace_log: String::new(),
            pdf_last_match: None,
            shown_mode: None,
            display_math: false,
            no_mode: false,
            int_ended_on_space: false,
            radix: 10,
            budget: EXPANSION_BUDGET,
            limit_hit: false,
            args_aborted: false,
            long_state: LongState::Call,
            arg_buffers: Vec::new(),
            cond: Vec::new(),
            cond_kind: Vec::new(),
            cond_else: Vec::new(),
            cond_line: Vec::new(),
            timer_start: None,
            randoms: None,
            pending_if: None,
            after_tokens: Vec::new(),
            after_marks: Vec::new(),
            align_hooks: Vec::new(),
            unless_next: false,
            unless_at: None,
            reads: std::array::from_fn(|_| None),
            file_source: None,
            lua: None,
            lua_tokens: crate::interp::LuaTokenSnapshot::default(),
            lua_writes: Vec::new(),
            lua_boxes: Vec::new(),
            context_meta: Vec::new(),
            warning_cs: None,
            isolated_context: None,
            isolated_line: None,
            mode: Mode::Vertical,
            space_factor: 1000,
            in_csname: false,
            jobname: b"texput".to_vec(),
            partoken,
            last_named_cs: None,
            scanner: ScanStatus::Normal,
            predisplay_direction: 0,
        }
    }

    pub fn push_source(&mut self, source: Box<dyn Source>) {
        self.sync_context_meta();
        if source.is_file() {
            let pseudo = pseudo_file_traced(source.name());
            let outer_context = if pseudo.is_some() {
                self.context_entries()
            } else {
                Vec::new()
            };
            let tail = std::rc::Rc::new(std::cell::RefCell::new(SourceTail::default()));
            self.lexer.push(Box::new(TrackedSource {
                inner: source,
                tail: tail.clone(),
                sentinel_sent: false,
            }));
            self.context_meta.push(FrameMeta::File);
            self.file_frames.push(FileFrame {
                id: None,
                group_mark: self.group_depth,
                if_mark: self.cond.len(),
                pseudo,
                outer_context,
                eof_seen: false,
                tail,
            });
            self.capture_file_events();
        } else {
            self.lexer.push(source);
            self.context_meta.push(FrameMeta::File);
        }
    }

    fn capture_file_events(&mut self) -> bool {
        let events = self.lexer.take_file_events();
        let mut closed = false;
        self.closed_outer_context = None;
        for event in events {
            match event {
                prelum_input::FileEvent::Open { id, name } => {
                    if let Some(frame) = self.file_frames.last_mut() {
                        frame.id = Some(id);
                    }
                    self.queue_notice(Notice::FileOpen(name));
                }
                prelum_input::FileEvent::Close { id } => {
                    let frame = if self.file_frames.last().and_then(|f| f.id) == Some(id) {
                        self.file_frames.pop()
                    } else {
                        self.file_frames
                            .iter()
                            .rposition(|f| f.id == Some(id))
                            .map(|at| self.file_frames.remove(at))
                    };
                    if let Some(frame) = frame {
                        closed = true;
                        self.push_file_close(Some(frame));
                    }
                }
            }
        }
        closed
    }

    fn push_file_close(&mut self, frame: Option<FileFrame>) {
        if self.closed_outer_context.is_none() {
            self.closed_outer_context =
                Some(frame.as_ref().map(|f| f.outer_context.clone()).unwrap_or_default());
        }
        let (lines, context, prints_paren) = if let Some(frame) = frame {
            let nesting = self.eqtb.int_par(IntPar::TracingNesting);
            let mut lines = Vec::new();
            if nesting > 0
                && (frame.group_mark != self.group_meta.len()
                    || frame.if_mark != self.cond.len())
            {
                for index in (frame.group_mark..self.group_meta.len()).rev() {
                    let (code, line) = self.group_meta[index];
                    let line = if line != 0 {
                        format!(" entered at line {line}")
                    } else {
                        String::new()
                    };
                    lines.push(format!(
                        "Warning: end of file when {} group (level {}){line} is incomplete",
                        crate::interp::group_code_name(code),
                        index + 1
                    ));
                }
                for label in self.file_conditional_warnings(frame.if_mark) {
                    lines.push(format!(
                        "Warning: end of file when {label} is incomplete"
                    ));
                }
            }
            let context = if !lines.is_empty() && nesting > 1 {
                let (line, text) = frame.eof_context_line();
                let bottom = frame.pseudo.is_none();
                let mut entries = vec![ContextEntry {
                    description: format!("l.{line} "),
                    before: text,
                    after: String::new(),
                    bottom,
                    top: true,
                }];
                if !bottom {
                    entries.extend(frame.outer_context.iter().cloned().map(|mut entry| {
                        entry.top = false;
                        entry
                    }));
                }
                Some(entries)
            } else {
                None
            };
            (lines, context, frame.prints_paren())
        } else {
            (Vec::new(), None, true)
        };
        self.queue_notice(Notice::FileClose {
            lines,
            context,
            prints_paren,
        });
    }

    pub(crate) fn push_group_meta(&mut self, code: u8, line: u32) {
        self.group_meta.push((code, line));
        self.group_depth = self.group_meta.len();
    }

    pub(crate) fn pop_group_meta(&mut self) {
        self.group_meta.pop();
        self.group_depth = self.group_meta.len();
    }

    pub(crate) fn group_closed(&mut self, before: usize) -> bool {
        self.group_depth = before.saturating_sub(1);
        let mut changed = false;
        for frame in &mut self.file_frames {
            if frame.group_mark == before {
                frame.group_mark = before.saturating_sub(1);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn open_paren_file_count(&self) -> usize {
        self.file_frames.iter().filter(|frame| frame.prints_paren()).count()
    }

    pub(crate) fn take_notices(&mut self) -> Vec<(u64, Notice)> {
        std::mem::take(&mut self.notices)
    }

    fn bump_seq(&mut self) -> u64 {
        self.event_seq += 1;
        self.event_seq
    }

    fn queue_notice(&mut self, notice: Notice) {
        let seq = self.bump_seq();
        self.notices.push((seq, notice));
    }

    pub(crate) fn file_conditional_warnings(&self, mark: usize) -> Vec<String> {
        let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
        let mut out = Vec::new();
        for i in (mark..self.cond.len()).rev() {
            let (kind, unless) = self.cond_kind[i];
            let name = String::from_utf8_lossy(kind.name());
            let mut label = if unless {
                format!("{esc}unless{esc}{name}")
            } else {
                format!("{esc}{name}")
            };
            if self.cond_else[i] {
                label.push(esc);
                label.push_str("else");
            }
            let line = self.cond_line[i];
            if line != 0 {
                label.push_str(&format!(" entered on line {line}"));
            }
            out.push(label);
        }
        out
    }

    /// Keep the shadow context stack in step with the lexer after it has
    /// popped exhausted token levels on its own.
    fn sync_context_meta(&mut self) {
        let depth = self.lexer.depth();
        while self.context_meta.len() > depth {
            self.context_meta.pop();
        }
        while self.context_meta.len() < depth {
            self.context_meta
                .push(FrameMeta::Tokens(TokensMeta::list(TokenListKind::Inserted)));
        }
    }

    fn push_token_level(&mut self, list: Vec<Spanned>, meta: TokensMeta, u_template: bool) {
        self.sync_context_meta();
        if u_template {
            self.lexer.push_u_template(list);
        } else {
            self.lexer.push_tokens(list);
        }
        self.finish_token_push(meta);
    }

    fn push_macro_token_level(&mut self, list: Vec<Spanned>, meta: TokensMeta) {
        self.sync_context_meta();
        self.lexer.push_tokens_cleanup(list);
        self.finish_token_push(meta);
    }

    fn push_single_token_level(&mut self, token: Spanned, meta: TokensMeta, u_template: bool) {
        self.sync_context_meta();
        if u_template {
            self.lexer.push_single_u_template(token);
        } else {
            self.lexer.push_single_token(token);
        }
        self.finish_token_push(meta);
    }

    fn finish_token_push(&mut self, meta: TokensMeta) {
        let depth = self.lexer.depth();
        while self.context_meta.len() >= depth {
            self.context_meta.pop();
        }
        self.context_meta.push(FrameMeta::Tokens(meta));
    }

    fn warning_name(&self) -> String {
        match self.warning_cs {
            Some(cs) => crate::print::sprint_cs(&self.lexer, &self.eqtb, cs),
            None => String::from("\\???"),
        }
    }

    /// Enter TeX's `scanner_status:=aligning` with `warning_index` naming the
    /// alignment command, saving the enclosing scanner state.
    pub(crate) fn begin_alignment_scan(
        &mut self,
        warning: Cs,
    ) -> (ScanStatus, Option<Cs>) {
        let saved = (self.scanner, self.warning_cs.replace(warning));
        self.scanner = ScanStatus::Aligning;
        saved
    }

    pub(crate) fn restore_scan(&mut self, saved: (ScanStatus, Option<Cs>)) {
        self.scanner = saved.0;
        self.warning_cs = saved.1;
    }

    pub(crate) fn replace_warning_cs(&mut self, cs: Cs) -> Option<Cs> {
        self.warning_cs.replace(cs)
    }

    /// The TeX "Incomplete \if...; all text was ignored after line N"
    /// diagnostic naming the conditional currently on the stack.
    fn incomplete_conditional_kind(&self) -> DiagnosticKind {
        let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
        let (kind, unless) = self.cond_kind.last().copied().unwrap_or((Primitive::If, false));
        let name = String::from_utf8_lossy(kind.name());
        let label = if unless {
            format!("{esc}unless{esc}{name}")
        } else {
            format!("{esc}{name}")
        };
        DiagnosticKind::IncompleteConditional {
            name: label,
            line: self.skip_line,
        }
    }

    pub(crate) fn restore_warning_cs(&mut self, saved: Option<Cs>) {
        self.warning_cs = saved;
    }

    fn runaway_text(&self, tokens: &[Spanned]) -> String {
        if tokens.is_empty() {
            String::new()
        } else {
            self.render_token_slice(tokens)
        }
    }

    fn render_token_slice(&self, list: &[Spanned]) -> String {
        let mut out = String::new();
        for &(token, _) in list {
            if matches!(token, Token::Cs(cs) if cs == self.eof_sentinel) {
                continue;
            }
            if matches!(token, Token::Cs(cs) if self.lexer.interner().name(cs) == b"prelum@endoutput") {
                continue;
            }
            out.push_str(&crate::print::show_token(&self.lexer, &self.eqtb, token));
        }
        out
    }

    fn macro_context_entry(
        &self,
        name: Option<Cs>,
        param_text: &[Token],
        body: &[Spanned],
        body_consumed: usize,
        top: bool,
    ) -> ContextEntry {
        let description = match name {
            Some(cs) => crate::print::print_cs(&self.lexer, &self.eqtb, cs),
            None => String::from("<macro>"),
        };
        let mut before = String::new();
        for &token in param_text {
            before.push_str(&crate::print::show_token(&self.lexer, &self.eqtb, token));
        }
        before.push_str("->");
        let cut = body_consumed.min(body.len());
        for &(token, _) in &body[..cut] {
            before.push_str(&crate::print::show_token(&self.lexer, &self.eqtb, token));
        }
        let mut after = String::new();
        for &(token, _) in &body[cut..] {
            after.push_str(&crate::print::show_token(&self.lexer, &self.eqtb, token));
        }
        ContextEntry {
            description,
            before,
            after,
            bottom: false,
            top,
        }
    }

    /// The logical input contexts from innermost outwards, as TeX's
    /// `show_context` walks them (`tex.web:6765`).  A flattened macro frame
    /// can yield two levels: the parameter list being read and the macro
    /// definition it came from.
    #[must_use]
    pub fn context_entries(&self) -> Vec<ContextEntry> {
        let frames = self.lexer.context_frames();
        let depth = frames.len();
        let mut entries = Vec::new();
        let mut first = true;
        let mut tracked = self.file_frames.iter().rev();
        for (idx, frame) in frames.iter().enumerate() {
            match frame {
                ContextFrame::File { line, text, loc } => {
                    let byte = (*loc).min(text.len());
                    let before =
                        render_context_bytes(&self.lexer, &self.eqtb, &text[..byte]);
                    let after =
                        render_context_bytes(&self.lexer, &self.eqtb, &text[byte..]);
                    let tracked_frame = tracked.next();
                    let pseudo = tracked_frame.and_then(|frame| frame.pseudo);
                    let bottom = pseudo.is_none();
                    let (before, after) = if tracked_frame
                        .is_some_and(|frame| frame.is_fake_eof_line(*line))
                    {
                        (String::new(), String::new())
                    } else {
                        (before, after)
                    };
                    entries.push(ContextEntry {
                        description: format!("l.{line} "),
                        before,
                        after,
                        bottom,
                        top: first,
                    });
                    first = false;
                    if bottom {
                        break;
                    }
                }
                ContextFrame::Tokens { list, pos } => {
                    let meta_idx = depth.saturating_sub(1 + idx);
                    let meta = self
                        .context_meta
                        .get(meta_idx)
                        .or_else(|| self.context_meta.last());
                    let meta = match meta {
                        Some(FrameMeta::Tokens(meta)) => Some(meta),
                        _ => None,
                    };
                    if let Some(TokensMeta {
                        kind: TokenContextKind::List(TokenListKind::Output),
                        ..
                    }) = meta
                    {
                        if *pos >= list.len() {
                            continue;
                        }
                    }
                    let was_top = first;
                    if let Some(TokensMeta {
                        kind: TokenContextKind::Macro {
                            name,
                            param_text,
                            body,
                        },
                        segments,
                    }) = meta
                    {
                        let last_index = pos.checked_sub(1).filter(|_| *pos <= list.len() + 1);
                        let mut parameter_segment = None;
                        if let Some(li) = last_index {
                            for &segment in segments {
                                if li >= segment.start
                                    && li < segment.start.saturating_add(segment.len)
                                {
                                    if let SegmentBody::Argument { body_after } = segment.body
                                    {
                                        parameter_segment = Some((segment, body_after));
                                    }
                                    break;
                                }
                            }
                        }
                        if let Some((segment, body_after)) = parameter_segment {
                            let arg_end = (segment.start + segment.len).min(list.len());
                            let arg_start = segment.start.min(arg_end);
                            let arg = &list[arg_start..arg_end];
                            let relative = pos.saturating_sub(arg_start).min(arg.len());
                            // An exhausted parameter list is popped before a
                            // macro body is fed to the scanner, so it is only
                            // visible while it is the top context (or while
                            // some of its tokens are still unread).
                            if relative < arg.len() || was_top {
                                let before = self.render_token_slice(&arg[..relative]);
                                let after = self.render_token_slice(&arg[relative..]);
                                entries.push(ContextEntry {
                                    description: String::from("<argument> "),
                                    before,
                                    after,
                                    bottom: false,
                                    top: first,
                                });
                                first = false;
                            }
                            entries.push(self.macro_context_entry(
                                *name,
                                param_text,
                                body,
                                body_after,
                                false,
                            ));
                        } else {
                            let body_consumed = if *pos == 0 {
                                0
                            } else {
                                let li = (*pos - 1).min(list.len().saturating_sub(1));
                                let mut consumed = body.len();
                                for &segment in segments {
                                    if li >= segment.start
                                        && li < segment.start.saturating_add(segment.len)
                                    {
                                        consumed = match segment.body {
                                            SegmentBody::Body { body_start } => {
                                                body_start + (li - segment.start) + 1
                                            }
                                            SegmentBody::Argument { body_after } => body_after,
                                        };
                                        break;
                                    }
                                }
                                consumed
                            };
                            entries.push(self.macro_context_entry(
                                *name,
                                param_text,
                                body,
                                body_consumed,
                                was_top,
                            ));
                            first = false;
                        }
                    } else {
                        let kind = match meta.map(|meta| &meta.kind) {
                            Some(TokenContextKind::List(kind)) => *kind,
                            _ => TokenListKind::Inserted,
                        };
                        if kind == TokenListKind::Deferred {
                            continue;
                        }
                        let marker = if kind == TokenListKind::BackedUp && *pos < list.len() {
                            "<to be read again> "
                        } else {
                            kind.marker()
                        };
                        let split = (*pos).min(list.len());
                        let (before, after) = if *pos >= list.len() {
                            (self.render_token_slice(list), String::new())
                        } else {
                            (
                                self.render_token_slice(&list[..split]),
                                self.render_token_slice(&list[split..]),
                            )
                        };
                        entries.push(ContextEntry {
                            description: String::from(marker),
                            before,
                            after,
                            bottom: false,
                            top: was_top,
                        });
                        first = false;
                    }
                }
            }
        }
        if let Some(outer) = &self.isolated_context {
            if !entries.iter().any(|entry| entry.bottom) {
                entries.extend(outer.iter().map(|entry| {
                    let mut entry = entry.clone();
                    entry.top = false;
                    entry
                }));
            }
        }
        entries
    }

    /// Give `\input`, `\openin` and `\pdffilesize` a place to read files.
    ///
    /// The expander owns the read streams, so it owns the file source too:
    /// `\openin` fills a stream here and `\pdffilesize` only asks for bytes.
    pub fn set_file_source(&mut self, source: Box<dyn FileSource>) {
        self.file_source = Some(source);
    }

    /// Where files are read.
    /// Give `\directlua` an interpreter, which is also what defines the
    /// name: it is LuaTeX's alone (see `install_luatex`).
    pub fn set_lua_source(&mut self, source: Box<dyn LuaSource>) {
        self.install_luatex();
        self.lua = Some(Rc::from(source));
    }

    /// Take the nodes Lua chunks wrote with `node.write`, in order.
    pub(crate) fn take_lua_write_nodes(&mut self) -> Vec<Node> {
        std::mem::take(&mut self.lua_writes)
    }

    pub fn file_source_mut(&mut self) -> Option<&mut Box<dyn FileSource>> {
        self.file_source.as_mut()
    }

    pub fn push_tokens(&mut self, list: Vec<Spanned>) {
        self.push_token_level(list, TokensMeta::list(TokenListKind::Inserted), false);
    }

    /// Push a token list with the context marker `show_context` gives it.
    pub(crate) fn push_tokens_as(&mut self, list: Vec<Spanned>, kind: TokenListKind) {
        // `begin_token_list` shows a token-list parameter's body when
        // `\tracingmacros>1` (tex.web:1990): `\everyvbox->\relax `.  Macro
        // bodies are shown by `macro_call` at `\tracingmacros>0` instead.
        if self.eqtb.int_par(crate::eqtb::IntPar::TracingMacros) > 1 {
            if let Some(name) = kind.trace_name() {
                self.trace_token_list(name, &list);
            }
        }
        self.push_token_level(list, TokensMeta::list(kind), false);
    }

    /// Push an alignment's `u` template, whose end sets `align_state` to
    /// zero (tex.web:7007) rather than reading a marker token.
    pub fn push_u_template(&mut self, list: Vec<Spanned>) {
        self.push_token_level(list, TokensMeta::list(TokenListKind::Template), true);
    }

    #[must_use]
    pub fn lexer(&self) -> &Lexer {
        &self.lexer
    }

    /// `align_state`: braces counted relative to the alignment
    /// (tex.web:15322).
    pub(crate) fn name_in_progress(&self) -> bool {
        self.name_in_progress
    }

    pub(crate) fn set_name_in_progress(&mut self, value: bool) {
        self.name_in_progress = value;
    }

    #[must_use]
    pub fn align_state(&self) -> i32 {
        self.lexer.align_state()
    }

    pub fn set_align_state(&mut self, value: i32) {
        self.lexer.set_align_state(value);
    }

    pub fn lexer_mut(&mut self) -> &mut Lexer {
        &mut self.lexer
    }

    #[must_use]
    pub fn eqtb(&self) -> &Eqtb {
        &self.eqtb
    }

    /// The eqtb and the lexer together, for a loader that has to read tokens
    /// from one and write meanings into the other at the same time.
    pub fn parts_mut(&mut self) -> (&mut Eqtb, &mut Lexer) {
        (&mut self.eqtb, &mut self.lexer)
    }

    pub fn eqtb_mut(&mut self) -> &mut Eqtb {
        &mut self.eqtb
    }

    /// The mode the four mode tests answer about.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Record the mode the interpreter is building its current list in.
    /// Every `push_nest` and `pop_nest` comes through here.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Record the space factor of the current horizontal list, for
    /// `\the\spacefactor`.
    pub fn set_space_factor(&mut self, value: i32) {
        self.space_factor = value;
    }

    /// Record the name `\jobname` reports.
    pub fn set_jobname(&mut self, name: &str) {
        self.jobname = name.as_bytes().to_vec();
    }

    /// The control sequence automatic paragraph tokens use (web2c
    /// `par_token`), `\par` unless `\partokenname` changed it.
    #[must_use]
    pub fn partoken(&self) -> Cs {
        self.partoken
    }

    /// Restore the automatic paragraph token from a format image.
    pub fn set_partoken(&mut self, cs: Cs) {
        self.partoken = cs;
    }

    /// `\partokenname` (partoken.ch): read the next token unexpanded; a
    /// control sequence becomes the paragraph token, globally.
    pub fn scan_partoken_name(&mut self) {
        if let Some((token, _span)) = self.next_spanned() {
            let cs = match token {
                Token::Cs(cs) => Some(cs),
                Token::Char(c, Catcode::Active) => {
                    Some(self.lexer.interner_mut().intern_active(u32::from(c)))
                }
                _ => None,
            };
            if let Some(cs) = cs {
                self.partoken = cs;
            }
        }
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diags
    }

    pub fn take_diagnostics(&mut self) -> Vec<Diagnostic> {
        std::mem::take(&mut self.diags)
    }

    /// Enter the LuaTeX names into the eqtb: `\directlua`,
    /// `\luaescapestring`, `\luatexversion` and `\luatexrevision`.
    ///
    /// They are LuaTeX's alone: `latex.ltx` uses
    /// `\ifx\directlua\undefined` to tell the engines apart, so a build
    /// that defined them always would make every format take the Lua path.
    /// A host with an interpreter calls this once, before the run.
    pub fn install_luatex(&mut self) {
        self.define_primitive(b"directlua", Primitive::Directlua);
        self.define_primitive(b"luaescapestring", Primitive::Luaescapestring);
        self.define_primitive(b"luatexversion", Primitive::Luatexversion);
        self.define_primitive(b"luatexrevision", Primitive::Luatexrevision);
        self.define_primitive(b"pdfvariable", Primitive::Pdfvariable);
        self.define_primitive(b"lastnamedcs", Primitive::Lastnamedcs);
        self.define_primitive(b"initcatcodetable", Primitive::Initcatcodetable);
        self.define_primitive(b"savecatcodetable", Primitive::Savecatcodetable);
        // `\Ustack` is LuaTeX's math primitive, and `amsmath` chooses its
        // Lua form of `\frac` whenever `\directlua` exists:
        // `{\Ustack{\begingroup#1\endgroup\over#2}}`.  This engine's math
        // model is TeX's, where that field is already a braced list, so
        // the argument is handed on unchanged -- a definition, not a
        // primitive, because the primitive's stacking rule is LuaTeX's
        // revised math model and this engine has no such model to stack in.
        let ustack = self.lexer.interner_mut().intern_multi(b"Ustack");
        let span = SourceSpan::SYNTHETIC;
        let id = self.eqtb.add_macro(Macro {
            param_text: Rc::from([Token::Param(1)]),
            body: Rc::from([
                (Token::Char('{', Catcode::BeginGroup), span),
                (Token::Param(1), span),
                (Token::Char('}', Catcode::EndGroup), span),
            ]),
            long: false,
            outer: false,
            protected: true,
        });
        self.eqtb.set(ustack, Meaning::Macro(id), false);
        self.eqtb.release_macro(id);
        let cs = self.lexer.interner_mut().intern_multi(b"catcodetable");
        self.eqtb
            .set(cs, Meaning::IntPar(IntPar::Catcodetable), true);
    }

    /// Bind `name` to `primitive`, as `\let\name<primitive>` would but
    /// with the meaning itself.
    ///
    /// `tex.enableprimitives` is how a LuaTeX package reaches a primitive
    /// the format did not predefine: `tex.enableprimitives('pgfutil@',
    /// {'luaescapestring'})` is what makes `\pgfutil@luaescapestring`
    /// exist.
    pub fn define_primitive(&mut self, name: &[u8], primitive: Primitive) {
        let cs = self.lexer.interner_mut().intern_multi(name);
        self.eqtb.set(cs, Meaning::Primitive(primitive), true);
    }

    /// The next token, unexpanded.
    pub fn next_token(&mut self) -> Option<Token> {
        self.next_spanned().map(|(token, _)| token)
    }

    /// The next token after expansion: macro calls are performed, `\csname` is
    /// resolved, and the first token that cannot expand is returned.
    pub fn next_expanded(&mut self) -> Option<Token> {
        self.next_expanded_with_frozen().0
    }

    /// `next_expanded`, also reporting whether the token was protected by a
    /// `\noexpand` marker.  `\if` and `\ifcat` need that flag for TeX's
    /// `get_x_token_or_active_char` (tex.web:9820), which sees a frozen
    /// active character as category 13.
    fn next_expanded_with_frozen(&mut self) -> (Option<Token>, bool) {
        self.budget = EXPANSION_BUDGET;
        loop {
            let Some((token, _, frozen)) = self.next_raw() else {
                return (None, false);
            };
            if frozen {
                return (Some(token), true);
            }
            let token = self.active_to_cs(token);
            let Token::Cs(cs) = token else {
                return (Some(token), false);
            };
            if !self.expand_one(cs) {
                return (Some(token), false);
            }
            if self.budget == 0 {
                let span = self.lexer.span();
                self.report_runaway();
                self.diag_at(DiagnosticKind::ExpansionLimit, span);
                self.limit_hit = true;
                return (None, false);
            }
            self.budget -= 1;
        }
    }

    /// The save stack's depth and the group nesting, for `PRELUM_TIMING`.
    #[must_use]
    pub fn depths(&self) -> (usize, usize) {
        self.eqtb.depths()
    }

    /// `PRELUM_TIMING`'s save-stack counters.
    #[must_use]
    pub fn save_work(&self) -> (u64, u64) {
        self.eqtb.save_work()
    }

    /// Whether the last scan stopped because the expansion budget ran out.
    /// The interpreter ends the run on it: TeX's overflow is fatal
    /// (tex.web:1183), and a scan that gave up half way has no tokens to
    /// hand back.
    #[must_use]
    pub fn hit_expansion_limit(&self) -> bool {
        self.limit_hit
    }

    /// An active character is a control sequence with a character's name.  TeX
    /// makes this conversion inside `get_next` (tex.web:7395); this engine
    /// makes it on the path that executes tokens, so `get_token` still hands
    /// the character to `\string` and `\uppercase`.
    fn active_to_cs(&mut self, token: Token) -> Token {
        match token {
            Token::Char(c, Catcode::Active) => {
                Token::Cs(self.lexer.interner_mut().intern_active(u32::from(c)))
            }
            other => other,
        }
    }

    /// One step of `expand` (`tex.web:7663`): perform the expansion of `cs`
    /// and say whether there was one.
    ///
    /// `next_expanded` repeats this until a token cannot expand.  The scan of
    /// a definition does the same thing and stops at a protected macro, which
    /// is why the step is a function of its own: `expand` refuses to expand
    /// one (`etex.ch:2758`), while the `macro_call` of `get_x_token` does not.
    pub(crate) fn take_primitive_override(&mut self) -> Option<Meaning> {
        self.primitive_override.take()
    }

    fn expand_one(&mut self, cs: Cs) -> bool {
        if let Some((recent, next)) = &mut self.trace {
            if recent.len() < 32 {
                recent.push(cs);
            } else {
                recent[*next] = cs;
                *next = (*next + 1) % 32;
            }
        }
        // `if tracing_commands>1 then show_cur_cmd_chr` (tex.web:7682):
        // `expand` traces the token it is about to expand.  A macro is not
        // traced here -- `macro_call` is a different path, and
        // `\tracingmacros` is what prints it -- and neither is a token
        // that `main_control` executes, so the trace is rolled back if the
        // match below turns out to be the `othercases` branch.
        let overridden = self.primitive_override.take();
        let meaning = overridden.unwrap_or_else(|| self.eqtb.get(cs));
        let tracing = self.eqtb.int_par(IntPar::TracingCommands) > 1;
        let traced = tracing
            && !matches!(
                meaning,
                Meaning::Macro(_)
                    | Meaning::Relax
                    | Meaning::CharToken { .. }
                    | Meaning::Undefined
            );
        let rollback = if traced {
            Some((self.trace_log.len(), self.shown_mode))
        } else {
            None
        };
        if traced {
            self.show_command(cs);
        }
        match meaning {
            Meaning::Macro(id) => self.call(id, Some(cs)),
            Meaning::LuaCall {
                id,
                expandable: true,
            } => {
                if id <= 0 {
                    self.diag(DiagnosticKind::LuaError {
                        message: "luacall: invalid number".to_string(),
                    });
                } else {
                    self.run_lua_function(id, false);
                }
            }
            // `input` is expandable (tex.web:7686): `\message{\input file}`
            // scans the file's tokens as part of the message, and `\@@input`
            // in LaTeX's `\SHOWFILE` relies on it.
            Meaning::Primitive(Primitive::Input) => {
                if self.name_in_progress {
                    let span = self.lexer.span();
                    self.push_back((Token::Cs(cs), span));
                    self.push_tokens_as(
                        vec![(Token::Cs(self.relax), span)],
                        TokenListKind::Inserted,
                    );
                } else {
                    self.expand_input();
                }
            }
            Meaning::Primitive(Primitive::Scantokens) => self.expand_scantokens(),
            Meaning::Primitive(Primitive::Scantextokens) => self.expand_scantextokens(),
            Meaning::Primitive(Primitive::Begincsname) => self.begin_csname(),
            Meaning::Primitive(Primitive::Csstring) => self.cs_string(),
            Meaning::Primitive(Primitive::Endinput) => self.lexer.end_input(),
            // `top_bot_mark` (tex.web:7907): the mark's text is read as if it
            // stood in the input, so `\botmark` expands to the tokens of the
            // last mark.  The singular primitives are class 0; e-TeX's plural
            // forms scan a class digit first (etex.ch:1042) and read that
            // class's cur_mark slot.
            Meaning::ToksPar(
                p @ (ToksPar::TopMark
                | ToksPar::FirstMark
                | ToksPar::BotMark
                | ToksPar::SplitFirstMark
                | ToksPar::SplitBotMark),
            ) => {
                let tokens = self.eqtb.toks_par(p).to_vec();
                self.push_tokens_as(tokens, TokenListKind::Mark);
            }
            Meaning::Primitive(
                p @ (Primitive::TopMarks
                | Primitive::FirstMarks
                | Primitive::BotMarks
                | Primitive::SplitFirstMarks
                | Primitive::SplitBotMarks),
            ) => {
                let class = self.scan_register();
                let kind = match p {
                    Primitive::TopMarks => MarkKind::Top,
                    Primitive::FirstMarks => MarkKind::First,
                    Primitive::BotMarks => MarkKind::Bot,
                    Primitive::SplitFirstMarks => MarkKind::SplitFirst,
                    _ => MarkKind::SplitBot,
                };
                let tokens = self.eqtb.mark(class, kind).to_vec();
                self.push_tokens_as(tokens, TokenListKind::Mark);
            }
            // `expand` complains and does not put the token back
            // (tex.web:7693, 7723), so `\edef\x{\undefined y}` is `y` in
            // TeX: `\edef`, a deferred `\write`, and every other expanded
            // scan report the name here and drop it.
            Meaning::Undefined => {
                let name = String::from_utf8_lossy(self.lexer.interner().name(cs))
                    .into_owned();
                self.diag(DiagnosticKind::UndefinedControlSequence { name });
                return true;
            }
            Meaning::Primitive(Primitive::Expandafter) => self.expandafter(),
            // tex.web:7716: the token after \noexpand is read now and put
            // back behind a marker, so a token pushed back in between -- the
            // \ifx of expl3's \__cs_generate_variant:N is one -- lands in
            // front of it and the marker is consumed with the token.
            //
            // The read is `get_token` (tex.web:7715), which does not skip a
            // blank.
            Meaning::Primitive(Primitive::Noexpand) => {
                let saved_scanner = std::mem::replace(&mut self.scanner, ScanStatus::Normal);
                let next = self.next_spanned();
                self.scanner = saved_scanner;
                if let Some((token, span)) = next {
                    self.push_back((token, span));
                    // Only something that can expand is marked
                    // (tex.web:7716).  An active character is marked as
                    // well, because TeX stores it as a control sequence
                    // (`cur_tok>=cs_token_flag`, tex.web:7302), and
                    // `\ifcat\noexpand~a` has to see category 13 rather
                    // than whatever `~` expands to.  A plain character
                    // has nothing to suppress, so `\ifx\noexpand a a`
                    // is true.
                    if matches!(token, Token::Cs(_) | Token::Char(_, Catcode::Active)) {
                        self.push_back((Token::DontExpand, span));
                    }
                }
            }
            // `\primitive`/`\pdfprimitive`: install the primitive meaning of
            // the next control sequence on it, ignoring its definition.
            Meaning::Primitive(Primitive::Primitive | Primitive::Pdfprimitive) => {
                self.install_primitive_meaning();
            }
            // `\unless` (e-TeX) inverts the conditional that follows it.
            Meaning::Primitive(Primitive::Unless) => self.unless(),
            Meaning::Primitive(Primitive::Csname) => self.csname(),
            Meaning::Primitive(Primitive::The) => self.ins_the_toks(),
            // `\leftmarginkern`/`\rightmarginkern` (pdfTeX): the protrusion
            // kern at a box's margin (pdftex web, `left_margin_kern_code`).
            Meaning::Primitive(Primitive::Leftmarginkern) => {
                self.margin_kern(MarginSide::Left);
            }
            Meaning::Primitive(Primitive::Rightmarginkern) => {
                self.margin_kern(MarginSide::Right);
            }
            // e-TeX's `\unexpanded`: the tokens go back into the input
            // as they are.  In the document the loop that reads them next
            // expands them, which is what TeX does; inside a definition
            // `scan_body` splices the list instead, so they never reach
            // the input at all (tex.web:9399).
            Meaning::Primitive(Primitive::Unexpanded) => {
                let tokens = self.scan_tokens(false);
                self.push_back_all(tokens);
            }
            // pdfTeX's `\expanded`: the text is expanded to the end and the
            // tokens are inserted, so the loop reads them (and expands them
            // again, which is what `\edef\x{\expanded{\noexpand\a}}`
            // shows: the `\noexpand` survives `\expanded` and not the
            // definition scan).
            Meaning::Primitive(Primitive::Expanded) => {
                let tokens = self.scan_tokens(true);
                self.push_back_all(tokens);
            }
            // e-TeX's `\detokenize`: the text becomes characters, which
            // the loop then reads like any other token.
            Meaning::Primitive(Primitive::Pdfvariable) => self.pdf_variable(),
            // LuaTeX's DVI feedback/variable have no queryable values; the
            // PDF feedback convert answers the common backend queries.
            Meaning::Primitive(Primitive::Dvifeedback | Primitive::Dvivariable) => {}
            Meaning::Primitive(Primitive::Pdffeedback) => self.pdf_feedback(),
            Meaning::Primitive(Primitive::Immediateassignment) => {
                self.immediate_assignment();
            }
            Meaning::Primitive(Primitive::Immediateassigned) => {
                self.immediate_assigned();
            }
            // LuaTeX's function/bytecode converts call a registered callback.
            Meaning::Primitive(Primitive::Luafunction) => {
                let id = self.scan_int();
                if id <= 0 {
                    self.diag(DiagnosticKind::LuaError {
                        message: "luafunction: invalid number".to_string(),
                    });
                } else {
                    self.run_lua_function(id, false);
                }
            }
            Meaning::Primitive(Primitive::Luabytecode) => {
                let id = self.scan_int();
                if !(0..=65_535).contains(&id) {
                    self.diag(DiagnosticKind::LuaError {
                        message: "luabytecode: invalid number".to_string(),
                    });
                } else {
                    self.run_lua_function(id, true);
                }
            }
            Meaning::Primitive(Primitive::Lastnamedcs) => self.inject_last_named_cs(),
            Meaning::Primitive(Primitive::Directlua) => self.directlua(),
            Meaning::Primitive(Primitive::Luaescapestring) => self.lua_escape_string(),
            Meaning::Primitive(Primitive::Detokenize) => {
                let tokens = self.detokenize();
                self.push_back_all(tokens);
            }
            // pdfTeX's identity: `\pdftexrevision` is a `convert`, so it
            // expands to the revision as characters (pdftex.web:10857).
            Meaning::Primitive(Primitive::Luatexrevision) => {
                let span = self.lexer.span();
                let tokens = string_tokens(LUATEX_REVISION, span);
                self.push_back_all(tokens);
            }
            // LuaTeX's banner and format name converts: the latter is the
            // empty string in the reference unless a format supplies one.
            Meaning::Primitive(Primitive::Luatexbanner) => {
                let span = self.lexer.span();
                self.push_string(LUATEX_BANNER, span);
            }
            Meaning::Primitive(Primitive::Formatname) => {
                let span = self.lexer.span();
                self.push_string("", span);
            }
            Meaning::Primitive(Primitive::Pdftexrevision) => {
                let span = self.lexer.span();
                let tokens = string_tokens(PDFTEX_REVISION, span);
                self.push_back_all(tokens);
            }
            Meaning::Primitive(Primitive::Pdftexbanner) => {
                let span = self.lexer.span();
                self.push_string(PDFTEX_BANNER, span);
            }
            Meaning::Primitive(Primitive::Pdffontname) => {
                self.pdf_font_name(false);
            }
            Meaning::Primitive(Primitive::Pdffontobjnum) => {
                self.pdf_font_name(true);
            }
            Meaning::Primitive(Primitive::Pdfpageref) => self.pdf_page_ref(),
            Meaning::Primitive(Primitive::Pdfxformname) => self.pdf_xform_name(),
            Meaning::Primitive(Primitive::Pdfximagebbox) => self.pdf_ximage_bbox(),
            // `\XeTeXrevision` is the same kind of `convert` in XeTeX
            // (xetex.web:31230), so the revision is characters too.
            Meaning::Primitive(Primitive::XeTeXrevision) => {
                let span = self.lexer.span();
                let tokens = string_tokens(XETEX_REVISION, span);
                self.push_back_all(tokens);
            }
            // The three name converts and \XeTeXglyphname (xetex.web:30849)
            // read a font identifier and one or two indices, then expand to
            // the name the font gives.  An OpenType font has no AAT/Grahpite
            // names, so the expansion is empty; scanning keeps the input in
            // step.
            Meaning::Primitive(Primitive::XeTeXvariationName)
            | Meaning::Primitive(Primitive::XeTeXfeatureName) => {
                let _ = self.scan_font_ident();
                let _ = self.scan_int();
            }
            Meaning::Primitive(Primitive::XeTeXselectorName) => {
                let _ = self.scan_font_ident();
                let _ = self.scan_int();
                let _ = self.scan_int();
            }
            Meaning::Primitive(Primitive::XeTeXglyphName) => {
                let _ = self.scan_font_ident();
                let _ = self.scan_int();
            }
            // \Uchar<n>: the scalar as a character of category other
            // (xetex.web:11330).  \Ucharcat also reads the category and
            // refuses the ones a document may not create.
            Meaning::Primitive(Primitive::Uchar) => {
                let n = self.scan_int();
                let ch = self.char_code(n);
                let span = self.lexer.span();
                self.push_back((Token::Char(ch, Catcode::Other), span));
            }
            Meaning::Primitive(Primitive::Ucharcat) => {
                let n = self.scan_int();
                let ch = self.char_code(n);
                let cat = self.scan_int();
                let cat = match u8::try_from(cat).ok().and_then(Catcode::from_u8) {
                    // `illegal_Ucharcat_catcode`: below `left_brace`, above
                    // `active_char`, `out_param` or `ignore`
                    // (xetex.web:11129).  So active characters are allowed and
                    // the end-of-line, comment and invalid codes are not.
                    Some(
                        cat @ (Catcode::BeginGroup
                        | Catcode::EndGroup
                        | Catcode::MathShift
                        | Catcode::AlignTab
                        | Catcode::Parameter
                        | Catcode::Superscript
                        | Catcode::Subscript
                        | Catcode::Space
                        | Catcode::Letter
                        | Catcode::Other
                        | Catcode::Active),
                    ) => cat,
                    _ => {
                        self.diag(DiagnosticKind::InvalidCatcode(cat));
                        Catcode::Other
                    }
                };
                let span = self.lexer.span();
                self.push_back((Token::Char(ch, cat), span));
            }
            Meaning::Primitive(Primitive::Pdfcolorstackinit) => self.pdf_colorstack_init(),
            Meaning::Primitive(Primitive::Pdffontsize) => self.pdf_font_size(),
            Meaning::Primitive(Primitive::Pdfcreationdate | Primitive::Creationdate) => {
                let span = self.lexer.span();
                let tokens = string_tokens(PDFTEX_CREATION_DATE, span);
                self.push_back_all(tokens);
            }
            Meaning::Primitive(Primitive::Pdfstrcmp | Primitive::Strcmp) => self.pdf_strcmp(),
            Meaning::Primitive(Primitive::Pdfescapestring) => self.pdf_escape_string(),
            Meaning::Primitive(Primitive::Pdfescapename) => self.pdf_escape_name(),
            Meaning::Primitive(Primitive::Pdfescapehex) => self.pdf_escape_hex(),
            Meaning::Primitive(Primitive::Pdfunescapehex) => self.pdf_unescape_hex(),
            Meaning::Primitive(Primitive::Pdfmatch) => self.pdf_match(),
            Meaning::Primitive(Primitive::Pdflastmatch) => self.pdf_last_match(),
            Meaning::Primitive(Primitive::Pdffilesize | Primitive::Filesize) => {
                self.pdf_file_size()
            }
            Meaning::Primitive(Primitive::Pdffiledump | Primitive::Filedump) => {
                self.file_dump()
            }
            Meaning::Primitive(Primitive::Pdfmdfivesum | Primitive::Mdfivesum) => {
                self.file_md5()
            }
            Meaning::Primitive(Primitive::Pdffilemoddate | Primitive::Filemoddate) => {
                self.file_moddate()
            }
            Meaning::Primitive(Primitive::Pdfuniformdeviate | Primitive::Uniformdeviate) => {
                self.uniform_deviate()
            }
            Meaning::Primitive(Primitive::Pdfnormaldeviate | Primitive::Normaldeviate) => {
                let value = self.randoms_mut().normal();
                let span = self.lexer.span();
                self.push_back_all(string_tokens(&print_int(value), span));
            }
            Meaning::Primitive(Primitive::Number) => self.number(),
            // LuaTeX's `\mathstyle` is a convert: the current style number,
            // or -1 outside math (texmath.c:print_math_style).
            Meaning::Primitive(Primitive::MathStyle) => {
                let value = self.math_style.map_or(-1, i32::from);
                let span = self.lexer.span();
                self.push_back_all(string_tokens(&print_int(value), span));
            }
            // LuaTeX's `\insertht<n>` and pdfTeX's `\pdfinsertht<n>`
            // converts: the height taken by class n on the current page,
            // printed like `\the<dimen>` (0pt if none).
            Meaning::Primitive(Primitive::Insertht | Primitive::Pdfinsertht) => {
                let n = self.scan_register();
                let h = self
                    .insert_heights
                    .get(usize::from(n))
                    .copied()
                    .unwrap_or(0);
                let text = if h == 0 {
                    "0pt".to_string()
                } else {
                    format!("{}pt", print_scaled(h))
                };
                let span = self.lexer.span();
                self.push_string(&text, span);
            }
            // LuaTeX's `\fontid` convert: the font-table number.
            Meaning::Primitive(Primitive::FontId) => {
                let font = self.scan_font_ident();
                let span = self.lexer.span();
                let tokens = string_tokens(&print_int(i32::from(font)), span);
                self.push_back_all(tokens);
            }
            Meaning::Primitive(Primitive::String) => self.string(),
            Meaning::Primitive(Primitive::Meaning) => self.meaning(),
            Meaning::Primitive(Primitive::Romannumeral) => self.romannumeral(),
            // `\jobname` is a `convert` too (tex.web:9273): the name as
            // characters, spaces as spaces and everything else as "other".
            Meaning::Primitive(Primitive::Jobname) => {
                let span = self.lexer.span();
                let tokens: Vec<Spanned> = self
                    .jobname
                    .iter()
                    .map(|&b| string_token(b, span))
                    .collect();
                self.push_back_all(tokens);
            }
            // `\fontname` is a `convert` (tex.web:9236): the name the font
            // was loaded under, then ` at <size>pt` when that is not its
            // design size.
            Meaning::Primitive(Primitive::Fontname) => self.font_name(),
            // `\eTeXrevision` is a `convert` too (etex.ch:3211): the
            // revision as characters.
            Meaning::Primitive(Primitive::EtexRevision) => {
                let span = self.lexer.span();
                self.push_string(ETEX_REVISION, span);
            }
            // Conditionals are expandable: `expand` has a case for
            // `if_test` and for `fi_or_else` (tex.web:7690), which is
            // why a conditional inside a scanned value is *executed*
            // rather than returned.
            Meaning::Primitive(
                p @ (Primitive::If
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
                | Primitive::Iftrue
                | Primitive::Iffalse
                | Primitive::Ifcondition
                | Primitive::Or
                | Primitive::Else
                | Primitive::Fi),
            ) => self.conditional(p, Token::Cs(cs), self.lexer.span()),
            _ => {
                // Not an expandable token: `main_control` will fetch it
                // again and trace it there, so the tentative line goes away.
                if let Some((len, shown)) = rollback {
                    self.trace_log.truncate(len);
                    self.shown_mode = shown;
                }
                // A `\primitive` meaning waits for the token to be executed
                // or read by a scanner.
                if overridden.is_some() {
                    self.primitive_override = overridden;
                }
                return false;
            }
        }
        true
    }

    /// `\pdfvariable` (luatex: `variable_cmd`): names one of pdfTeX's
    /// backend variables.  LuaTeX turns the keyword into an internal
    /// register token so both `\pdfvariable horigin` and
    /// `\pdfvariable gentounicode=1` work.  This engine keeps the backend
    /// state outside the TeX eqtb, so the value is read back as dimension or
    /// integer text and an assignment is consumed.
    fn pdf_variable(&mut self) {
        let mut keyword_int = false;
        let mut keyword_text = String::new();
        let mut alias = None;
        if self.scan_keyword(b"gentounicode") {
            keyword_int = true;
            keyword_text.push('0');
        } else if self.scan_keyword(b"compresslevel") {
            keyword_int = true;
            alias = Some(self.pdf_variable_alias(
                b"prelum@pdfvariable@compresslevel",
                IntPar::PdfCompressLevel,
            ));
        } else if self.scan_keyword(b"minorversion") {
            keyword_int = true;
            alias = Some(self.pdf_variable_alias(
                b"prelum@pdfvariable@minorversion",
                IntPar::PdfMinorVersion,
            ));
        } else if self.scan_keyword(b"majorversion") {
            keyword_int = true;
            alias = Some(self.pdf_variable_alias(
                b"prelum@pdfvariable@majorversion",
                IntPar::PdfMajorVersion,
            ));
        } else if self.scan_keyword(b"objcompresslevel") {
            keyword_int = true;
            alias = Some(self.pdf_variable_alias(
                b"prelum@pdfvariable@objcompresslevel",
                IntPar::PdfObjCompressLevel,
            ));
        } else if self.scan_keyword(b"linkmargin") {
            alias = Some(self.pdf_variable_dimen_alias(
                b"prelum@pdfvariable@linkmargin",
                DimenPar::PdfLinkMargin,
            ));
        } else if self.scan_keyword(b"pagesattr") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@pagesattr",
                ToksPar::PdfPagesAttr,
            ));
        } else if self.scan_keyword(b"pageresources") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@pageresources",
                ToksPar::PdfPageResources,
            ));
        } else if self.scan_keyword(b"pageattr") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@pageattr",
                ToksPar::PdfPageAttr,
            ));
        } else if self.scan_keyword(b"xformattr") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@xformattr",
                ToksPar::PdfVariableXFormAttr,
            ));
        } else if self.scan_keyword(b"xformresources") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@xformresources",
                ToksPar::PdfVariableXFormResources,
            ));
        } else if self.scan_keyword(b"pkmode") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@pkmode",
                ToksPar::PdfVariablePkMode,
            ));
        } else if self.scan_keyword(b"trailerid") {
            alias = Some(self.pdf_variable_toks_alias(
                b"prelum@pdfvariable@trailerid",
                ToksPar::PdfVariableTrailerId,
            ));
        } else if self.scan_keyword(b"horigin") || self.scan_keyword(b"vorigin") {
            keyword_text.push_str("1in");
        } else {
            self.diag(DiagnosticKind::MissingNumber);
            return;
        }
        if let Some(cs) = alias {
            let span = self.lexer.span();
            self.push_back((Token::Cs(cs), span));
            return;
        }
        let mut next = self.next_expanded_spanned();
        while let Some((Token::Char(' ', _), _)) = next {
            next = self.next_expanded_spanned();
        }
        if let Some((Token::Char('=', _), _)) = next {
            if keyword_int {
                let _ = self.scan_int();
            } else {
                let _ = self.scan_dimen();
            }
            return;
        }
        if let Some(token) = next {
            self.push_back(token);
        }
        let span = self.lexer.span();
        self.push_back_all(string_tokens(&keyword_text, span));
    }

    /// Skip spaces and `\relax` tokens, returning the next expanded token.
    fn next_assignment_token(&mut self) -> Option<Spanned> {
        loop {
            let (token, span) = self.next_expanded_spanned()?;
            match token {
                Token::Char(_, Catcode::Space) => continue,
                Token::Cs(cs) if matches!(self.eqtb.get(cs), Meaning::Relax) => continue,
                _ => return Some((token, span)),
            }
        }
    }

    /// LuaTeX's `\immediateassignment`: put the next assignment command
    /// back for the interpreter to execute before continuing expansion.
    fn immediate_assignment(&mut self) {
        loop {
            let Some((token, span)) = self.next_assignment_token() else {
                return;
            };
            if self.immediate_prefix(&token) {
                continue;
            }
            self.execute_immediate_assignment(token, span);
            return;
        }
    }

    /// Consume one prefix command of an immediate assignment.
    fn immediate_prefix(&mut self, token: &Token) -> bool {
        let Token::Cs(cs) = token else {
            return false;
        };
        match self.eqtb.get(*cs) {
            Meaning::Primitive(Primitive::Global) => self.set_global(true),
            Meaning::Primitive(Primitive::Long) => self.set_long(true),
            Meaning::Primitive(Primitive::Outer) => self.set_outer(true),
            Meaning::Primitive(Primitive::Protected) => self.set_protected(true),
            _ => return false,
        }
        true
    }

    fn maybe_equals(&mut self) {
        if let Some((token, span)) = self.next_nonspace() {
            if token != Token::Char('=', Catcode::Other) {
                self.push_back((token, span));
            }
        }
    }

    fn execute_immediate_assignment(&mut self, token: Token, span: SourceSpan) {
        let Token::Cs(cs) = token else {
            let _ = self.take_global();
            return;
        };
        let meaning = self.eqtb.get(cs);
        match meaning {
            Meaning::Primitive(Primitive::Def) => {
                self.define(DefKind::Def);
            }
            Meaning::Primitive(Primitive::Gdef) => {
                self.define(DefKind::Gdef);
            }
            Meaning::Primitive(Primitive::Edef) => {
                self.define(DefKind::Edef);
            }
            Meaning::Primitive(Primitive::Xdef) => {
                self.define(DefKind::Xdef);
            }
            Meaning::Primitive(Primitive::Let | Primitive::Glet) => {
                self.immediate_let(matches!(meaning, Meaning::Primitive(Primitive::Glet)));
            }
            Meaning::Primitive(Primitive::Advance) => {
                self.immediate_arithmetic(0);
            }
            Meaning::Primitive(Primitive::Multiply) => {
                self.immediate_arithmetic(1);
            }
            Meaning::Primitive(Primitive::Divide) => {
                self.immediate_arithmetic(2);
            }
            Meaning::Count(i) => {
                self.maybe_equals();
                let value = self.scan_int();
                let global = self.take_global();
                self.eqtb.set_count(i, value, global);
            }
            Meaning::Primitive(Primitive::Count) => {
                let i = self.scan_register();
                self.maybe_equals();
                let value = self.scan_int();
                let global = self.take_global();
                self.eqtb.set_count(i, value, global);
            }
            Meaning::Dimen(i) => {
                self.maybe_equals();
                let value = self.scan_dimen();
                let global = self.take_global();
                self.eqtb.set_dimen(i, value, global);
            }
            Meaning::Primitive(Primitive::Dimen) => {
                let i = self.scan_register();
                self.maybe_equals();
                let value = self.scan_dimen();
                let global = self.take_global();
                self.eqtb.set_dimen(i, value, global);
            }
            Meaning::IntPar(p) => {
                self.maybe_equals();
                let value = self.scan_int();
                let global = self.take_global();
                self.eqtb.set_int_par(p, value, global);
            }
            Meaning::DimenPar(p) => {
                self.maybe_equals();
                let value = self.scan_dimen();
                let global = self.take_global();
                self.eqtb.set_dimen_par(p, value, global);
            }
            Meaning::Skip(i) => {
                self.maybe_equals();
                let glue = self.scan_glue();
                let id = self.scanned_glue_id();
                let global = self.take_global();
                self.eqtb.set_skip_with_id(i, glue, id, global);
            }
            Meaning::Primitive(Primitive::Skip) => {
                let i = self.scan_register();
                self.maybe_equals();
                let glue = self.scan_glue();
                let id = self.scanned_glue_id();
                let global = self.take_global();
                self.eqtb.set_skip_with_id(i, glue, id, global);
            }
            Meaning::MuSkip(i) => {
                self.maybe_equals();
                let glue = self.scan_glue_mu();
                let id = self.scanned_glue_id();
                let global = self.take_global();
                self.eqtb.set_mu_skip_with_id(i, glue, id, global);
            }
            Meaning::Primitive(Primitive::Muskip) => {
                let i = self.scan_register();
                self.maybe_equals();
                let glue = self.scan_glue_mu();
                let id = self.scanned_glue_id();
                let global = self.take_global();
                self.eqtb.set_mu_skip_with_id(i, glue, id, global);
            }
            Meaning::GluePar(p) => {
                self.maybe_equals();
                let glue = self.scan_glue();
                let id = self.scanned_glue_id();
                let global = self.take_global();
                self.eqtb.set_glue_par_with_id(p, glue, id, global);
            }
            Meaning::Toks(i) => {
                self.maybe_equals();
                let value = self.scan_tokens(false);
                let global = self.take_global();
                let id = if value.is_empty() {
                    0
                } else {
                    self.eqtb.fresh_toks_id()
                };
                self.eqtb.set_toks_with_id(i, value, id, global);
            }
            Meaning::ToksPar(p) => {
                self.maybe_equals();
                let value = self.scan_tokens(false);
                let global = self.take_global();
                self.eqtb.set_toks_par(p, value, global);
            }
            Meaning::Primitive(
                Primitive::Lccode
                | Primitive::Uccode
                | Primitive::Sfcode
                | Primitive::Mathcode
                | Primitive::Delcode,
            ) => {
                let kind = match meaning {
                    Meaning::Primitive(Primitive::Lccode) => Code::Lower,
                    Meaning::Primitive(Primitive::Uccode) => Code::Upper,
                    Meaning::Primitive(Primitive::Sfcode) => Code::SpaceFactor,
                    Meaning::Primitive(Primitive::Mathcode) => Code::Math,
                    _ => Code::Delimiter,
                };
                let ch = self.scan_int();
                self.maybe_equals();
                let value = self.scan_int();
                let global = self.take_global();
                if (0..=255).contains(&ch) {
                    self.eqtb.set_code(kind, ch as u8, value, global);
                }
            }
            _ => {
                let _ = self.take_global();
                let _ = span;
            }
        }
    }

    fn immediate_let(&mut self, forced_global: bool) {
        let Some(target) = self.scan_definition_target() else {
            let _ = self.take_global();
            return;
        };
        let global = forced_global || self.take_global();
        let mut source = self.next_nonspace();
        if matches!(source, Some((Token::Char('=', Catcode::Other), _))) {
            source = self.next_spanned();
            if source.as_ref().is_some_and(|(token, _)| self.is_blank(token)) {
                source = self.next_spanned();
            }
        }
        let meaning = match source {
            Some((token, span)) => self.meaning_of(token, span),
            None => {
                self.diag(DiagnosticKind::MissingToken);
                Meaning::Undefined
            }
        };
        self.eqtb.set(target, meaning, global);
    }

    fn immediate_arithmetic(&mut self, op: u8) {
        let Some((target, span)) = self.next_assignment_token() else {
            let _ = self.take_global();
            return;
        };
        enum Place {
            Count(u16),
            Dimen(u16),
            Skip(u16),
            MuSkip(u16),
            IntPar(IntPar),
            DimenPar(DimenPar),
            GluePar(GluePar),
        }
        let place = match &target {
            Token::Cs(cs) => match self.eqtb.get(*cs) {
                Meaning::Count(i) => Some(Place::Count(i)),
                Meaning::Dimen(i) => Some(Place::Dimen(i)),
                Meaning::Skip(i) => Some(Place::Skip(i)),
                Meaning::MuSkip(i) => Some(Place::MuSkip(i)),
                Meaning::IntPar(p) => Some(Place::IntPar(p)),
                Meaning::DimenPar(p) => Some(Place::DimenPar(p)),
                Meaning::GluePar(p) => Some(Place::GluePar(p)),
                Meaning::Primitive(Primitive::Count) => {
                    let i = self.scan_register();
                    Some(Place::Count(i))
                }
                Meaning::Primitive(Primitive::Dimen) => {
                    let i = self.scan_register();
                    Some(Place::Dimen(i))
                }
                Meaning::Primitive(Primitive::Skip) => {
                    let i = self.scan_register();
                    Some(Place::Skip(i))
                }
                Meaning::Primitive(Primitive::Muskip) => {
                    let i = self.scan_register();
                    Some(Place::MuSkip(i))
                }
                _ => None,
            },
            _ => None,
        };
        let Some(place) = place else {
            let _ = span;
            let _ = self.take_global();
            return;
        };
        let _ = self.scan_keyword(b"by");
        let global = self.take_global();
        let int_op = |old: i32, v: i32, op: u8, this: &mut Self| -> Option<i32> {
            let (a, b) = (i64::from(old), i64::from(v));
            let result = match op {
                0 => a + b,
                1 => a * b,
                _ => {
                    if v == 0 {
                        this.diag(DiagnosticKind::ArithmeticOverflow);
                        return None;
                    }
                    a / b
                }
            };
            if i32::try_from(result).is_ok() {
                Some(result as i32)
            } else {
                this.diag(DiagnosticKind::ArithmeticOverflow);
                None
            }
        };
        match place {
            Place::Count(i) => {
                let v = self.scan_int();
                if let Some(new) = int_op(self.eqtb.count(i), v, op, self) {
                    self.eqtb.set_count(i, new, global);
                }
            }
            Place::IntPar(p) => {
                let v = self.scan_int();
                if let Some(new) = int_op(self.eqtb.int_par(p), v, op, self) {
                    self.eqtb.set_int_par(p, new, global);
                }
            }
            Place::Dimen(i) => {
                let new = if op == 0 {
                    let v = i64::from(self.scan_dimen());
                    let old = i64::from(self.eqtb.dimen(i));
                    match i32::try_from(old + v) {
                        Ok(n) => Some(n),
                        Err(_) => {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        }
                    }
                } else {
                    let f = self.scan_int();
                    let old = self.eqtb.dimen(i);
                    match op {
                        1 => i32::try_from(i64::from(old) * i64::from(f)).ok().or_else(|| {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        }),
                        _ if f == 0 => {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        }
                        _ => Some(old / f),
                    }
                };
                if let Some(new) = new {
                    self.eqtb.set_dimen(i, new, global);
                }
            }
            Place::DimenPar(p) => {
                let new = if op == 0 {
                    let v = i64::from(self.scan_dimen());
                    let old = i64::from(self.eqtb.dimen_par(p));
                    match i32::try_from(old + v) {
                        Ok(n) => Some(n),
                        Err(_) => {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        }
                    }
                } else {
                    let f = self.scan_int();
                    let old = self.eqtb.dimen_par(p);
                    match op {
                        1 => i32::try_from(i64::from(old) * i64::from(f)).ok().or_else(|| {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        }),
                        _ if f == 0 => {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        }
                        _ => Some(old / f),
                    }
                };
                if let Some(new) = new {
                    self.eqtb.set_dimen_par(p, new, global);
                }
            }
            Place::Skip(i) | Place::MuSkip(i) => {
                let is_mu = matches!(place, Place::MuSkip(_));
                let old = if is_mu {
                    self.eqtb.mu_skip(i)
                } else {
                    self.eqtb.skip(i)
                };
                let new = match op {
                    0 => {
                        let delta = if is_mu {
                            self.scan_glue_mu()
                        } else {
                            self.scan_glue()
                        };
                        Some(self.glue_add(old, delta, false))
                    }
                    1 => {
                        let f = self.scan_int();
                        Some(self.glue_times(old, i64::from(f)))
                    }
                    _ => {
                        let d = self.scan_int();
                        if d == 0 {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        } else {
                            Some(self.glue_quotient(old, d))
                        }
                    }
                };
                if let Some(new) = new {
                    let id = self.scanned_glue_id();
                    if is_mu {
                        self.eqtb.set_mu_skip_with_id(i, new, id, global);
                    } else {
                        self.eqtb.set_skip_with_id(i, new, id, global);
                    }
                }
            }
            Place::GluePar(p) => {
                let old = self.eqtb.glue_par(p);
                let new = match op {
                    0 => {
                        let delta = self.scan_glue();
                        Some(self.glue_add(old, delta, false))
                    }
                    1 => {
                        let f = self.scan_int();
                        Some(self.glue_times(old, i64::from(f)))
                    }
                    _ => {
                        let d = self.scan_int();
                        if d == 0 {
                            self.diag(DiagnosticKind::ArithmeticOverflow);
                            None
                        } else {
                            Some(self.glue_quotient(old, d))
                        }
                    }
                };
                if let Some(new) = new {
                    let id = self.scanned_glue_id();
                    self.eqtb.set_glue_par_with_id(p, new, id, global);
                }
            }
        }
    }

    /// LuaTeX's `\immediateassigned`: re-queue the contents of the braced
    /// list so the interpreter runs each assignment at the current level.
    fn immediate_assigned(&mut self) {
        let Some((token, span)) = self.next_assignment_token() else {
            return;
        };
        if !matches!(token, Token::Char('{', Catcode::BeginGroup)) {
            self.push_back((token, span));
            return;
        }
        loop {
            let Some((token, span)) = self.next_assignment_token() else {
                return;
            };
            match token {
                Token::Char('}', Catcode::EndGroup) => break,
                Token::Char('{', Catcode::BeginGroup) => {
                    self.diag_at(DiagnosticKind::MissingToken, span);
                    break;
                }
                other => {
                    if self.immediate_prefix(&other) {
                        continue;
                    }
                    let _ = span;
                    self.execute_immediate_assignment(other, SourceSpan::SYNTHETIC);
                }
            }
        }
    }

    /// LuaTeX's `\pdffeedback`: a convert querying the PDF backend state
    /// (textoken.c:do_feedback_pdf).
    fn pdf_feedback(&mut self) {
        let span = self.lexer.span();
        let text = if self.scan_keyword(b"lastlink") {
            Some(self.eqtb.pdf().last_link.to_string())
        } else if self.scan_keyword(b"retval") {
            Some(self.eqtb.pdf().retval.to_string())
        } else if self.scan_keyword(b"lastobj") {
            Some(self.eqtb.pdf().last_obj.to_string())
        } else if self.scan_keyword(b"lastannot") {
            Some(self.eqtb.pdf().last_annot.to_string())
        } else if self.scan_keyword(b"xformname") {
            let k = self.scan_int();
            Some(k.to_string())
        } else if self.scan_keyword(b"creationdate") {
            Some(PDFTEX_CREATION_DATE.to_string())
        } else if self.scan_keyword(b"fontname") || self.scan_keyword(b"fontobjnum") {
            let font = self.scan_font_ident();
            if font == 0 {
                self.diag(DiagnosticKind::PdfBackend {
                    primitive: "pdffeedback",
                    message: "invalid font identifier".to_string(),
                });
                Some("0".to_string())
            } else {
                let pdf = self.eqtb.pdf_mut();
                let number = match pdf.font_objects.get(&font) {
                    Some(&number) => number,
                    None => {
                        let number = pdf.new_obj();
                        pdf.font_objects.insert(font, number);
                        number
                    }
                };
                Some(number.to_string())
            }
        } else if self.scan_keyword(b"fontsize") {
            let font = self.scan_font_ident();
            let size = self.eqtb.font(font).size;
            Some(format!("{}pt", print_scaled(size)))
        } else if self.scan_keyword(b"pageref") {
            let page = self.scan_int();
            if page <= 0 {
                self.diag(DiagnosticKind::PdfBackend {
                    primitive: "pdffeedback",
                    message: "invalid page number".to_string(),
                });
                Some("0".to_string())
            } else {
                let pdf = self.eqtb.pdf_mut();
                let number = match pdf.page_objects.get(&page) {
                    Some(&number) => number,
                    None => {
                        let number = pdf.new_obj();
                        pdf.page_objects.insert(page, number);
                        number
                    }
                };
                Some(number.to_string())
            }
        } else if self.scan_keyword(b"colorstackinit") {
            self.pdf_colorstack_init();
            return;
        } else if self.scan_keyword(b"version") {
            Some("140".to_string())
        } else if self.scan_keyword(b"revision") {
            Some("0".to_string())
        } else {
            None
        };
        if let Some(text) = text {
            self.push_string(&text, span);
        }
    }

    /// A private integer parameter behind `\pdfvariable <name>`: the
    /// expansion yields this control sequence, so a macro defined with
    /// `\edef\pdfcompresslevel{\pdfvariable compresslevel}` can still be
    /// assigned to (`luatex: variable_cmd`).
    fn pdf_variable_alias(&mut self, name: &[u8], parameter: IntPar) -> Cs {
        let cs = self.lexer.interner_mut().intern_multi(name);
        self.eqtb.set(cs, Meaning::IntPar(parameter), true);
        cs
    }

    fn pdf_variable_dimen_alias(&mut self, name: &[u8], parameter: DimenPar) -> Cs {
        let cs = self.lexer.interner_mut().intern_multi(name);
        self.eqtb.set(cs, Meaning::DimenPar(parameter), true);
        cs
    }

    fn pdf_variable_toks_alias(&mut self, name: &[u8], parameter: ToksPar) -> Cs {
        let cs = self.lexer.interner_mut().intern_multi(name);
        self.eqtb.set(cs, Meaning::ToksPar(parameter), true);
        cs
    }

    /// `\directlua` (luatex: `lua_code`): a convert, so it expands -- inside
    /// an `\edef` its output is part of the body -- and the chunk's
    /// `tex.print` output is read back as input.
    fn directlua(&mut self) {
        self.scan_lua_state();
        let tokens = self.scan_tokens(true);
        let code = crate::print::tokens_to_lua_string(
            self.lexer(),
            self.eqtb(),
            &tokens,
            self.partoken(),
        );
        if self.scan_trace.is_some() {
            eprintln!("LUA RUN {:?}", String::from_utf8_lossy(code.as_bytes()));
        }
        self.run_lua_code(code.as_bytes());
    }

    /// Run a Lua chunk (or registered function) and put its reports back
    /// into the engine, the shared tail of `\directlua` and callbacks.
    pub(crate) fn run_lua_code(&mut self, code: &[u8]) {
        self.run_lua(|lua, scan| lua.run_with_scan(code, scan));
    }

    /// Invoke a registered Lua function or bytecode entry by number.
    pub(crate) fn run_lua_function(&mut self, id: i32, bytecode: bool) {
        self.run_lua(|lua, scan| lua.run_function_with_scan(id, bytecode, scan));
    }

    fn run_lua<F>(&mut self, call: F)
    where
        F: FnOnce(
            &dyn LuaSource,
            &mut dyn FnMut(&LuaScanRequest) -> Result<LuaScanValue, String>,
        ) -> Result<LuaOutput, String>,
    {
        let Some(lua) = self.lua.clone() else {
            self.diag(DiagnosticKind::LuaUnavailable);
            return;
        };
        let input = LuaInput {
            toks: self.lua_toks_snapshot(),
            reads: Vec::new(),
        };
        let snapshot = self.lua_host_snapshot();
        lua.prime(&input);
        lua.prime_host(snapshot);
        let result = {
            let mut scan = |request: &LuaScanRequest| self.lua_scan(request);
            call(lua.as_ref(), &mut scan)
        };
        let changes = result.as_ref().ok().map(|_| lua.take_host_changes());
        match result {
            Ok(output) => {
                if let Some(changes) = changes {
                    self.apply_lua_host_changes(changes);
                }
                for (prefix, name) in &output.primitives {
                    self.enable_primitive(prefix, name);
                }
                for written in &output.node_writes {
                    let crate::interp::LuaWrittenNode::Glyph { font, ch } = *written;
                    let dimensions = match self.eqtb.font(font).metrics.as_ref() {
                        Some(crate::eqtb::FontMetrics::OpenType(otf)) => {
                            char::from_u32(ch)
                                .and_then(|character| otf.glyph(character))
                                .and_then(|glyph| otf.glyph_info(glyph))
                                .map_or(prelum_box::Dimensions::new(0, 0, 0), |info| {
                                    prelum_box::Dimensions::new(
                                        info.width,
                                        info.height,
                                        info.depth,
                                    )
                                })
                        }
                        Some(crate::eqtb::FontMetrics::Tfm(tfm)) => u16::try_from(ch)
                            .ok()
                            .and_then(|code| tfm.char_info(code))
                            .map_or(prelum_box::Dimensions::new(0, 0, 0), |info| {
                                prelum_box::Dimensions::new(
                                    info.width,
                                    info.height,
                                    info.depth,
                                )
                            }),
                        None => prelum_box::Dimensions::new(0, 0, 0),
                    };
                    self.lua_writes.push(Node::glyph(font, ch, dimensions));
                }
                self.move_lua_boxes(&output.boxes);
                for (name, value) in &output.reads {
                    match value {
                        Some(value) => self.trace_line(&format!("LUA READ {name}={value}")),
                        None => self.trace_line(&format!("LUA READ {name}")),
                    }
                }
                for (register, text) in output.toks.iter().rev() {
                    let line = format!("\\toks{register}={{{text}}}");
                    self.push_source(Box::new(BytesSource::new("<lua toks>", line.into_bytes())));
                }
                for chunk in output.chunks.iter() {
                    if chunk.destination != ChunkDestination::Transcript {
                        continue;
                    }
                    if self.scan_trace.is_some() {
                        eprintln!(
                            "LUA SAID [log] {:?}",
                            String::from_utf8_lossy(&chunk.text)
                        );
                    }
                    self.trace_log
                        .push_str(&String::from_utf8_lossy(&chunk.text));
                }
                for chunk in output.chunks.iter().rev() {
                    if chunk.destination != ChunkDestination::Input {
                        continue;
                    }
                    if self.scan_trace.is_some() {
                        eprintln!(
                            "LUA SAID [{}] {:?}",
                            if chunk.other { "write" } else { "print" },
                            String::from_utf8_lossy(&chunk.text)
                        );
                    }
                    if let Some(catcode) = chunk.catcode {
                        self.push_lua_cprint(&chunk.text, catcode);
                    } else if let Some(table) = chunk.catcode_table {
                        self.push_lua_table_text(&chunk.text, table);
                    } else if chunk.other {
                        self.push_lua_text(&chunk.text);
                    } else if !chunk.text.is_empty() {
                        self.push_source(Box::new(BytesSource::new(
                            "<lua>",
                            chunk.text.clone(),
                        )));
                    }
                }
            }
            Err(message) => self.diag(DiagnosticKind::LuaError { message }),
        }
    }

    /// Answer one `token.scan_*` request while the interpreter is suspended.
    fn lua_scan(&mut self, request: &LuaScanRequest) -> Result<LuaScanValue, String> {
        match request {
            LuaScanRequest::Int => Ok(LuaScanValue::Int(i64::from(self.scan_int()))),
            LuaScanRequest::Keyword {
                text,
                case_sensitive,
            } => {
                let matched = if *case_sensitive {
                    self.scan_keyword_exact(text.as_bytes())
                } else {
                    self.scan_keyword(text.as_bytes())
                };
                Ok(LuaScanValue::Bool(matched))
            }
            LuaScanRequest::String => Ok(self.lua_scan_string()),
            LuaScanRequest::Argument { expand } => Ok(self.lua_scan_argument(*expand)),
            LuaScanRequest::Word => Ok(self.lua_scan_word()),
            LuaScanRequest::Next => Ok(match self.next_spanned() {
                Some((token, _)) => self.lua_scanned_token(token),
                None => LuaScanValue::Nil,
            }),
            LuaScanRequest::Token => Ok(match self.next_expanded_spanned() {
                Some((token, _)) => self.lua_scanned_token(token),
                None => LuaScanValue::Nil,
            }),
            LuaScanRequest::Insert(batches) => {
                for batch in batches {
                    let tokens: Vec<Spanned> = batch
                        .iter()
                        .map(|token| (self.lua_push_token(token), SourceSpan::SYNTHETIC))
                        .collect();
                    self.push_back_all(tokens);
                }
                Ok(LuaScanValue::Nil)
            }
            LuaScanRequest::CsName => Ok(match self.next_spanned() {
                Some((Token::Cs(cs), _)) => {
                    let name = String::from_utf8_lossy(self.lexer.interner().name(cs))
                        .into_owned();
                    LuaScanValue::String(name.into_bytes())
                }
                Some((token, span)) => {
                    self.push_back((token, span));
                    LuaScanValue::Nil
                }
                None => LuaScanValue::Nil,
            }),
        }
    }

    fn lua_push_token(&mut self, token: &LuaPushToken) -> Token {
        match token {
            LuaPushToken::Char { ch, cat } => Token::Char(
                *ch,
                Catcode::from_u8(*cat).unwrap_or(Catcode::Other),
            ),
            LuaPushToken::CharGiven(ch) => {
                let name = format!(" prelum lua char {:x}", u32::from(*ch));
                let cs = self.lexer.interner_mut().intern_multi(name.as_bytes());
                self.eqtb.set(cs, Meaning::Char(*ch), true);
                Token::Cs(cs)
            }
            LuaPushToken::Cs { name, active } => {
                let cs = if *active {
                    let ch = name.chars().next().unwrap_or('\0');
                    self.lexer.interner_mut().intern_active(u32::from(ch))
                } else {
                    self.lexer.interner_mut().intern(name.as_bytes())
                };
                Token::Cs(cs)
            }
            LuaPushToken::Param(n) => Token::Param(*n),
            LuaPushToken::DontExpand => Token::DontExpand,
        }
    }

    fn lua_scanned_token(&self, token: Token) -> LuaScanValue {
        match token {
            Token::Char(ch, cat) => LuaScanValue::Token(LuaScannedToken::Char {
                ch,
                cat: cat.as_u8(),
            }),
            Token::Cs(cs) => {
                let name = String::from_utf8_lossy(self.lexer.interner().name(cs))
                    .into_owned();
                LuaScanValue::Token(LuaScannedToken::Cs {
                    name,
                    meaning: self.eqtb.get(cs),
                })
            }
            Token::Param(n) => LuaScanValue::Token(LuaScannedToken::Param(n)),
            Token::DontExpand => LuaScanValue::Token(LuaScannedToken::DontExpand),
        }
    }

    /// `token.scan_keyword` with the case-sensitive variant.
    fn scan_keyword_exact(&mut self, kw: &[u8]) -> bool {
        let mut read: Vec<Spanned> = Vec::with_capacity(kw.len());
        for k in kw {
            let mut next = self.next_expanded_spanned();
            while read.is_empty() {
                match next {
                    Some((Token::Char(' ', _), _)) => next = self.next_expanded_spanned(),
                    _ => break,
                }
            }
            let Some((t, sp)) = next else {
                break;
            };
            match t {
                Token::Char(c, _) if c == char::from(*k) => read.push((t, sp)),
                _ => {
                    self.push_back((t, sp));
                    break;
                }
            }
        }
        if read.len() == kw.len() {
            return true;
        }
        self.push_back_all(read);
        false
    }

    fn lua_scan_string(&mut self) -> LuaScanValue {
        let first = loop {
            match self.next_expanded_nonspace() {
                Some((Token::Cs(cs), _)) if self.eqtb.get(cs) == Meaning::Relax => continue,
                other => break other,
            }
        };
        let Some((token, span)) = first else {
            return LuaScanValue::Nil;
        };
        match token {
            Token::Char(_, Catcode::BeginGroup) => {
                self.push_back((token, span));
                let tokens = self.scan_tokens(true);
                let text = crate::print::tokens_to_string(&self.lexer, &self.eqtb, &tokens);
                LuaScanValue::String(text.into_bytes())
            }
            Token::Cs(cs) => match self.eqtb.get(cs) {
                Meaning::Macro(id) => {
                    let body = self.eqtb.macro_(id).body.clone();
                    let text =
                        crate::print::tokens_to_string(&self.lexer, &self.eqtb, &body);
                    LuaScanValue::String(text.into_bytes())
                }
                _ => {
                    self.push_back((token, span));
                    LuaScanValue::Nil
                }
            },
            Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                let mut text = String::new();
                text.push(ch);
                while let Some((next, next_span)) = self.next_expanded_spanned() {
                    match next {
                        Token::Char(c, Catcode::Letter | Catcode::Other) => text.push(c),
                        other => {
                            self.push_back((other, next_span));
                            break;
                        }
                    }
                }
                LuaScanValue::String(text.into_bytes())
            }
            other => {
                self.push_back((other, span));
                LuaScanValue::Nil
            }
        }
    }

    fn lua_scan_argument(&mut self, expand: bool) -> LuaScanValue {
        let first = loop {
            match self.next_spanned() {
                Some((token, span)) => {
                    if self.is_blank(&token) {
                        continue;
                    }
                    if let Token::Cs(cs) = token {
                        if self.eqtb.get(cs) == Meaning::Relax {
                            continue;
                        }
                    }
                    break Some((token, span));
                }
                None => break None,
            }
        };
        let Some((token, span)) = first else {
            return LuaScanValue::Nil;
        };
        match token {
            Token::Char(_, Catcode::BeginGroup) => {
                self.push_back((token, span));
                let tokens = self.scan_tokens(expand);
                let text = crate::print::tokens_to_string(&self.lexer, &self.eqtb, &tokens);
                LuaScanValue::String(text.into_bytes())
            }
            Token::Cs(cs) if matches!(self.eqtb.get(cs), Meaning::Macro(_)) => {
                self.push_back((Token::Char('}', Catcode::EndGroup), span));
                if expand || !self.expand_one(cs) {
                    self.push_back((token, span));
                }
                self.push_back((Token::Char('{', Catcode::BeginGroup), span));
                let tokens = self.scan_tokens(expand);
                let text = crate::print::tokens_to_string(&self.lexer, &self.eqtb, &tokens);
                LuaScanValue::String(text.into_bytes())
            }
            Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                let mut text = String::new();
                text.push(ch);
                while let Some((next, next_span)) = self.next_expanded_spanned() {
                    match next {
                        Token::Char(c, Catcode::Letter | Catcode::Other) => text.push(c),
                        other => {
                            self.push_back((other, next_span));
                            break;
                        }
                    }
                }
                LuaScanValue::String(text.into_bytes())
            }
            other => {
                self.push_back((other, span));
                LuaScanValue::Nil
            }
        }
    }

    fn lua_scan_word(&mut self) -> LuaScanValue {
        let first = loop {
            match self.next_expanded_nonspace() {
                Some((Token::Cs(cs), _)) if self.eqtb.get(cs) == Meaning::Relax => continue,
                other => break other,
            }
        };
        let Some((token, span)) = first else {
            return LuaScanValue::Nil;
        };
        match token {
            Token::Char(ch, Catcode::Letter | Catcode::Other) => {
                let mut text = String::new();
                text.push(ch);
                while let Some((next, next_span)) = self.next_expanded_spanned() {
                    match next {
                        Token::Char(c, Catcode::Letter | Catcode::Other) => text.push(c),
                        other => {
                            self.push_back((other, next_span));
                            break;
                        }
                    }
                }
                LuaScanValue::String(text.into_bytes())
            }
            other => {
                self.push_back((other, span));
                LuaScanValue::Nil
            }
        }
    }

    /// The optional state a LuaTeX command takes before its chunk
    /// (luatex: `scan_lua_state`): `\directlua0 {...}` runs in state 0,
    /// `\directlua name {shared} {...}` in a named one, and a chunk that
    /// begins with a brace uses the default.  The state itself is not
    /// modelled -- this engine has one Lua -- but the number is part of the
    /// syntax and has to be read, or `\directlua0 {x}` runs the chunk `0`.
    pub fn scan_lua_state(&mut self) {
        loop {
            let Some((token, span)) = self.next_expanded_nonspace() else {
                return;
            };
            if let Token::Cs(cs) = token {
                if self.eqtb.get(cs) == Meaning::Relax {
                    continue;
                }
            }
            self.push_back((token, span));
            if matches!(token, Token::Char(_, Catcode::BeginGroup)) {
                return;
            }
            if self.scan_keyword(b"name") {
                let _ = self.scan_tokens(true);
            } else {
                let _ = self.scan_int();
            }
            return;
        }
    }

    /// `tex.cprint`: every character of the text gets the catcode it named.
    fn push_lua_cprint(&mut self, text: &[u8], catcode: u8) {
        let cat = Catcode::from_u8(catcode).unwrap_or(Catcode::Other);
        let mut tokens = Vec::new();
        match std::str::from_utf8(text) {
            Ok(text) => {
                for ch in text.chars() {
                    tokens.push((Token::Char(ch, cat), SourceSpan::SYNTHETIC));
                }
            }
            Err(_) => {
                for &byte in text {
                    tokens.push((Token::Char(char::from(byte), cat), SourceSpan::SYNTHETIC));
                }
            }
        }
        self.push_back_all(tokens);
    }

    /// Read back a chunk written with a positive catcode-table selector
    /// (`tex.print(table, ...)`): the text is tokenized under that table,
    /// not the active one.
    fn push_lua_table_text(&mut self, text: &[u8], table: u16) {
        let Some(catcodes) = self.lexer.catcodes_of(table).cloned() else {
            self.push_lua_text(text);
            return;
        };
        let chars: Vec<char> = match std::str::from_utf8(text) {
            Ok(text) => text.chars().collect(),
            Err(_) => text.iter().map(|&byte| char::from(byte)).collect(),
        };
        let span = SourceSpan::SYNTHETIC;
        let mut tokens = Vec::with_capacity(chars.len());
        let mut at = 0usize;
        let mut skip_after_control_word = false;
        while at < chars.len() {
            let ch = chars[at];
            at += 1;
            let cat = catcodes.get(u32::from(ch));
            if skip_after_control_word {
                if cat == Catcode::Space || ch == '\n' || ch == '\r' {
                    continue;
                }
                skip_after_control_word = false;
            }
            match cat {
                Catcode::Ignored => {}
                Catcode::Comment => {
                    while at < chars.len() && chars[at] != '\n' && chars[at] != '\r' {
                        at += 1;
                    }
                    if at < chars.len() {
                        at += 1;
                        if chars[at - 1] == '\r' && at < chars.len() && chars[at] == '\n' {
                            at += 1;
                        }
                    }
                }
                Catcode::Escape => {
                    let Some(&next) = chars.get(at) else {
                        break;
                    };
                    at += 1;
                    if catcodes.get(u32::from(next)) == Catcode::Letter {
                        let mut name = String::new();
                        name.push(next);
                        while let Some(&letter) = chars.get(at) {
                            if catcodes.get(u32::from(letter)) == Catcode::Letter {
                                name.push(letter);
                                at += 1;
                            } else {
                                break;
                            }
                        }
                        let cs = self.lexer.interner_mut().intern_multi(name.as_bytes());
                        tokens.push((Token::Cs(cs), span));
                        skip_after_control_word = true;
                    } else {
                        let mut name = String::new();
                        name.push(next);
                        let cs = self.lexer.interner_mut().intern_multi(name.as_bytes());
                        tokens.push((Token::Cs(cs), span));
                    }
                }
                Catcode::Space => tokens.push((Token::Char(' ', Catcode::Space), span)),
                _ => tokens.push((Token::Char(ch, cat), span)),
            }
        }
        self.push_back_all(tokens);
    }

    /// Read back what a chunk wrote.
    ///
    /// The characters arrive as tokens, not as a file: LuaTeX turns the
    /// string into other characters and spaces (`luacstring`), which is why
    /// `\edef\y{\directlua{tex.write("v0.33")}}` is `\ifx`-equal to the
    /// same text written as other characters, and why a chunk that writes
    /// nothing leaves no space behind.  A line ending is a space.
    fn push_lua_text(&mut self, text: &[u8]) {
        let mut tokens = Vec::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            let byte = text[at];
            at += 1;
            let token = match byte {
                b'\r' => {
                    if text.get(at) == Some(&b'\n') {
                        at += 1;
                    }
                    Token::Char(' ', Catcode::Space)
                }
                b'\n' | b' ' => Token::Char(' ', Catcode::Space),
                _ => Token::Char(char::from(byte), Catcode::Other),
            };
            tokens.push((token, SourceSpan::SYNTHETIC));
        }
        self.push_back_all(tokens);
    }

    /// `tex.enableprimitives(name, list)`: LuaTeX defines
    /// `\<name><primitive>` for every one it has, and silently skips the
    /// rest (`prim_lookup` returning `undefined_primitive`, `ltexlib.c:2770`).
    fn enable_primitive(&mut self, prefix: &str, name: &str) {
        let Some(primitive) = Primitive::from_name(name.as_bytes()) else {
            return;
        };
        let full = format!("{prefix}{name}");
        self.define_primitive(full.as_bytes(), primitive);
    }

    /// Apply the box moves a chunk asked for, in the order it asked.
    ///
    /// The handles are the chunk's own, so they only mean something here:
    /// the store is kept across chunks because pgf copies a box in one
    /// `\directlua` and puts it back in a later one.
    fn move_lua_boxes(&mut self, moves: &[crate::BoxMove]) {
        for moved in moves {
            match *moved {
                crate::BoxMove::Read { register, handle } => {
                    let slot = handle as usize;
                    if self.lua_boxes.len() <= slot {
                        self.lua_boxes.resize(slot + 1, None);
                    }
                    self.lua_boxes[slot] = self.eqtb.box_register(register).cloned();
                }
                crate::BoxMove::Copy { from, to } => {
                    let source = self
                        .lua_boxes
                        .get(from as usize)
                        .cloned()
                        .flatten();
                    let slot = to as usize;
                    if self.lua_boxes.len() <= slot {
                        self.lua_boxes.resize(slot + 1, None);
                    }
                    self.lua_boxes[slot] = source;
                }
                crate::BoxMove::Write { register, handle } => {
                    let value = self
                        .lua_boxes
                        .get(handle as usize)
                        .cloned()
                        .flatten();
                    self.eqtb.set_box_register(register, value, false);
                }
                crate::BoxMove::Clear { register } => {
                    self.eqtb.set_box_register(register, None, false);
                }
            }
        }
    }

    /// `\luaescapestring` (luatex: `lua_escape_string_code`): the general
    /// text as characters, with the ones Lua reads specially inside a
    /// string literal escaped by a backslash.  The result is pushed back as
    /// other characters and spaces, which is what TeX reads again:
    /// `\luaescapestring{a"b}` is the five tokens `a`, `\`, `"`, `b` and
    /// nothing else.
    fn lua_escape_string(&mut self) {
        let tokens = self.scan_tokens(true);
        let mut text = Vec::new();
        for (token, _) in &tokens {
            match token {
                Token::Char(c, _) => {
                    let mut buf = [0u8; 4];
                    for &byte in c.encode_utf8(&mut buf).as_bytes() {
                        escape_lua(&mut text, byte);
                    }
                }
                // A control sequence is its backslash and its name, and the
                // backslash is escaped like any other.
                Token::Cs(cs) => {
                    escape_lua(&mut text, b'\\');
                    let name = self.lexer.interner().name(*cs).to_vec();
                    for byte in name {
                        escape_lua(&mut text, byte);
                    }
                }
                _ => {}
            }
        }
        let decoded: Vec<Spanned> = text
            .into_iter()
            .map(|byte| {
                let catcode = if byte == b' ' {
                    Catcode::Space
                } else {
                    Catcode::Other
                };
                (Token::Char(char::from(byte), catcode), SourceSpan::SYNTHETIC)
            })
            .collect();
        self.push_back_all(decoded);
    }

    /// Print the last control sequences expanded, oldest first, when a
    /// runaway stops the run.
    fn report_runaway(&self) {
        let Some((recent, next)) = &self.trace else {
            return;
        };
        let mut names: Vec<String> = Vec::with_capacity(recent.len());
        let (a, b) = recent.split_at(*next.min(&recent.len()));
        for cs in b.iter().chain(a.iter()) {
            names.push(String::from_utf8_lossy(self.lexer.interner().name(*cs)).into_owned());
        }
        eprintln!("RUNAWAY {}", names.join(" "));
        if let Some(&cs) = recent.first() {
            match self.eqtb.get(cs) {
                Meaning::Macro(id) => {
                    let mut text = String::new();
                    for (token, _) in self.eqtb.macro_(id).body.iter() {
                        match token {
                            Token::Cs(c) => {
                                text.push('\\');
                                text.push_str(&String::from_utf8_lossy(
                                    self.lexer.interner().name(*c),
                                ));
                                text.push(' ');
                            }
                            Token::Char(ch, _) => text.push(*ch),
                            other => text.push_str(&format!("{other:?}")),
                        }
                    }
                    eprintln!("RUNAWAY BODY {text}");
                }
                other => eprintln!("RUNAWAY MEANING {other:?}"),
            }
        }
    }

    /// Whether `expand_one` would act on this control sequence
    /// (tex.web:7494, `cur_cmd>max_command`).  This is the test that
    /// decides whether a `\noexpand` marker has to turn a token into the
    /// special `\relax`, so it has to name the same primitives `expand_one`
    /// does -- an undefined control sequence included, which is why
    /// `\ifx\noexpand\a\a` is false in TeX.
    fn would_expand(&self, cs: Cs) -> bool {
        match self.eqtb.get(cs) {
            Meaning::Undefined | Meaning::Macro(_) => true,
            Meaning::LuaCall { expandable: true, .. } => true,
            // Everything else is a meaning a scanner reads as it is: a
            // register, a font, a character a `\let` copied, `\relax`.
            Meaning::Primitive(
                Primitive::Expandafter
                | Primitive::Noexpand
                | Primitive::Csname
                | Primitive::The
                | Primitive::Unexpanded
                | Primitive::Expanded
                | Primitive::Detokenize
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
                | Primitive::Luaescapestring
                | Primitive::Luatexrevision
                | Primitive::Luatexbanner
                | Primitive::Formatname
                | Primitive::Number
                | Primitive::String
                | Primitive::MathStyle
                | Primitive::FontId
                | Primitive::Insertht
                | Primitive::Pdfinsertht
                | Primitive::Scantextokens
                | Primitive::Begincsname
                | Primitive::Csstring
                | Primitive::Meaning
                | Primitive::Romannumeral
                | Primitive::Jobname
                | Primitive::Fontname
                | Primitive::EtexVersion
                | Primitive::EtexRevision
                | Primitive::Pdftexrevision
                | Primitive::Pdftexbanner
                | Primitive::Pdffontname
                | Primitive::Pdffontobjnum
                | Primitive::Pdfpageref
                | Primitive::Pdfxformname
                | Primitive::Pdfximagebbox
                | Primitive::Pdfcolorstackinit
                | Primitive::Pdffontsize
                | Primitive::XeTeXrevision
                | Primitive::XeTeXvariationName
                | Primitive::XeTeXfeatureName
                | Primitive::XeTeXselectorName
                | Primitive::XeTeXglyphName
                | Primitive::Uchar
                | Primitive::Ucharcat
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
                | Primitive::Iftrue
                | Primitive::Iffalse
                | Primitive::Ifcondition
                | Primitive::Or
                | Primitive::Else
                | Primitive::Fi,
            ) => true,
            _ => false,
        }
    }

    /// The next token with its span.
    ///
    /// A raw read does not take the `\noexpand` flag: TeX puts a marker in
    /// the input and only the reader that expands tokens acts on it, so a
    /// scanner that reads in between (the operand of `\ifx`, the text of a
    /// definition) leaves it for the expansion loop that follows.
    pub fn next_spanned(&mut self) -> Option<Spanned> {
        self.next_raw().map(|(token, span, _)| (token, span))
    }

    /// One read, saying whether a `\noexpand` marker protected the token.
    ///
    /// tex.web:7486: the marker is not a token of the document.  It makes the
    /// next one come out as it is, and the reader that would have expanded it
    /// must not: `\edef\x{\noexpand\a}` stores `\a`, not its body.
    fn fetch_raw_with_eof(&mut self) -> (Option<(Token, SourceSpan)>, bool) {
        loop {
            let next = self.lexer.next_token();
            let closed = self.capture_file_events();
            self.sync_context_meta();
            if matches!(next, Some(Token::Cs(cs)) if cs == self.eof_sentinel) {
                let every_eof = self.eqtb.toks_par(ToksPar::EveryEof).to_vec();
                if let Some(frame) = self.file_frames.last_mut() {
                    if !frame.eof_seen && !every_eof.is_empty() {
                        frame.eof_seen = true;
                        self.push_tokens_as(every_eof, TokenListKind::EveryEof);
                        continue;
                    }
                }
                continue;
            }
            let span = self.lexer.span();
            return (next.map(|token| (token, span)), closed);
        }
    }

    fn next_raw(&mut self) -> Option<(Token, SourceSpan, bool)> {
        self.sync_catcode_table();
        let (mut next, closed) = self.fetch_raw_with_eof();
        if closed && matches!(self.scanner, ScanStatus::Defining) {
            let span = next.as_ref().map(|(_, s)| *s).unwrap_or_else(|| self.lexer.span());
            if let Some(token) = next.take() {
                self.push_deferred(token);
            }
            let name = self.warning_name();
            let runaway = self.runaway_text(&self.runaway_definition);
            let brace = Token::Char('}', Catcode::EndGroup);
            let inserted = crate::print::show_token(&self.lexer, &self.eqtb, brace);
            let mut context = vec![ContextEntry {
                description: String::from("<inserted text> "),
                before: String::new(),
                after: inserted,
                bottom: false,
                top: true,
            }];
            if let Some(outer) = self.closed_outer_context.take() {
                context.extend(outer.into_iter().map(|mut entry| {
                    entry.top = false;
                    entry
                }));
            }
            self.push_tokens_as(vec![(brace, span)], TokenListKind::Inserted);
            let seq = self.bump_seq();
            self.diags.push(Diagnostic {
                kind: DiagnosticKind::FileEndedScanningDefinition { name, runaway },
                span,
                context: Some(context),
                seq,
            });
            return self.next_raw();
        }
        if closed && matches!(self.scanner, ScanStatus::Skipping) {
            let span = next.as_ref().map(|(_, s)| *s).unwrap_or_else(|| self.lexer.span());
            if let Some(token) = next.take() {
                self.push_deferred(token);
            }
            let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
            let (kind, unless) = self.cond_kind.last().copied().unwrap_or((Primitive::If, false));
            let name = String::from_utf8_lossy(kind.name());
            let label = if unless {
                format!("{esc}unless{esc}{name}")
            } else {
                format!("{esc}{name}")
            };
            let fi = self.lexer.interner_mut().intern_multi(b"fi");
            let fi_token = Token::Cs(fi);
            let inserted = crate::print::show_token(&self.lexer, &self.eqtb, fi_token);
            let mut context = vec![ContextEntry {
                description: String::from("<inserted text> "),
                before: String::new(),
                after: inserted,
                bottom: false,
                top: true,
            }];
            if let Some(outer) = self.closed_outer_context.take() {
                context.extend(outer.into_iter().map(|mut entry| {
                    entry.top = false;
                    entry
                }));
            }
            self.push_tokens_as(vec![(fi_token, span)], TokenListKind::Inserted);
            let seq = self.bump_seq();
            self.diags.push(Diagnostic {
                kind: DiagnosticKind::IncompleteConditional {
                    name: label,
                    line: self.skip_line,
                },
                span,
                context: Some(context),
                seq,
            });
            return self.next_raw();
        }
        if closed && next.is_none() {
            return self.next_raw();
        }
        let (mut token, span) = next?;
        // A blank line (or the end of a line in new_line state) is the only
        // place the lexer emits its fixed `\par`; web2c lets `\partokenname`
        // change that token.  The emitted token's span covers the single
        // endline character, while a typed `\par` spans the whole name.
        if token == Token::Cs(self.lexer.par_cs())
            && span.len() <= 1
            && self.partoken != self.lexer.par_cs()
        {
            token = Token::Cs(self.partoken);
        }
        if let Some(trace) = &mut self.scan_trace {
            trace.push_back((token, span));
            if trace.len() > 120 {
                trace.pop_front();
            }
        }
        if token == Token::DontExpand {
            let saved_scanner = std::mem::replace(&mut self.scanner, ScanStatus::Normal);
            let (next, _) = self.fetch_raw_with_eof();
            self.scanner = saved_scanner;
            let (token, span) = next?;
            if self.align_intercept_token(&token) {
                return self.next_raw();
            }
            // `\noexpand` protects the token from expansion, but reading an
            // active character still turns it into the control sequence that
            // names it (tex.web:7395); the hook argument grabber keeps an
            // active space in a token list through `\exp_not:N`.
            let token = self.active_to_cs(token);
            return Some((token, span, true));
        }
        // `check_outer_validity` (tex.web:7149): an `\outer` macro may not
        // be read while a scanner is active, unless `\suppressoutererror`.
        if self.scanner != ScanStatus::Normal {
            if let Token::Cs(cs) = token {
                if let Meaning::Macro(id) = self.eqtb.get(cs) {
                    if self.eqtb.macro_(id).outer
                        && self.eqtb.int_par(IntPar::SuppressOuterError) == 0
                    {
                        let scanner = self.scanner;
                        // Back up the outer control sequence so it can be
                        // reread after the recovery token(s).
                        self.push_back((token, span));
                        if scanner <= ScanStatus::Skipping {
                            let kind = self.incomplete_conditional_kind();
                            self.diag_at(kind, span);
                            let fi = self.lexer.interner_mut().intern_multi(b"fi");
                            self.push_tokens_as(
                                vec![(Token::Cs(fi), SourceSpan::SYNTHETIC)],
                                TokenListKind::Inserted,
                            );
                        } else {
                            let mut recovery: Vec<Spanned> = Vec::new();
                            match scanner {
                                ScanStatus::Defining | ScanStatus::Absorbing => recovery
                                    .push((
                                        Token::Char('}', Catcode::EndGroup),
                                        SourceSpan::SYNTHETIC,
                                    )),
                                ScanStatus::Matching => {
                                    // TeX's recovery sets `long_state` to
                                    // `outer_call`: the inserted `\par` ends
                                    // the argument scan without a second error,
                                    // even for a `\long` macro (tex.web:7215,
                                    // 8085).
                                    self.long_state = LongState::OuterCall;
                                    recovery.push((
                                        Token::Cs(self.partoken()),
                                        SourceSpan::SYNTHETIC,
                                    ));
                                }
                                ScanStatus::Aligning => {
                                    let cr = self
                                        .lexer
                                        .interner_mut()
                                        .intern_multi(b"cr");
                                    recovery.push((
                                        Token::Cs(cr),
                                        SourceSpan::SYNTHETIC,
                                    ));
                                    recovery.push((
                                        Token::Char('}', Catcode::EndGroup),
                                        SourceSpan::SYNTHETIC,
                                    ));
                                    self.lexer.set_align_state(-1_000_000);
                                }
                                _ => {}
                            }
                            if !recovery.is_empty() {
                                self.push_tokens_as(recovery, TokenListKind::Inserted);
                            }
                            let what = match scanner {
                                ScanStatus::Defining => "definition",
                                ScanStatus::Matching => "use",
                                ScanStatus::Aligning => "preamble",
                                ScanStatus::Absorbing => "text",
                                _ => "text",
                            };
                            let name = self.warning_name();
                            self.diag_at(
                                DiagnosticKind::ForbiddenControlSequence { what, name },
                                span,
                            );
                        }
                        token = Token::Char(' ', Catcode::Space);
                    }
                }
            }
        }
        if self.align_intercept_token(&token) {
            return self.next_raw();
        }
        Some((token, span, false))
    }

    /// Follow `\catcodetable`: the value in the eqtb names the table in
    /// force, so an assignment -- or a group that restores one -- switches
    /// by being read (`assign_internal_value`, `maincontrol.c:3520`).
    fn sync_catcode_table(&mut self) {
        let wanted = self.eqtb.int_par(IntPar::Catcodetable);
        let Ok(wanted) = u16::try_from(wanted) else {
            return;
        };
        if wanted == self.lexer.catcode_table() {
            return;
        }
        if !self.lexer.switch_catcode_table(wanted) {
            // LuaTeX: "You can only switch to a \catcode table that is
            // initialized".  The value goes back to the table in force, so
            // the error is reported once and not on every token.
            self.diag(DiagnosticKind::InvalidCatcodeTable);
            let current = self.lexer.catcode_table();
            self.eqtb
                .set_int_par(IntPar::Catcodetable, i32::from(current), true);
        }
    }

    /// Put a token back, as back_input does (tex.web:3244).
    ///
    /// A brace is counted when it is read from a token list, so putting one
    /// back has to undo the count it will make again: otherwise an ampersand
    /// inside an alignment sees a state that is one brace off.
    pub fn push_back(&mut self, token: Spanned) {
        let state = self.lexer.align_state();
        match token.0 {
            Token::Char(_, Catcode::BeginGroup) => self.lexer.set_align_state(state - 1),
            Token::Char(_, Catcode::EndGroup) => self.lexer.set_align_state(state + 1),
            _ => {}
        }
        self.push_single_token_level(
            token,
            TokensMeta::list(TokenListKind::BackedUp),
            false,
        );
    }

    fn push_deferred(&mut self, token: Spanned) {
        self.push_single_token_level(
            token,
            TokensMeta::list(TokenListKind::Deferred),
            false,
        );
    }

    /// Push several tokens back, in the order given.
    ///
    /// `push_back` pushes one list per call, so calling it in a loop would
    /// reverse the tokens; this keeps them in one list.
    pub fn push_back_all(&mut self, tokens: Vec<Spanned>) {
        if !tokens.is_empty() {
            self.push_tokens_as(tokens, TokenListKind::Inserted);
        }
    }

    pub(crate) fn push_align_hook(&mut self, v: Vec<Token>) {
        self.align_hooks.push(AlignScanHook {
            v,
            end: AlignScanEnd::Tab,
        });
    }

    pub(crate) fn update_align_hook(&mut self, v: Vec<Token>) {
        if let Some(hook) = self.align_hooks.last_mut() {
            hook.v = v;
        }
    }

    pub(crate) fn pop_align_hook(&mut self) {
        self.align_hooks.pop();
    }

    pub(crate) fn align_hook_end(&self) -> Option<AlignScanEnd> {
        self.align_hooks.last().map(|hook| hook.end)
    }

    /// `@<If an alignment entry has just ended...@>` (`tex.web:7264`): a
    /// tab mark, `\span` or `\cr` read at `align_state=0` consumes the
    /// token and puts the current column's `v` template in front of the
    /// rest of the input.
    fn align_intercept_token(&mut self, token: &Token) -> bool {
        if self.align_hooks.is_empty() || self.lexer.align_state() != 0 {
            return false;
        }
        let resolved = match token {
            Token::Cs(cs) => match self.eqtb.get(*cs) {
                Meaning::CharToken { ch, cat } => Token::Char(ch, cat),
                _ => *token,
            },
            other => *other,
        };
        let end = match resolved {
            Token::Char(_, Catcode::AlignTab) => AlignScanEnd::Tab,
            Token::Cs(cs) => match self.eqtb.get(cs) {
                Meaning::Primitive(Primitive::Cr | Primitive::Crcr) => AlignScanEnd::Cr,
                Meaning::Primitive(Primitive::Span) => AlignScanEnd::Span,
                Meaning::Primitive(Primitive::Aligntab) => AlignScanEnd::Tab,
                _ => return false,
            },
            _ => return false,
        };
        let tokens = {
            let hook = self.align_hooks.last_mut().expect("non-empty checked");
            hook.end = end;
            hook.v.clone()
        };
        self.lexer.set_align_state(1_000_000);
        let spanned: Vec<Spanned> = tokens
            .into_iter()
            .map(|token| (token, SourceSpan::SYNTHETIC))
            .collect();
        self.push_tokens_as(spanned, TokenListKind::Template);
        true
    }

    /// A control sequence, or `\inaccessible` in its place (`get_r_token`,
    /// tex.web:22789).
    ///
    /// A token that is not a control sequence does not stop the definition:
    /// TeX puts a character token back, substitutes the frozen
    /// `\inaccessible`, and reads on, so `\def A{...}` defines the frozen
    /// name and then the caller sees `A` again.  The inserted name is not
    /// frozen here -- the port has no frozen table -- which only shows if a
    /// document defines `\inaccessible` itself.
    pub fn scan_cs(&mut self) -> Option<Cs> {
        let (token, span) = self.next_r_token()?;
        match token {
            Token::Cs(cs) => Some(cs),
            _ => {
                self.diag_at(DiagnosticKind::NotACommand, span);
                self.push_back((token, span));
                Some(self.lexer.interner_mut().intern_multi(b"inaccessible"))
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

    pub fn set_protected(&mut self, on: bool) {
        self.protected = on;
    }

    /// Consume a pending `\protected` prefix.
    pub fn take_protected(&mut self) -> bool {
        std::mem::take(&mut self.protected)
    }

    pub fn begin_group(&mut self) {
        self.eqtb.begin_group();
        self.after_marks.push(self.after_tokens.len());
    }

    /// Close a group, returning the restorations the caller must apply (the
    /// catcode table and the endline character live in the tokenizer).
    ///
    /// The tokens saved by `\aftergroup` for this group go back into the
    /// input here, in the order they were saved (`end_group`,
    /// tex.web:2789), so the main loop reads them next.
    pub fn end_group(&mut self) -> Option<Vec<Undo>> {
        self.end_group_with_restores().map(|(undos, _)| undos)
    }

    /// `end_group` with the restorations `\tracingrestores` asks about.
    pub fn end_group_with_restores(
        &mut self,
    ) -> Option<(Vec<Undo>, Vec<crate::eqtb::RestoreEvent>)> {
        let (undos, events) = self.eqtb.end_group_with_restores()?;
        if let Some(mark) = self.after_marks.pop() {
            let tokens = self.after_tokens.split_off(mark);
            if !tokens.is_empty() {
                self.push_tokens_as(tokens, TokenListKind::BackedUp);
            }
        }
        Some((undos, events))
    }

    /// `\aftergroup` (`tex.web:23491`): save one token, read unexpanded, to be
    /// put back when the group that is open ends.  At the outermost level
    /// `save_for_after` does nothing (tex.web:2871), so the token is dropped.
    pub fn after_group(&mut self) {
        let Some(token) = self.next_token() else {
            return;
        };
        let span = self.lexer.span();
        if self.after_marks.is_empty() {
            return;
        }
        self.after_tokens.push((token, span));
    }

    /// Consume a pending `\global`, and say whether the assignment it
    /// prefixes is global.  `\globaldefs` overrides the prefix both ways
    /// (tex.web:23200): positive makes every assignment global, negative
    /// makes even `\global` local.
    pub fn take_global(&mut self) -> bool {
        let global = std::mem::take(&mut self.global);
        match self.eqtb.int_par(IntPar::GlobalDefs) {
            defs if defs > 0 => true,
            defs if defs < 0 => false,
            _ => global,
        }
    }

    // ------------------------------------------------------------
    // Expansion
    // ------------------------------------------------------------

    /// Perform a macro call from outside the expansion loop.
    ///
    /// `\noexpand` can hand a macro token to the main loop, where TeX's
    /// `main_control` performs it too: the marker only stops the *expansion*
    /// of a scan, not the execution of a command.
    pub fn call_macro(&mut self, id: MacroId) {
        self.call(id, None);
    }

    /// What `\tracingmacros` wrote since the last call.
    pub fn take_trace(&mut self) -> String {
        std::mem::take(&mut self.trace_log)
    }

    /// Tell the trace printer whether the innermost formula is a display.
    /// TeX's `mode` is positive in displayed math and negative in inline
    /// math, and `print_mode` names the two differently.
    pub fn set_display_math(&mut self, display: bool) {
        self.display_math = display;
    }

    /// The direction before the most recent display.
    #[must_use]
    pub fn predisplay_direction(&self) -> i32 {
        self.predisplay_direction
    }

    /// Record the direction before a display.
    pub fn set_predisplay_direction(&mut self, direction: i32) {
        self.predisplay_direction = direction;
    }

    /// The `MODE: ` prefix `show_cur_cmd_chr` prints, empty when the mode
    /// has not changed since the last trace line (tex.web:6423).
    pub fn trace_prefix(&mut self) -> String {
        if self.no_mode {
            // `print_mode(0)` is `no mode` (tex.web:4258).
            let key = (Mode::Vertical, false, true);
            if self.shown_mode == Some(key) {
                return String::new();
            }
            self.shown_mode = Some(key);
            return String::from("no mode: ");
        }
        let display = self.mode == Mode::Math && self.display_math;
        let key = (self.mode, display, false);
        if self.shown_mode == Some(key) {
            return String::new();
        }
        self.shown_mode = Some(key);
        let name = if display {
            "display math mode"
        } else {
            crate::show::mode_name(self.mode)
        };
        format!("{name}: ")
    }

    /// Enter or leave the `no mode` state of a `\write` text
    /// (`mode:=0` before `scan_toks`, tex.web:24881).
    pub fn set_no_mode(&mut self, on: bool) {
        self.no_mode = on;
    }

    /// Whether a prefix command is waiting for the assignment it modifies.
    /// TeX's `prefixed_command` reads that assignment itself and does not
    /// let `main_control` see it, so `\tracingcommands` prints the prefix
    /// and not the command (`prefixed_command`, tex.web:22725).
    pub fn prefix_pending(&self) -> bool {
        self.global || self.long || self.outer || self.protected
    }

    /// `if tracing_commands>1 then show_cur_cmd_chr` (tex.web:7682): the
    /// line `expand` prints before it expands a non-macro.
    /// The token registers a chunk may read, as `\the\toks<n>` prints them.
    ///
    /// Only the non-empty ones: a register the engine never assigned prints
    /// as nothing, and sending 256 empty strings per chunk would be work for
    /// the interpreter to throw away.
    /// The engine state the Lua host libraries may read before a chunk.
    fn lua_host_snapshot(&self) -> LuaHostSnapshot {
        let mut snapshot = LuaHostSnapshot::default();
        self.eqtb.fill_lua_host_snapshot(&mut snapshot);
        let catcodes = self.lexer.catcodes();
        snapshot.catcodes = (0..256u32)
            .map(|ch| catcodes.get(ch).as_u8())
            .collect();
        snapshot.cur_font = self.eqtb.cur_font();
        snapshot.mode = match self.mode {
            crate::interp::Mode::Vertical => 1,
            crate::interp::Mode::InternalVertical => -1,
            crate::interp::Mode::Horizontal => 2,
            crate::interp::Mode::RestrictedHorizontal => -2,
            crate::interp::Mode::Math => 3,
        };
        snapshot.catcode_tables = self.lexer.catcode_table_numbers();
        for &par in IntPar::ALL {
            snapshot.int_pars.push((
                String::from_utf8_lossy(par.name()).into_owned(),
                self.eqtb.int_par(par),
            ));
        }
        for &par in DimenPar::ALL {
            snapshot.dimen_pars.push((
                String::from_utf8_lossy(par.name()).into_owned(),
                self.eqtb.dimen_par(par),
            ));
        }
        for &par in GluePar::ALL {
            snapshot.glue_pars.push((
                String::from_utf8_lossy(par.name()).into_owned(),
                self.eqtb.glue_par(par),
            ));
        }
        self.lua_tokens
            .refresh(self.lexer.interner(), &self.eqtb);
        snapshot.tokens = self.lua_tokens.clone();
        snapshot
    }

    /// Apply the writes the Lua host libraries reported after a chunk.
    fn apply_lua_host_changes(&mut self, changes: LuaHostChanges) {
        for (index, value, global) in changes.counts {
            self.eqtb.set_count(index, value, global);
        }
        for (index, value, global) in changes.attributes {
            self.eqtb
                .set_count(crate::eqtb::ATTRIBUTE_BASE + index, value, global);
        }
        for (index, value, global) in changes.dimens {
            self.eqtb.set_dimen(index, value, global);
        }
        for (index, value, global) in changes.skips {
            self.eqtb.set_skip(index, value, global);
        }
        for (index, value, global) in changes.mu_skips {
            self.eqtb.set_mu_skip(index, value, global);
        }
        for (ch, value, _global) in changes.catcodes {
            if let Some(cat) = Catcode::from_u8(value) {
                self.lexer.catcodes_mut().set(ch, cat);
            }
        }
        for (kind, ch, value, global) in changes.codes {
            self.eqtb.set_code_at(kind, ch, value, global);
        }
        for (name, value, global) in changes.int_pars {
            if let Some(&par) = IntPar::ALL
                .iter()
                .find(|par| par.name() == name.as_bytes())
            {
                self.eqtb.set_int_par(par, value, global);
            }
        }
        for (name, value, global) in changes.dimen_pars {
            if let Some(&par) = DimenPar::ALL
                .iter()
                .find(|par| par.name() == name.as_bytes())
            {
                self.eqtb.set_dimen_par(par, value, global);
            }
        }
        for (name, value, global) in changes.glue_pars {
            if let Some(&par) = GluePar::ALL
                .iter()
                .find(|par| par.name() == name.as_bytes())
            {
                self.eqtb.set_glue_par(par, value, global);
            }
        }
        for (name, meaning, global) in changes.tokens {
            let cs = self.lexer.interner_mut().intern(name.as_bytes());
            self.eqtb.set(cs, meaning, global);
        }
        for definition in changes.macros {
            self.apply_lua_macro(definition);
        }
        for batch in changes.pushed_tokens {
            let mut tokens = Vec::with_capacity(batch.len());
            for token in &batch {
                tokens.push((self.lua_push_token(token), SourceSpan::SYNTHETIC));
            }
            self.push_back_all(tokens);
        }
    }

    fn apply_lua_macro(&mut self, change: LuaMacroBody) {
        let catcodes = change
            .table
            .and_then(|table| u16::try_from(table).ok())
            .and_then(|table| self.lexer.catcodes_of(table).cloned())
            .unwrap_or_else(|| self.lexer.catcodes().clone());
        let mut body: Vec<Spanned> = Vec::new();
        let chars: Vec<char> = change.text.chars().collect();
        let mut at = 0usize;
        while at < chars.len() {
            let ch = chars[at];
            let cat = catcodes.get(u32::from(ch));
            at += 1;
            if cat != Catcode::Escape || at >= chars.len() {
                body.push((Token::Char(ch, cat), SourceSpan::SYNTHETIC));
                continue;
            }
            let name_start = at;
            let next = chars[at];
            let next_cat = catcodes.get(u32::from(next));
            let found = if next_cat == Catcode::Letter {
                let mut name = String::new();
                while at < chars.len() {
                    let letter = chars[at];
                    if catcodes.get(u32::from(letter)) == Catcode::Letter {
                        name.push(letter);
                        at += 1;
                    } else {
                        break;
                    }
                }
                let found = self.lexer.interner().lookup_multi(name.as_bytes());
                if found.is_some() {
                    if at < chars.len()
                        && catcodes.get(u32::from(chars[at])) == Catcode::Space
                    {
                        at += 1;
                    }
                } else {
                    at = name_start;
                }
                found
            } else {
                at += 1;
                let found = self.lexer.interner().lookup_single(u32::from(next));
                if found.is_none() {
                    at = name_start;
                }
                found
            };
            match found {
                Some(cs) => body.push((Token::Cs(cs), SourceSpan::SYNTHETIC)),
                None => body.push((Token::Char(ch, cat), SourceSpan::SYNTHETIC)),
            }
        }
        let id = self.eqtb.add_macro(Macro {
            param_text: Rc::from([]),
            body: Rc::from(body),
            long: false,
            outer: false,
            protected: false,
        });
        let unicode = self.lexer.personality().is_unicode();
        let cs = self.lexer.interner_mut().intern_text(change.name.as_bytes(), unicode);
        self.eqtb.set(cs, Meaning::Macro(id), change.global);
        self.eqtb.release_macro(id);
    }

    fn lua_toks_snapshot(&self) -> Vec<(u16, String)> {
        (0..self.eqtb.toks_high() as u16)
            .filter_map(|register| {
                let list = self.eqtb.toks(register);
                (!list.is_empty()).then(|| {
                    (
                        register,
                        crate::print::show_tokens(&self.lexer, &self.eqtb, list),
                    )
                })
            })
            .collect()
    }

    fn show_command(&mut self, cs: Cs) {
        let mut text = crate::print::trace_cs(&self.lexer, &self.eqtb, cs);
        if self.eqtb.int_par(IntPar::TracingIfs) > 0 {
            if let Some(suffix) = self.conditional_trace_suffix(cs) {
                text.push_str(&suffix);
            }
        }
        let prefix = self.trace_prefix();
        self.trace_line(&format!("{{{prefix}{text}}}"));
    }

    /// The e-TeX `\tracingifs` suffix `show_cur_cmd_chr` appends to a
    /// conditional (`etex.ch:6421`).
    fn conditional_trace_suffix(&self, cs: Cs) -> Option<String> {
        let Meaning::Primitive(p) = self.eqtb.get(cs) else {
            return None;
        };
        let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
        let kind_name = |kind: Primitive, unless: bool| {
            let name = String::from_utf8_lossy(kind.name());
            if unless {
                format!("{esc}unless{esc}{name}")
            } else {
                format!("{esc}{name}")
            }
        };
        if is_if_test(p) {
            let line = self.lexer.line();
            let line_part = if line != 0 {
                format!(" entered on line {line}")
            } else {
                String::new()
            };
            return Some(format!(": (level {}){line_part}", self.cond.len() + 1));
        }
        if matches!(p, Primitive::Or | Primitive::Else | Primitive::Fi) {
            let (kind, unless) = *self.cond_kind.last()?;
            let line = *self.cond_line.last()?;
            let line_part = if line != 0 {
                format!(" entered on line {line}")
            } else {
                String::new()
            };
            return Some(format!(
                ": {} (level {}){line_part}",
                kind_name(kind, unless),
                self.cond.len()
            ));
        }
        None
    }

    /// Print one e-TeX `\tracingifs` line (`show_cur_cmd_chr` with
    /// `tracing_ifs>0`): an entry for a conditional, or a delimiter naming
    /// the conditional it belongs to.
    fn trace_conditional(&mut self, entry: bool, kind: Primitive, unless: bool, level: usize, line: u32) {
        let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
        let name = String::from_utf8_lossy(kind.name());
        let kind_name = if unless {
            format!("{esc}unless{esc}{name}")
        } else {
            format!("{esc}{name}")
        };
        let line_part = if line != 0 {
            format!(" entered on line {line}")
        } else {
            String::new()
        };
        let prefix = self.trace_prefix();
        if entry {
            self.trace_line(&format!(
                "{{{prefix}{kind_name}: (level {level}){line_part}}}"
            ));
        } else {
            self.trace_line(&format!(
                "{{{prefix}{kind_name}: {kind_name} (level {level}){line_part}}}"
            ));
        }
    }

    /// `pass_text` calls `show_cur_cmd_chr` when it stops at a delimiter
    /// (`etex.ch:9672`).
    fn trace_conditional_delimiter(&mut self, delim: Delim) {
        if self.eqtb.int_par(IntPar::TracingIfs) <= 0 {
            return;
        }
        let Some((kind, unless)) = self.cond_kind.last().copied() else {
            return;
        };
        let line = self.cond_line.last().copied().unwrap_or(0);
        let level = self.cond.len();
        let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
        let name = String::from_utf8_lossy(kind.name());
        let kind_name = if unless {
            format!("{esc}unless{esc}{name}")
        } else {
            format!("{esc}{name}")
        };
        let cmd = match delim {
            Delim::Or => "or",
            Delim::Else => "else",
            Delim::Fi => "fi",
        };
        let line_part = if line != 0 {
            format!(" entered on line {line}")
        } else {
            String::new()
        };
        let prefix = self.trace_prefix();
        self.trace_line(&format!(
            "{{{prefix}{esc}{cmd}: {kind_name} (level {level}){line_part}}}"
        ));
    }

    /// A `{...}` line with no mode prefix, like the ones `conditional`
    /// prints for a condition's value (tex.web:9773).
    fn trace_bare(&mut self, text: &str) {
        if self.eqtb.int_par(IntPar::TracingCommands) > 1 {
            self.trace_line(text);
        }
    }

    /// Append one trace line, starting a fresh line if the log is in the
    /// middle of one (`print_nl`).
    fn trace_line(&mut self, text: &str) {
        if !self.trace_log.is_empty() && !self.trace_log.ends_with('\n') {
            self.trace_log.push('\n');
        }
        self.trace_log.push_str(text);
        self.trace_log.push('\n');
    }

    /// The `\tracingmacros>1` line for a token-list parameter
    /// (tex.web:1985-1995): a new line, the parameter name with no space
    /// after it, `->`, then the body.  `print_cmd_chr` prints the name with
    /// `print_esc`, which never adds the space `print_cs` would.
    fn trace_token_list(&mut self, name: &str, body: &[Spanned]) {
        self.trace_log.push('\n');
        self.trace_log.push_str(&crate::print::escape(&self.eqtb));
        self.trace_log.push_str(name);
        self.trace_log.push_str("->");
        self.trace_log.push_str(&crate::print::show_tokens(&self.lexer, &self.eqtb, body));
        self.trace_log.push('\n');
        if self.eqtb.int_par(crate::eqtb::IntPar::TracingOnline) > 0 {
            eprint!("{}", self.trace_log);
        }
    }

    /// The trace `\tracingmacros` asks for: the macro, its parameter text,
    /// its body, and each argument (tex.web:7970, "Show the text of the
    /// macro being expanded").
    fn trace_macro(&mut self, name: Option<Cs>, param_text: &[Token], body: &[Spanned], args: &[Vec<Spanned>]) {
        // `print_cs` honours `\escapechar`, and `\newif` sets it to -1
        // around its own body, which is why pdflatex's trace shows `@if`
        // and not `\@if` there.
        let named = match name {
            Some(cs) => crate::print::print_cs(&self.lexer, &self.eqtb, cs),
            None => String::from("<macro>"),
        };
        let stack_levels = self.eqtb.int_par(crate::eqtb::IntPar::TracingStackLevels);
        let depth = self.lexer.depth() as i32;
        if stack_levels > 0 {
            // tracingstacklevels.ch: at or beyond the threshold the macro is
            // shown abbreviated as `~~name`; below it the input stack depth
            // is printed as `~` plus one dot per level.
            if depth < stack_levels {
                if !self.trace_log.is_empty() && self.trace_log.ends_with('\n') {
                    // The unconditional `print_ln` that starts the trace.
                    self.trace_log.push('\n');
                }
                self.trace_log.push('~');
                for _ in 0..depth.max(0) {
                    self.trace_log.push('.');
                }
                let params: String = param_text
                    .iter()
                    .map(|t| crate::print::show_token(&self.lexer, &self.eqtb, *t))
                    .collect();
                let body = crate::print::show_tokens(&self.lexer, &self.eqtb, body);
                self.trace_log
                    .push_str(&format!("{named}{params}->{body}\n"));
                for (n, arg) in args.iter().enumerate() {
                    let text = crate::print::show_tokens(&self.lexer, &self.eqtb, arg);
                    self.trace_log.push_str(&format!("#{}<-{text}\n", n + 1));
                }
            } else {
                self.trace_log.push_str(&format!("~~{named}\n"));
            }
        } else {
            let params: String = param_text
                .iter()
                .map(|t| crate::print::show_token(&self.lexer, &self.eqtb, *t))
                .collect();
            let body = crate::print::show_tokens(&self.lexer, &self.eqtb, body);
            self.trace_log.push_str(&format!("{named}{params}->{body}\n"));
            for (n, arg) in args.iter().enumerate() {
                let text = crate::print::show_tokens(&self.lexer, &self.eqtb, arg);
                self.trace_log.push_str(&format!("#{}<-{text}\n", n + 1));
            }
            // `macro_call` ends each trace with an empty line.
            self.trace_log.push('\n');
        }
        // `\tracingonline` sends the trace to the terminal as it happens
        // (tex.web:4949, "show diagnostic output on terminal") in addition
        // to the log file: the log still gets it through `take_trace`, so
        // the buffer is not cleared here.
        if self.eqtb.int_par(crate::eqtb::IntPar::TracingOnline) > 0 {
            eprint!("{}", self.trace_log);
        }
    }

    fn call(&mut self, id: MacroId, name: Option<Cs>) {
        let param_text = Rc::clone(&self.eqtb.macro_(id).param_text);
        let long = self.eqtb.macro_(id).long;
        let saved_warning = std::mem::replace(&mut self.warning_cs, name);
        let mut args = std::mem::take(&mut self.arg_buffers);
        self.scan_arguments(&param_text, long, &mut args);
        self.warning_cs = saved_warning;
        if std::mem::take(&mut self.args_aborted) {
            self.recycle_args(args);
            return;
        }
        let body = Rc::clone(&self.eqtb.macro_(id).body);
        if self.eqtb.int_par(crate::eqtb::IntPar::TracingMacros) > 0 {
            self.trace_macro(name, &param_text, &body, &args);
        }
        let mut out = self.lexer.take_token_buffer(body.len());
        let mut segments: Vec<Segment> = Vec::new();
        let mut body_run: Option<(usize, usize)> = None;
        for (bi, &(token, span)) in body.iter().enumerate() {
            match token {
                Token::Param(n) => {
                    if let Some((body_start, start)) = body_run.take() {
                        segments.push(Segment {
                            start,
                            len: out.len() - start,
                            body: SegmentBody::Body { body_start },
                        });
                    }
                    if let Some(arg) = args.get(usize::from(n) - 1) {
                        if !arg.is_empty() {
                            segments.push(Segment {
                                start: out.len(),
                                len: arg.len(),
                                body: SegmentBody::Argument { body_after: bi + 1 },
                            });
                            out.extend(arg.iter().copied());
                        }
                    }
                }
                _ => {
                    if body_run.is_none() {
                        body_run = Some((bi, out.len()));
                    }
                    out.push((token, span));
                }
            }
        }
        if let Some((body_start, start)) = body_run {
            segments.push(Segment {
                start,
                len: out.len() - start,
                body: SegmentBody::Body { body_start },
            });
        }
        let meta = TokensMeta {
            kind: TokenContextKind::Macro {
                name,
                param_text,
                body,
            },
            segments,
        };
        self.recycle_args(args);
        self.push_macro_token_level(out, meta);
    }

    fn recycle_args(&mut self, mut args: Vec<Vec<Spanned>>) {
        for arg in &mut args {
            arg.clear();
        }
        args.truncate(9);
        self.arg_buffers = args;
    }

    /// `\expandafter A B`: expand `B` once, then read `A`, then `B`'s
    /// expansion (`tex.web:7796`).
    /// `\expandafter` (`tex.web:7699`): two tokens are read, and the
    /// second is expanded **once** — one step of `expand`, not the whole
    /// `get_x_token` loop — before the first is put back in front of it.
    ///
    /// One step is what makes the idiom work: in
    /// `\expandafter\ifx\csname x\endcsname`, `\csname` is expanded to
    /// the name and `\ifx` then compares it, whereas expanding the name
    /// itself would compare its meaning instead.
    fn expandafter(&mut self) {
        // `get_token; t:=cur_tok; get_token;` (tex.web:7700): `get_token` reads
        // one token and does not skip a blank (tex.web:7629), so a space
        // between `\expandafter` and its operands is one of the operands.
        let Some(a) = self.next_spanned() else {
            let span = self.lexer.span();
            self.diag_at(DiagnosticKind::MissingToken, span);
            return;
        };
        let Some((b, span)) = self.next_spanned() else {
            self.push_back(a);
            return;
        };
        // `if cur_cmd>max_command then expand else back_input`
        // (tex.web:7701): a token that cannot expand goes back as it was.
        let expanded = match self.active_to_cs(b) {
            Token::Cs(cs) => self.expand_one(cs),
            _ => false,
        };
        if !expanded {
            self.push_back((b, span));
        }
        self.push_back(a);
    }

    /// `\csname ... \endcsname` (`tex.web:7856`): the name is hashed, and an
    /// undefined name is defined as `\relax`.
    ///
    /// The characters are read with `get_x_token`, so a macro inside the
    /// braces is expanded: `\csname\string\a\endcsname` is the name `\a`.
    /// The characters up to `\endcsname`, expanded as they are read
    /// (tex.web:9245).  `\csname` interns the name and defines it as
    /// `\relax` when it was undefined; `\ifcsname` only asks.
    fn scan_csname(&mut self) -> Vec<u8> {
        // The name is read with the flag on, so `\ifincsname` is true for
        // every token of it, and the enclosing state comes back after the
        // `\endcsname` (pdftex.web:9109).
        let outer = std::mem::replace(&mut self.in_csname, true);
        let mut name = Vec::new();
        loop {
            let Some((token, span)) = self.next_expanded_spanned() else {
                self.diag_at(DiagnosticKind::MissingEndCsname, SourceSpan::SYNTHETIC);
                break;
            };
            match token {
                // `end_cs_name` is a meaning and not a name: an alias made
                // with `\let` ends the name as well (tex.web:7862).
                Token::Cs(cs) if self.eqtb.get(cs) == Meaning::Primitive(Primitive::Endcsname) => {
                    break
                }
                // Any other control sequence ends the name as well: the
                // loop stops at the first token with `cur_cs<>0`, and the
                // complaint is that \endcsname is missing (tex.web:7747).
                // The token is backed up, so `\csname aa\relax
                // bb\endcsname` is \aa, then \relax, then the text `bb`,
                // then "Extra \endcsname" -- what pdftex does.
                Token::Cs(_) => {
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingEndCsname, span);
                    break;
                }
                Token::Char(c, _) => push_char_code(&mut name, u32::from(c)),
                other => self.diag_at(DiagnosticKind::NotACharacter(other), span),
            }
        }
        self.in_csname = outer;
        name
    }

    /// `\ifcsname` with `\suppressifcsnameerror` set (LuaTeX
    /// `conditional.c`, `test_for_cs`): a control sequence that is not
    /// `\endcsname` is not complained about; instead the rest of the text
    /// is skipped to the matching `\endcsname` and the test is false.
    fn scan_csname_suppressed(&mut self) -> Option<Vec<u8>> {
        let outer = std::mem::replace(&mut self.in_csname, true);
        let mut name = Vec::new();
        let result = loop {
            let Some((token, _span)) = self.next_expanded_spanned() else {
                self.diag_at(DiagnosticKind::MissingEndCsname, SourceSpan::SYNTHETIC);
                break None;
            };
            match token {
                Token::Cs(cs) if self.eqtb.get(cs) == Meaning::Primitive(Primitive::Endcsname) => {
                    break Some(name);
                }
                Token::Cs(_) => {
                    // LuaTeX reads on with `get_x_token` until `\endcsname`.
                    loop {
                        match self.next_expanded_spanned() {
                            Some((Token::Cs(cs), _))
                                if self.eqtb.get(cs)
                                    == Meaning::Primitive(Primitive::Endcsname) =>
                            {
                                break;
                            }
                            Some(_) => continue,
                            None => break,
                        }
                    }
                    break None;
                }
                Token::Char(c, _) => push_char_code(&mut name, u32::from(c)),
                other => self.diag_at(DiagnosticKind::NotACharacter(other), SourceSpan::SYNTHETIC),
            }
        };
        self.in_csname = outer;
        result
    }

    // ------------------------------------------------------------
    // Read streams: \openin, \read, \closein, \ifeof
    // ------------------------------------------------------------

    /// `\openin<n>`: the bytes become the stream's lines.  TeX reads a line
    /// at a time, so the split is the file's line ends and the endline
    /// character is added again when a line is read (`tex.web:10470`).
    ///
    /// A line ends at CR, LF or CRLF alike (`input_ln`, tex.web:948): pgf's
    /// manual ships its EPS images with classic-Mac line ends, and a
    /// `\read` that only broke at LF gave LaTeX one enormous line, so the
    /// `%%BoundingBox:` that `graphics` looks for at the start of a line
    /// was never found and the image had no size.
    ///
    /// Only CRLF is one line end.  An LF followed by a CR is two: `fileread`
    /// writes `...\n\r\n\r...` and expects the empty line from the CRLF and
    /// another from the lone CR before `no final newline`.
    pub fn open_read(&mut self, n: usize, bytes: &[u8]) {
        let mut lines: Vec<Vec<u8>> = Vec::new();
        let (mut start, mut at) = (0, 0);
        while at < bytes.len() {
            if bytes[at] != b'\r' && bytes[at] != b'\n' {
                at += 1;
                continue;
            }
            // `input_ln` keeps only up to the last nonblank (`last:=last_nonblank`,
            // tex.web:965): a line's trailing spaces are not part of it.
            let mut line = bytes[start..at].to_vec();
            while line.last() == Some(&b' ') {
                line.pop();
            }
            lines.push(line);
            let first = bytes[at];
            at += 1;
            // CRLF is one line end; an LF followed by a CR is two.
            if first == b'\r' && at < bytes.len() && bytes[at] == b'\n' {
                at += 1;
            }
            start = at;
        }
        if start < bytes.len() {
            let mut line = bytes[start..].to_vec();
            while line.last() == Some(&b' ') {
                line.pop();
            }
            lines.push(line);
        }
        self.reads[n] = Some(ReadStream {
            lines,
            at: 0,
            closed: false,
        });
    }

    /// `\closein<n>`.
    pub fn close_read(&mut self, n: usize) {
        self.reads[n] = None;
    }

    /// `\ifeof<n>`: no stream, or a read has gone past the last line.
    ///
    /// TeX's `\ifeof` tests `read_open[m]=closed` (tex.web:9765), not the
    /// file's own end: the last line is read normally and only the *next*
    /// read closes the stream, which is why that read still returns an empty
    /// line (`An empty line is appended at the end of a read_file`,
    /// tex.web:9508).
    #[must_use]
    pub fn is_eof(&self, n: usize) -> bool {
        match self.reads.get(n) {
            Some(Some(stream)) => stream.closed,
            _ => true,
        }
    }

    /// `\read<n>`: the next line's tokens, unexpanded.  The lexer adds the
    /// endline character the way it does for a file, so a line read this way
    /// ends in a space token exactly as TeX's does.  At the end of the file
    /// the stream closes and the result is empty, which is TeX's empty line
    /// at end of file (`tex.web:9520`).
    pub fn read_line(&mut self, n: usize) -> Vec<Spanned> {
        let Some(Some(stream)) = self.reads.get_mut(n) else {
            return Vec::new();
        };
        if stream.closed {
            return Vec::new();
        }
        let line = if stream.at < stream.lines.len() {
            let line = stream.lines[stream.at].clone();
            stream.at += 1;
            line
        } else {
            stream.closed = true;
            Vec::new()
        };
        let span = SourceSpan::SYNTHETIC;
        // An empty line -- including the one appended at end of file -- still
        // gets the endline character, so `\read` stores `\par` in the macro.
        // An empty byte source would end before `advance_line` can append it
        // and leave the macro empty, which breaks the standard
        // `\ifx\line\par` end-of-file check LaTeX uses when reading Unicode
        // data.  A lone newline makes `BytesSource` return one empty line.
        let source = if line.is_empty() {
            BytesSource::new("read", b"\n".to_vec())
        } else {
            BytesSource::new("read", line)
        };
        self.lexer.tokens_of(Box::new(source))
            .into_iter()
            .map(|token| (token, span))
            .collect()
    }

    /// `\readline<n>` (pdftex.web:38609): the next line, with every character
    /// taken as it stands.
    ///
    /// The line is not tokenized.  A space stays a space, every other
    /// character -- including the endline character TeX appends to the line
    /// -- becomes catcode 12, and no comment, brace group or macro has any
    /// meaning.  expl3 reads its data files this way, which is why the
    /// endline character is part of the result: `\read` would hide it as
    /// catcode 5, and the reader needs a character to stop at.
    ///
    /// At the end of the file the stream closes and the result is the
    /// endline character alone, which is TeX's empty line at end of file.
    pub fn read_line_raw(&mut self, n: usize) -> Vec<Spanned> {
        let Some(Some(stream)) = self.reads.get_mut(n) else {
            return Vec::new();
        };
        if stream.closed {
            return Vec::new();
        }
        let line = if stream.at < stream.lines.len() {
            let line = stream.lines[stream.at].clone();
            stream.at += 1;
            line
        } else {
            stream.closed = true;
            Vec::new()
        };
        let span = SourceSpan::SYNTHETIC;
        // `end_line_char_inactive` (pdftex.web:11614) removes the character
        // from the line when there is none to add.
        let end = self.lexer.endlinechar();
        line.into_iter()
            .chain(end)
            .map(|b| {
                let token = if b == b' ' {
                    Token::Char(' ', Catcode::Space)
                } else {
                    Token::Char(char::from(b), Catcode::Other)
                };
                (token, span)
            })
            .collect()
    }

    /// `\read` makes its control sequence a macro with the line as its body
    /// and no parameters (`tex.web:9448`).
    pub fn define_read(&mut self, cs: Cs, body: Vec<Spanned>) {
        let id = self.eqtb.add_macro(Macro {
            param_text: Rc::from([]),
            body: Rc::from(body),
            long: false,
            outer: false,
            protected: false,
        });
        self.eqtb.set(cs, Meaning::Macro(id), false);
        self.eqtb.release_macro(id);
    }

    /// Record the control sequence `\ifcsname` tested (luatex:
    /// `inject_last_tested_cs`).
    pub fn set_last_named_cs(&mut self, cs: Option<Cs>) {
        self.last_named_cs = cs;
    }

    /// `\lastnamedcs`: insert the control sequence the last `\ifcsname`
    /// tested.
    fn inject_last_named_cs(&mut self) {
        if let Some(cs) = self.last_named_cs {
            let span = self.lexer.span();
            self.push_back((Token::Cs(cs), span));
        }
    }

    fn csname(&mut self) {
        let name = self.scan_csname();
        // A name of one character is the control symbol of that character,
        // not a hashed entry: `\csname x\endcsname` is `\x`
        // (tex.web:7783).  XeTeX still hashes a non-BMP scalar, which needs
        // two UTF-16 units (xetex.web:9155-9160).
        let unicode = self.lexer.personality().is_unicode();
        let cs = self.lexer.interner_mut().intern_text(&name, unicode);
        if self.eqtb.get(cs) == Meaning::Undefined {
            // `eq_define(cur_cs,relax,256)` (tex.web:7754) is the *local*
            // definition: `256` is the `equiv` a `\relax` carries, not a
            // global flag.  So the `\relax` a `\csname` gives an unknown
            // name is undone by the group it was made in -- `\begingroup
            // \csname zz\endcsname\endgroup` leaves `\zz` undefined -- and a
            // `\gdef` after the `\csname` survives the `\endgroup` only
            // because a global definition is not undone (tex.web:6070), not
            // because of anything `\csname` did.
            self.eqtb.set(cs, Meaning::Relax, false);
        }
        let span = self.lexer.span();
        self.push_back((Token::Cs(cs), span));
    }

    // ------------------------------------------------------------
    // Arguments
    // ------------------------------------------------------------

    fn scan_arguments(
        &mut self,
        param_text: &[Token],
        long: bool,
        args: &mut Vec<Vec<Spanned>>,
    ) {
        let saved_scanner = std::mem::replace(&mut self.scanner, ScanStatus::Matching);
        let saved_long_state =
            std::mem::replace(&mut self.long_state, if long { LongState::LongCall } else { LongState::Call });
        for arg in args.iter_mut() {
            arg.clear();
        }
        let mut used = 0usize;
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
            if used == args.len() {
                args.push(Vec::new());
            }
            let arg = &mut args[used];
            debug_assert!(arg.is_empty());
            if delim.is_empty() {
                self.scan_undelimited(long, arg);
            } else {
                self.scan_delimited(delim, long, arg);
            }
            used += 1;
            // `@<Report an extra right brace@>` ends the whole call, not
            // just the parameter it was scanning (tex.web:8085).
            if self.args_aborted {
                break;
            }
            i = end;
        }
        args.truncate(used);
        self.scanner = saved_scanner;
        self.long_state = saved_long_state;
    }

    /// Whether a token is a blank: `cur_cmd=spacer` (tex.web:4077).
    ///
    /// Only the space *character* is `spacer`.  The control space `\ ` is
    /// `ex_space` (tex.web:4143), a command of its own, so no scanner skips
    /// it and no number ends at it: `\hskip 1pt\ ` is a skip and then a
    /// space, and `\ ` after `2pt` is a token of the text.  `^^M` active in
    /// a LaTeX document is `\ ` (latex.ltx:558) and is a token for the same
    /// reason.
    ///
    /// A control sequence *let* to a space character is blank all the same:
    /// TeX stores the character's command in the eqtb, so `get_next` gives
    /// `cur_cmd=spacer` without expanding anything (tex.web:7395).
    fn is_blank(&self, token: &Token) -> bool {
        match token {
            Token::Char(' ', Catcode::Space) => true,
            Token::Cs(cs) => matches!(
                self.eqtb.get(*cs),
                Meaning::CharToken {
                    ch: ' ',
                    cat: Catcode::Space
                }
            ),
            _ => false,
        }
    }

    pub fn next_nonspace(&mut self) -> Option<Spanned> {
        loop {
            let token = self.next_spanned()?;
            if self.is_blank(&token.0) {
                continue;
            }
            return Some(token);
        }
    }

    /// `@<Get the next non-blank non-call token@>` (tex.web:8220, used for the
    /// relation at tex.web:9781): expand,
    /// then skip spaces and `\relax`es.
    ///
    /// `\ifnum` and `\ifdim` read their relation this way, and the
    /// expansion matters: an `\ifcase` opened in the first operand leaves
    /// its `\fi` in the input, and only expanding gets past it before the
    /// relation is looked for.
    fn next_nonblank_noncall(&mut self) -> Option<Token> {
        loop {
            let token = self.next_expanded()?;
            if self.is_blank(&token) {
                continue;
            }
            if let Token::Cs(cs) = token {
                if matches!(self.eqtb.get(cs), Meaning::Relax | Meaning::Undefined) {
                    continue;
                }
            }
            return Some(token);
        }
    }

    /// `get_r_token` (tex.web:8168): the next token that is not a space
    /// *token*.
    ///
    /// It stops at a control sequence even when that control sequence means
    /// a space.  `\let\a= ` makes `\a` a spacer as far as `cur_cmd` is
    /// concerned, but `cur_cs` is still its own, and the loop is
    /// `repeat get_token until cur_cs<>0`.  `\futurelet\@let@token\@ifnch`
    /// depends on it: once `\@let@token` has been set to a space by an
    /// earlier look-ahead, the name is still read as a control sequence.
    pub fn next_r_token(&mut self) -> Option<Spanned> {
        loop {
            let (token, span) = self.next_spanned()?;
            if matches!(token, Token::Char(' ', Catcode::Space)) {
                continue;
            }
            return Some((token, span));
        }
    }

    /// One token, or one group with its braces stripped.
    ///
    /// A blank cannot be the argument: `@<Store the current token, but
    /// |goto continue| if it is a blank space that would become an
    /// undelimited parameter@>` (tex.web:8048) skips a space token when
    /// the next token of the parameter text is the end marker.  That is
    /// what makes `\a {x}` and `\a{x}` pass the same argument even from a
    /// token list, where the blank is a real token, and it is why expl3's
    /// variant loop hands `\__cs_generate_variant_loop_end:nwwwNNnn` an
    /// empty group rather than the space before it.
    ///
    /// A space that *is* the delimiter is not skipped, because the test
    /// is on the parameter text and not on the token: `info(r)` is the
    /// space of the delimiter, which is below `match_token`, so the token
    /// is stored and matched like any other (tex.web:8048).  The rest of
    /// the scan reads with `get_token` (tex.web:8028), which skips
    /// nothing.
    ///
    /// Only a space *character* is skipped here: the test is
    /// `cur_tok=space_token` (tex.web:8049), a token value that names
    /// character 32 with the space catcode.  A control sequence that means a
    /// space -- expl3's `\exp_stop_f:` -- has a control-sequence token
    /// value, so it is a parameter like any other.  `get_token` is wider
    /// (`cur_cmd=spacer`, tex.web:8222), which is why `next_nonspace` uses
    /// `is_blank` and this scan does not: `\exp_args:NNc \exp_after:wN
    /// \exp_stop_f: {newread}` (expl3-code.tex:11690) passes the control
    /// space as `#2`, and skipping it would hand the group to `#2` and read
    /// `#3` from beyond the call.
    fn scan_undelimited(&mut self, long: bool, out: &mut Vec<Spanned>) {
        loop {
            let token = loop {
                match self.next_spanned() {
                    Some((Token::Char(' ', Catcode::Space), _)) => continue,
                    other => break other,
                }
            };
            let Some(token) = token else {
                self.diag(DiagnosticKind::MissingBrace);
                return;
            };
            if matches!(token.0, Token::Char(_, Catcode::BeginGroup)) {
                self.scan_group(long, out, token);
                if !self.args_aborted {
                    tidy_group(out);
                }
                return;
            }
            if matches!(token.0, Token::Char(_, Catcode::EndGroup)) {
                self.report_argument_extra_brace(token);
                continue;
            }
            if self.is_par(token.0)
                && self.long_state != LongState::LongCall
                && self.eqtb.int_par(IntPar::SuppressLongError) == 0
            {
                self.runaway_par(token, out);
                return;
            }
            out.push(token);
            return;
        }
    }

    /// `@<Report a runaway argument and abort@>` (tex.web:8085): a `\par`
    /// in a parameter scan aborts the macro call.  When `long_state` is
    /// `Call` the error is reported and the `\par` is backed up; when it is
    /// `OuterCall` the outer validity recovery already reported the error, so
    /// the `\par` is simply consumed.
    fn runaway_par(&mut self, token: Spanned, out: &[Spanned]) {
        if self.long_state == LongState::Call {
            let runaway = self.runaway_text(out);
            self.push_back(token);
            self.diag_at(
                DiagnosticKind::ParagraphEnded {
                    name: self.warning_name(),
                    runaway,
                },
                token.1,
            );
        }
        self.args_aborted = true;
    }

    /// `@<Report an extra right brace and |goto continue|@>` in `macro_call`
    /// (tex.web:8066): back the brace up, insert `\par` as an inserted
    /// token, report `Argument of \cs has an extra }`, and leave the
    /// scanner to meet the inserted `\par` (a runaway argument).
    fn report_argument_extra_brace(&mut self, token: Spanned) {
        // `long_state:=call` (tex.web:8079) turns the inserted `\par` into
        // a runaway argument even for a `\long` macro.
        self.long_state = LongState::Call;
        self.push_back(token);
        // TeX backs the brace up and then increments `align_state` once
        // more (tex.web:8069, 8079): the spurious right brace must not
        // disturb the alignment's brace level.
        let state = self.lexer.align_state();
        self.lexer.set_align_state(state + 1);
        self.push_tokens_as(
            vec![(Token::Cs(self.partoken), token.1)],
            TokenListKind::Inserted,
        );
        self.diag_at(
            DiagnosticKind::ArgumentExtraBrace {
                name: self.warning_name(),
            },
            token.1,
        );
    }

    /// Everything up to the delimiter, at brace depth zero.
    ///
    /// TeX matches the delimiter token by token and, when a partial match
    /// fails, keeps the longest suffix of what it has matched that is still
    /// a prefix of the delimiter, contributing the rest to the parameter
    /// (tex.web:8109).  That is what makes a delimiter such as `01001{`
    /// find the second `01001` rather than giving up on the first.
    fn scan_delimited(&mut self, delim: &[Token], long: bool, out: &mut Vec<Spanned>) {
        self.scan_delimited_raw(delim, long, out);
        // `@<Tidy up the parameter just scanned@>` (tex.web:8162): a
        // parameter that is one group and nothing else loses its braces, so
        // `\def\a#1.{\show#1}\a{xy}.` shows `xy` and not `{xy}`.
        tidy_group(out);
    }

    fn scan_delimited_raw(
        &mut self,
        delim: &[Token],
        long: bool,
        arg: &mut Vec<Spanned>,
    ) {
        // `get_token` (tex.web:8028): a space token is the delimiter itself
        // when the delimiter starts with one, so it must not be skipped here.
        let Some(first) = self.next_spanned() else {
            self.diag(DiagnosticKind::MissingBrace);
            return;
        };
        // A left brace is not special here: TeX reads one token at a time
        // and contributes a whole group to the parameter when it meets a
        // brace that is not part of the delimiter (tex.web:8060), then goes
        // on looking for the delimiter.  Requiring the delimiter right after
        // the group is what made expl3's variant loop report a runaway
        // argument for a spec that ends in a group.
        // The tokens matched against the delimiter so far, oldest first.
        let mut matched: Vec<Spanned> = Vec::new();
        let mut pending = Some(first);
        loop {
            let next = match pending.take() {
                Some(t) => Some(t),
                None => self.next_spanned(),
            };
            let Some((token, span)) = next else {
                self.diag(DiagnosticKind::DelimiterNotFound {
                    name: self.warning_name(),
                });
                return;
            };
            if token == delim[matched.len()] {
                matched.push((token, span));
                if matched.len() == delim.len() {
                    // `@<Advance r|...>@` (tex.web:8062): a delimiter that
                    // ends in `{` has counted that brace in `align_state`
                    // when it was read, but the brace belongs to the macro
                    // call, not to a group being scanned.  TeX undoes the
                    // count once the delimiter is complete.
                    if matches!(token, Token::Char(_, Catcode::BeginGroup)) {
                        let state = self.lexer.align_state();
                        self.lexer.set_align_state(state - 1);
                    }
                    return;
                }
                continue;
            }
            // The match failed here.  Contribute the tokens matched so far,
            // resuming as soon as a suffix of them is a prefix of the
            // delimiter and this token continues it.
            if !matched.is_empty() {
                let mut t = 0;
                let mut resumed = false;
                while t < matched.len() {
                    arg.push(matched[t]);
                    let suffix = matched.len() - t - 1;
                    let is_prefix = (0..suffix).all(|k| matched[t + 1 + k].0 == matched[k].0);
                    if is_prefix && token == matched[suffix].0 {
                        matched.drain(..=t);
                        matched.push((token, span));
                        resumed = true;
                        break;
                    }
                    t += 1;
                }
                if resumed {
                    if matched.len() == delim.len() {
                        if matches!(token, Token::Char(_, Catcode::BeginGroup)) {
                            let state = self.lexer.align_state();
                            self.lexer.set_align_state(state - 1);
                        }
                        return;
                    }
                    continue;
                }
                matched.clear();
            }
            match token {
                // A left brace that is not the delimiter contributes its
                // whole group, so a delimiter never sees tokens inside one
                // (tex.web:8054).
                Token::Char(_, Catcode::BeginGroup) => {
                    self.scan_group(long, arg, (token, span));
                    if self.args_aborted {
                        return;
                    }
                }
                Token::Char(_, Catcode::EndGroup) => {
                    // `@<Report an extra right brace and |goto continue|@>`
                    // (tex.web:8066): the brace goes back, `\par` is inserted
                    // with `long_state` set to `call`, so the scanner meets
                    // the inserted `\par` next and reports a runaway
                    // argument (tex.web:8085).
                    self.report_argument_extra_brace((token, span));
                }
                Token::Cs(cs) if cs == self.partoken && self.long_state != LongState::LongCall => {
                    if self.eqtb.int_par(IntPar::SuppressLongError) == 0 {
                        self.runaway_par((token, span), arg);
                        return;
                    }
                    arg.push((token, span));
                }
                _ => arg.push((token, span)),
            }
        }
    }

    /// A group, opening and closing braces included.  `open` has already
    /// been consumed from the input; `tidy_group` strips the pair again for
    /// an undelimited parameter that is one group.
    fn scan_group(&mut self, _long: bool, inner: &mut Vec<Spanned>, open: Spanned) {
        inner.push(open);
        let mut depth = 1;
        while let Some((token, span)) = self.next_spanned() {
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    depth += 1;
                    inner.push((token, span));
                }
                Token::Char(_, Catcode::EndGroup) => {
                    depth -= 1;
                    inner.push((token, span));
                    if depth == 0 {
                        return;
                    }
                }
                Token::Cs(cs) if cs == self.partoken && self.long_state != LongState::LongCall => {
                    if self.eqtb.int_par(IntPar::SuppressLongError) == 0 {
                        self.runaway_par((token, span), inner);
                        return;
                    }
                    inner.push((token, span));
                }
                _ => inner.push((token, span)),
            }
        }
        self.diag(DiagnosticKind::MissingBrace);
    }

    fn match_delimiter(&mut self, delim: &[Token]) {
        for &expected in delim {
            match self.next_spanned() {
                Some((token, _)) if token == expected => {}
                Some((_, span)) => {
                    self.diag_at(
                        DiagnosticKind::DelimiterNotFound {
                            name: self.warning_name(),
                        },
                        span,
                    );
                    return;
                }
                None => {
                    self.diag(DiagnosticKind::DelimiterNotFound {
                        name: self.warning_name(),
                    });
                    return;
                }
            }
        }
        // The same `{` delimiter correction `scan_delimited` makes
        // (tex.web:8062) applies to the literal text before the first
        // parameter.
        if matches!(delim.last(), Some(Token::Char(_, Catcode::BeginGroup))) {
            let state = self.lexer.align_state();
            self.lexer.set_align_state(state - 1);
        }
    }

    fn is_par(&self, token: Token) -> bool {
        token == Token::Cs(self.partoken)
    }

    // ------------------------------------------------------------
    // Scanning
    // ------------------------------------------------------------

    /// `\input` when it is expanded (tex.web:7799): scan the file name and
    /// push the file's tokens onto the input stack.  `start_input` makes
    /// `\input` expandable, which is what lets `\message{\@@input file}`
    /// print a file without executing its contents as commands.
    fn expand_input(&mut self) {
        let Some(name) = self.scan_input_file_name() else {
            self.diag(DiagnosticKind::MissingFileName);
            return;
        };
        if let Some(command) = name.strip_prefix('|') {
            // web2c's `open_in` reads the standard output of a command whose
            // name starts with `|`; the host runs the command, the engine
            // only consumes its bytes.
            if let Some(bytes) = self.file_source.as_mut().and_then(|source| source.pipe(command)) {
                let display = format!("|{command}");
                let bytes = trim_trailing_blanks(&bytes);
                self.push_source(Box::new(BytesSource::file(display, bytes)));
                return;
            }
            self.diag(DiagnosticKind::FileNotFound { name });
            return;
        }
        let Some((resolved, bytes)) = self
            .file_source
            .as_mut()
            .and_then(|source| source.read_resolved(&name))
        else {
            self.diag(DiagnosticKind::FileNotFound { name });
            return;
        };
        let display = file_display_name(&resolved);
        // `input_ln` removes trailing blanks from every input line
        // (tex.web:915); the lexer hands the bytes through unchanged.
        let bytes = trim_trailing_blanks(&bytes);
        self.push_source(Box::new(BytesSource::file(display, bytes)));
    }

    pub(crate) fn expand_scantokens(&mut self) {
        let tokens = self.scan_tokens(false);
        let mut text = crate::print::show_tokens(&self.lexer, &self.eqtb, &tokens);
        text.push(' ');
        let traced = self.eqtb.int_par(IntPar::TracingScanTokens) > 0;
        let name = pseudo_file_name(traced);
        let bytes = trim_trailing_blanks(text.as_bytes());
        self.push_source(Box::new(BytesSource::file(name, bytes)));
    }

    /// LuaTeX's `\scantextokens`: the characters of a balanced text are
    /// read back as input, without the trailing space `\scantokens` adds
    /// and without treating an incomplete conditional at the end as an
    /// input-file EOF.
    pub(crate) fn expand_scantextokens(&mut self) {
        let tokens = self.scan_tokens(false);
        let text = crate::print::show_tokens(&self.lexer, &self.eqtb, &tokens);
        let traced = self.eqtb.int_par(IntPar::TracingScanTokens) > 0;
        let name = pseudo_file_name(traced);
        self.push_source(Box::new(BytesSource::file(name, text.as_bytes())));
    }

    /// LuaTeX's `\begincsname`: build a control-sequence name, but do not
    /// give an undefined name the `\relax` meaning that `\csname` does.
    pub(crate) fn begin_csname(&mut self) {
        let name = self.scan_csname();
        let unicode = self.lexer.personality().is_unicode();
        let cs = self.lexer.interner_mut().intern_text(&name, unicode);
        let span = self.lexer.span();
        self.push_back((Token::Cs(cs), span));
    }

    /// LuaTeX's `\csstring`: a control sequence's name without the escape
    /// character, or a character as itself.
    pub(crate) fn cs_string(&mut self) {
        let Some(token) = self.next_token() else {
            return;
        };
        let span = self.lexer.span();
        match token {
            Token::Cs(cs) => {
                let name = self.lexer.interner().name(cs).to_vec();
                if self.lexer.personality().is_unicode() {
                    match std::str::from_utf8(&name) {
                        Ok(text) => {
                            let text = text.to_string();
                            self.push_string(&text, span);
                        }
                        Err(_) => self.push_bytes(&name, span),
                    }
                } else {
                    self.push_bytes(&name, span);
                }
            }
            Token::Char(c, _) => {
                let cat = if c == ' ' {
                    Catcode::Space
                } else {
                    Catcode::Other
                };
                self.push_back((Token::Char(c, cat), span));
            }
            other => self.push_back((other, span)),
        }
    }

    /// LuaTeX's `\letcharcode`: give the active character with this code
    /// the meaning of the next token, without changing its catcode.
    pub fn let_charcode(&mut self) {
        let global = self.take_global();
        let code = self.scan_int();
        if code <= 0 {
            self.diag(DiagnosticKind::BadNumber(code));
            return;
        }
        let cs = self
            .lexer
            .interner_mut()
            .intern_active(u32::try_from(code).unwrap_or(u32::MAX));
        let mut source = self.next_nonspace();
        if matches!(source, Some((Token::Char('=', Catcode::Other), _))) {
            source = self.next_spanned();
            if source
                .as_ref()
                .is_some_and(|(token, _)| self.is_blank(token))
            {
                source = self.next_spanned();
            }
        }
        let Some((token, span)) = source else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let meaning = self.meaning_of(token, span);
        self.eqtb.set(cs, meaning, global);
    }

    /// `scan_file_name` (tex.web:10206), with TeX Live's braced and quoted
    /// names (tex.ch:1998, 1670): the first expanded non-blank token decides
    /// between a brace-delimited name and a run of name characters.
    fn scan_input_file_name(&mut self) -> Option<String> {
        let was = self.name_in_progress;
        self.name_in_progress = true;
        let result = self.scan_input_file_name_inner();
        self.name_in_progress = was;
        result
    }

    fn scan_input_file_name_inner(&mut self) -> Option<String> {
        let (first, span) = self.next_expanded_nonspace()?;
        if matches!(first, Token::Char(_, Catcode::BeginGroup)) {
            self.push_back((first, span));
            let tokens = self.scan_tokens(true);
            let text = crate::print::tokens_to_string(&self.lexer, &self.eqtb, &tokens);
            let name: String = text.chars().filter(|&c| c != '"').collect();
            return (!name.is_empty()).then_some(name);
        }
        self.push_back((first, span));
        let mut name = String::new();
        let mut quoted = false;
        while let Some(token) = self.next_expanded() {
            match token {
                Token::Char('"', _) => quoted = !quoted,
                Token::Char(' ', _) if !quoted => {
                    if !name.is_empty() {
                        break;
                    }
                }
                Token::Char(c, Catcode::Letter | Catcode::Other | Catcode::Space) => {
                    name.push(c);
                }
                other => {
                    let span = self.lexer.span();
                    self.push_back((other, span));
                    break;
                }
            }
        }
        (!name.is_empty()).then_some(name)
    }

    /// The next token after expansion, spaces skipped: the
    /// `@<Get the next non-blank non-call token@>` of `tex.web:8220`, which is
    /// what every scanner starts with.  It expands, so `\count\n\endcsname`
    /// and `\count\the\other` both work.
    pub fn next_expanded_nonspace(&mut self) -> Option<Spanned> {
        loop {
            let token = self.next_expanded()?;
            if self.is_blank(&token) {
                continue;
            }
            return Some((token, self.lexer.span()));
        }
    }

    /// `get_x_or_protected` (etex.ch:4819): expand as `get_x_token` does,
    /// except that a protected macro is returned unexpanded.
    fn next_x_or_protected(&mut self) -> Option<Token> {
        self.budget = EXPANSION_BUDGET;
        loop {
            let (token, _, frozen) = self.next_raw()?;
            if frozen {
                return Some(token);
            }
            let token = self.active_to_cs(token);
            let Token::Cs(cs) = token else {
                return Some(token);
            };
            if let Meaning::Macro(id) = self.eqtb.get(cs) {
                if self.eqtb.macro_(id).protected {
                    return Some(token);
                }
            }
            if !self.expand_one(cs) {
                return Some(token);
            }
            if self.budget == 0 {
                let span = self.lexer.span();
                self.report_runaway();
                self.diag_at(DiagnosticKind::ExpansionLimit, span);
                self.limit_hit = true;
                return None;
            }
            self.budget -= 1;
        }
    }

    /// The non-blank form used by the alignment cell scanner: TeX's
    /// `repeat get_x_or_protected until cur_cmd<>spacer` (`etex.ch:1783`).
    pub fn next_x_or_protected_nonspace(&mut self) -> Option<Spanned> {
        loop {
            let token = self.next_x_or_protected()?;
            if self.is_blank(&token) {
                continue;
            }
            return Some((token, self.lexer.span()));
        }
    }

    /// The next token after expansion, spaces kept.  The digit loop of
    /// `scan_int` must see the space that ends a number.
    pub fn next_expanded_spanned(&mut self) -> Option<Spanned> {
        self.next_expanded().map(|t| (t, self.lexer.span()))
    }

    /// Expand one token already read from the input, as `x_token` does:
    /// `get_x_token` without the `get_next`.  The caller keeps the token
    /// when it cannot expand, with its original source span.
    pub(crate) fn expand_held_spanned(&mut self, token: Token, span: SourceSpan) -> Option<Spanned> {
        let token = self.active_to_cs(token);
        if let Token::Cs(cs) = token {
            let saved = self.budget;
            self.budget = EXPANSION_BUDGET;
            let expanded = self.expand_one(cs);
            self.budget = saved;
            if expanded {
                return self.next_expanded_spanned();
            }
        }
        Some((token, span))
    }

    /// `scan_file_name` (`tex.web:10206`): the characters of a file name,
    /// with macros expanded.  A space ends the name and is consumed; any other
    /// token that is not a character ends it and is put back.
    pub fn scan_file_name(&mut self) -> Vec<u8> {
        let mut name = Vec::new();
        let mut pending = loop {
            match self.next_expanded_spanned() {
                Some((token, _)) if self.is_blank(&token) => continue,
                other => break other,
            }
        };
        while let Some((token, span)) = pending {
            if self.is_blank(&token) {
                break;
            }
            match token {
                Token::Char(c, Catcode::Letter | Catcode::Other) => {
                    push_char_code(&mut name, u32::from(c));
                }
                other => {
                    self.push_back((other, span));
                    break;
                }
            }
            pending = self.next_expanded_spanned();
        }
        name
    }

    /// A font name, with XeTeX and LuaTeX's quoted form: a name in `"` or
    /// `'` may contain spaces, and the quotes themselves do not become part
    /// of the name.  The unquoted fallback is `scan_file_name`.
    pub fn scan_font_file_name(&mut self) -> Vec<u8> {
        let mut pending = loop {
            match self.next_expanded_spanned() {
                Some((token, _)) if self.is_blank(&token) => continue,
                other => break other,
            }
        };
        if let Some((Token::Char(quote @ ('"' | '\''), _), _)) = pending {
            let mut name = Vec::new();
            while let Some((token, span)) = self.next_expanded_spanned() {
                match token {
                    Token::Char(c, _) if c == quote => return name,
                    Token::Char(c, _) => push_char_code(&mut name, u32::from(c)),
                    other => {
                        self.push_back((other, span));
                        return name;
                    }
                }
            }
            return name;
        }
        if let Some((token, span)) = pending.take() {
            self.push_back((token, span));
        }
        self.scan_file_name()
    }

    /// XeTeX's `scan_and_pack_name` (`xetex.web:31122`): a file name for
    /// `\XeTeXglyphindex` and glyph-number scanning.  Quotes (`"` or `'`)
    /// delimit without being stored, and spaces end an unquoted name.
    fn scan_glyph_name(&mut self) -> Vec<u8> {
        let mut name = Vec::new();
        let mut quote: Option<char> = None;
        let mut pending = loop {
            match self.next_expanded_spanned() {
                Some((token, _)) if self.is_blank(&token) => continue,
                other => break other,
            }
        };
        while let Some((token, span)) = pending {
            match token {
                Token::Char(c, _) if c == ' ' && quote.is_none() => break,
                Token::Char(c, _) if Some(c) == quote => quote = None,
                Token::Char(c, _) if quote.is_none() && (c == '"' || c == '\'') => {
                    quote = Some(c);
                }
                Token::Char(c, _) => push_char_code(&mut name, u32::from(c)),
                other => {
                    self.push_back((other, span));
                    break;
                }
            }
            pending = self.next_expanded_spanned();
        }
        name
    }

    /// Ask an OpenType font a layout question; a font that is not OpenType
    /// has no layout table to answer it.
    fn ot_layout_query(
        &self,
        font: u16,
        missing: i32,
        query: impl FnOnce(&prelum_font_otf::OtfFont) -> u32,
    ) -> i32 {
        let Some(otf) = self
            .eqtb
            .font(font)
            .metrics
            .as_ref()
            .and_then(|metrics| metrics.open_type())
        else {
            return missing;
        };
        query(otf) as i32
    }

    /// `scan_glyph_number` (`xetex.web:10252`): a glyph id for a native
    /// font, named by `/glyphname`, by `u<char code>`, or written directly.
    pub fn scan_glyph_number(&mut self, font: u16) -> i32 {
        let otf = self
            .eqtb
            .font(font)
            .metrics
            .as_ref()
            .and_then(|metrics| metrics.open_type())
            .cloned();
        if self.scan_keyword(b"/") {
            let name = self.scan_glyph_name();
            return otf
                .and_then(|font| font.font().glyph_id(&name))
                .map_or(0, i32::from);
        }
        if self.scan_keyword(b"u") {
            let n = self.scan_int();
            let ch = if (0..=0x10_FFFF).contains(&n) {
                char::from_u32(n as u32)
            } else {
                self.diag(DiagnosticKind::BadCharacterCode(n));
                None
            };
            return ch
                .and_then(|ch| otf.and_then(|font| font.glyph(ch)))
                .map_or(0, i32::from);
        }
        self.scan_int()
    }

    /// The control sequence a `\def` or a `\font` names: a control sequence
    /// token, or a character token that names one (an active character).
    pub fn scan_definition_target(&mut self) -> Option<Cs> {
        let (token, span) = self.next_nonspace()?;
        match self.control_sequence_of(token) {
            Some(cs) => Some(cs),
            None => {
                self.diag_at(DiagnosticKind::NotACommand, span);
                None
            }
        }
    }

    /// `scan_int` (`tex.web:8707`).  An error yields zero: TeX reports the
    /// error and continues with 0 (`tex.web:8803`), which is what makes
    /// `\countdef\countz` with no number mean `\count0`.
    pub fn scan_int(&mut self) -> i32 {
        self.scan_int_opt().unwrap_or(0)
    }

    /// `scan_int`, distinguishing a missing number from a scanned zero.
    fn scan_int_opt(&mut self) -> Option<i32> {
        self.int_ended_on_space = false;
        self.radix = 10;
        let (mut token, mut span) = self.next_expanded_nonspace()?;
        let mut negative = false;
        while let Token::Char('-' | '+', Catcode::Other) = token {
            if token == Token::Char('-', Catcode::Other) {
                negative = !negative;
            }
            let next = self.next_expanded_nonspace()?;
            token = next.0;
            span = next.1;
        }
        let value = match token {
            // A character constant: `\a` and `\^^@` are the characters they
            // name (`@<Scan an alphabetic character code@>`, `tex.web:8732`).
            Token::Char('`', _) => self.scan_char_constant()?,
            // A radix prefix (`@<Scan a numeric constant@>`, `tex.web:8760`).
            Token::Char('"', Catcode::Other) => self.scan_radix(16, None)?,
            Token::Char('\'', Catcode::Other) => self.scan_radix(8, None)?,
            Token::Char(c, _) if c.is_ascii_digit() => self.scan_radix(10, Some((token, span)))?,
            _ => match self.internal_of(token, span, Level::Int) {
                Some(
                    Value::Int(v)
                    | Value::Dimen(v)
                    | Value::Glue(Glue { width: v, .. })
                    | Value::MuGlue(Glue { width: v, .. }),
                ) => v,
                // A font is not a number, and `internal_of` has already said so
                // and put the token back; anything else is not an internal at
                // all, so the token goes back and the number is missing.
                Some(Value::Ident(_) | Value::Tokens(_)) => return None,
                None => {
                    if self.scan_trace.is_some() {
                        let name = match token {
                            Token::Cs(cs) => String::from_utf8_lossy(
                                self.lexer.interner_mut().name(cs),
                            )
                            .into_owned(),
                            Token::Char(c, _) => c.to_string(),
                            other => format!("{other:?}"),
                        };
                        let recent: Vec<String> = self
                            .scan_trace
                            .as_ref()
                            .map(|trace| {
                                trace
                                    .iter()
                                    .map(|(token, span)| {
                                        let text = match token {
                                            Token::Cs(cs) => format!(
                                                "\\{}",
                                                String::from_utf8_lossy(
                                                    self.lexer.interner_mut().name(*cs)
                                                )
                                            ),
                                            Token::Char(c, cat) => {
                                                format!("{}/{cat:?}", *c)
                                            }
                                            other => format!("{other:?}"),
                                        };
                                        format!("{text}^{}", span.source.0)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        eprintln!("MISSING NUMBER at [{name}] before: {}", recent.join(" "));
                        if let Some((stack, next)) = &self.trace {
                            let (a, b) = stack.split_at((*next).min(stack.len()));
                            let names: Vec<String> = b
                                .iter()
                                .chain(a.iter())
                                .map(|cs| {
                                    String::from_utf8_lossy(self.lexer.interner().name(*cs))
                                        .into_owned()
                                })
                                .collect();
                            eprintln!("  expanding: {}", names.join(" "));
                        }
                    }
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingNumber, span);
                    return None;
                }
            },
        };
        Some(apply_sign(value, negative))
    }

    /// `@<Scan an alphabetic character code@>` (`tex.web:8732`): the character
    /// after a backtick, which may be a one-character control sequence.
    ///
    /// The token is read without expansion, as TeX reads it: `\catcode`\a`
    /// asks about the character a, not about whatever `\a` might expand to.
    fn scan_char_constant(&mut self) -> Option<i32> {
        let (token, span) = self.next_spanned()?;
        // A brace read as the character is not executed as a group, but the
        // reader counted it when it came from a token list; TeX puts the
        // count back (tex.web:8738).  This is what makes the
        // `{\ifnum0=`}\fi` idiom balance across an alignment's cells.
        let state = self.lexer.align_state();
        match token {
            Token::Char(_, Catcode::BeginGroup) => self.lexer.set_align_state(state - 1),
            Token::Char(_, Catcode::EndGroup) => self.lexer.set_align_state(state + 1),
            _ => {}
        }
        let code = match token {
            Token::Char(c, _) => c as i32,
            Token::Cs(cs) => match self.single_char(cs) {
                Some(c) => c as i32,
                // A control sequence of more than one character cannot be a
                // character code: TeX uses `0` and puts the token back
                // (`back_error`, tex.web:8746).
                None => {
                    self.diag_at(DiagnosticKind::ImproperAlphabeticConstant, span);
                    self.push_back((token, span));
                    i32::from(b'0')
                }
            },
            _ => {
                self.diag(DiagnosticKind::MissingNumber);
                return None;
            }
        };
        // A space after a character constant is ignored, so that \`B behaves
        // like a numeric constant (\`@<Scan an optional space@>\`, tex.web:8746).
        self.skip_optional_space();
        Some(code)
    }

    /// `@<Scan a numeric constant@>` (`tex.web:8760`): digits in `radix`, which
    /// is 10 unless a `"` or `'` prefix asked for 16 or 8.
    ///
    /// A constant too large for TeX becomes infinity (`@'17777777777`,
    /// 2147483647) and is reported once, as TeX does.
    fn scan_radix(&mut self, radix: u32, first: Option<Spanned>) -> Option<i32> {
        self.radix = radix;
        let mut value: i64 = 0;
        let mut any = false;
        let mut too_big = false;
        let mut pending = first;
        loop {
            let (token, span) = match pending.take() {
                Some(t) => t,
                None => match self.next_expanded_spanned() {
                    Some(t) => t,
                    None => break,
                },
            };
            let digit = match token {
                Token::Char(c, _) if c.is_ascii_digit() => c as u32 - u32::from(b'0'),
                Token::Char(c, Catcode::Letter | Catcode::Other)
                    if radix == 16 && c.is_ascii_hexdigit() =>
                {
                    c.to_ascii_uppercase() as u32 - u32::from(b'A') + 10
                }
                _ => {
                    // The terminator is read once and then either backed up or,
                    // if it is a space, dropped (`tex.web:8770`).  Dropping
                    // matters: in `\catcode`z=13 z` the space ends the number, so
                    // the following z is digested *after* the assignment and is
                    // therefore active.  Backing the space up would leave the
                    // tokenizer in mid_line and the z would keep its old
                    // catcode.
                    if self.is_blank(&token) {
                        self.int_ended_on_space = true;
                    } else {
                        self.push_back((token, span));
                    }
                    break;
                }
            };
            if digit >= radix {
                self.push_back((token, span));
                break;
            }
            any = true;
            value = value * i64::from(radix) + i64::from(digit);
            if value > i64::from(INFINITY) {
                value = i64::from(INFINITY);
                if !too_big {
                    too_big = true;
                    self.diag(DiagnosticKind::NumberTooBig);
                }
            }
        }
        if !any {
            // "Express astonishment that no number was here" (tex.web:8795).
            self.diag(DiagnosticKind::MissingNumber);
            return None;
        }
        Some(value as i32)
    }

    /// `scan_dimen` (`tex.web:8843`): a decimal number and a unit, or an
    /// internal dimension.  A `fil` unit is only reachable through
    /// `scan_dimen_order` with `infinity` set, and mu and true are not
    /// modelled: they need muglue and the magnification ratio.
    pub fn scan_dimen(&mut self) -> i32 {
        self.scan_dimen_order(false, false).0
    }

    /// `scan_dimen(mu,false,false)` (tex.web:8843): a dimension in math
    /// units, which is what `\mkern` reads.
    pub fn scan_mu_dimen(&mut self) -> i32 {
        self.scan_dimen_order(false, true).0
    }

    /// The dimension and its order.  The order is non-zero only for a `fil`
    /// unit, which only glue may use (`@<Scan for fil units@>`, tex.web:8930).
    /// `mu` admits the mu unit and reads internal quantities at the mu level
    /// (`scan_dimen(mu,...)`, tex.web:8843).
    fn scan_dimen_order(&mut self, infinity: bool, mu: bool) -> (i32, u8) {
        let Some((mut token, mut span)) = self.next_expanded_nonspace() else {
            self.diag(DiagnosticKind::MissingNumber);
            return (0, 0);
        };
        let mut negative = false;
        while let Token::Char('-' | '+', Catcode::Other) = token {
            if token == Token::Char('-', Catcode::Other) {
                negative = !negative;
            }
            let Some(next) = self.next_expanded_nonspace() else {
                self.diag(DiagnosticKind::MissingNumber);
                return (0, 0);
            };
            token = next.0;
            span = next.1;
        }

        // An internal dimension: a register, or `\fontdimen`.  A dimension
        // register is already in scaled points and takes no unit
        // (`if cur_val_level=dimen_val then goto done`, tex.web:8849).
        //
        // An integer is a number of *units*, so it still needs one:
        // `\dimen0=\count0` is `\count0` points only because the missing
        // unit is reported and pt is assumed.  `\chardef` and
        // `\mathchardef` make integers the same way `\count` does.
        let mut f = 0i64;
        let mut cur_val;
        let level = if mu { Level::Mu } else { Level::Dimen };
        match self.internal_of(token, span, level) {
            // A dimension internal is the answer, unless a mu unit was asked
            // for: then TeX reports the mix and takes the number as a count of
            // units, so a unit is scanned after it (tex.web:8876).
            Some(Value::Dimen(v)) => {
                if mu {
                    self.diag(DiagnosticKind::IncompatibleGlueUnits);
                    cur_val = i64::from(v);
                } else {
                    return (self.check_dimen_range(i64::from(v), negative), 0);
                }
            }
            Some(Value::Glue(g)) => {
                if mu {
                    self.diag(DiagnosticKind::IncompatibleGlueUnits);
                    cur_val = i64::from(g.width);
                } else {
                    return (self.check_dimen_range(i64::from(g.width), negative), 0);
                }
            }
            Some(Value::MuGlue(g)) => {
                return (self.check_dimen_range(i64::from(g.width), negative), 0)
            }
            Some(Value::Int(v)) => {
                cur_val = i64::from(v);
                self.skip_optional_space();
            }
            Some(Value::Ident(_) | Value::Tokens(_)) | None => {
                // The integer part, then an optional fraction.  A leading
                // point means zero, because `,` is a decimal point too
                // (`continental_point_token`, `tex.web:8689`): `,5pt` is 0.5pt.
                cur_val = if is_point(token) {
                    f = self.scan_fraction();
                    0
                } else {
                    self.push_back((token, span));
                    // A space ends the number for good: scan_int drops it, so
                    // no point may follow.  A hexadecimal or octal constant has
                    // no fraction either (`if (radix=10)and(cur_tok=point_token)`,
                    // tex.web:8859).
                    let v = i64::from(self.scan_int());
                    if !self.int_ended_on_space && self.radix == 10 {
                        if let Some((t, sp)) = self.next_expanded_spanned() {
                            if is_point(t) {
                                f = self.scan_fraction();
                            } else {
                                self.push_back((t, sp));
                            }
                        }
                    }
                    v
                };
            }
        }

        // Units.  pt needs no conversion, sp discards the fraction, and fil
        // is pt with an order.
        let (unit, true_unit) = self.scan_unit(infinity, mu);
        // `true` (tex.web:8936): a dimension given in "true" units is
        // independent of the magnification ratio (`prepare_mag`,
        // tex.web:6132).  The adjustment happens to the number before the
        // unit conversion, exactly where TeX folds it into `cur_val` and
        // `f`; an illegal `\mag` is reported and reset to 1000 just as
        // `prepare_mag` does before converting.
        if true_unit {
            self.prepare_mag();
            let mag = self.eqtb.int_par(IntPar::Mag);
            if mag != 1000 {
                let mag = i64::from(mag);
                let (q, r) = xn_over_d(cur_val, 1000, mag);
                cur_val = q;
                f = (1000 * f + UNITY * r) / mag;
                cur_val += f / UNITY;
                f %= UNITY;
            }
        }
        let (num, denom, order) = match unit {
            Unit::Fil(o) => (1, 1, o),
            Unit::Ratio(n, d) => (n, d, 0),
            // sp and an internal unit are not ratios.
            Unit::Sp | Unit::Internal { .. } => (0, 0, 0),
        };
        let v = match unit {
            Unit::Sp => cur_val,
            // nx_plus_y: the number of units plus the fraction of one
            // (tex.web:8977).  The fraction's share is xn_over_d, which
            // truncates, so 0.01001 of a 1.001pt unit is 656sp and not 657.
            Unit::Internal { size, .. } => cur_val * size + (size * f) / UNITY,
            Unit::Ratio(..) | Unit::Fil(_) => {
                let (q, r) = xn_over_d(cur_val, num, denom);
                cur_val = q;
                f = (num * f + UNITY * r) / denom;
                cur_val += f / UNITY;
                f %= UNITY;
                cur_val * UNITY + f
            }
        };
        // @<Scan an optional space@> after the units (tex.web:8864): the
        // space that ends `1pt` is not a token of the text.  A register
        // used as the unit reaches `attach_sign` without it (`goto
        // attach_sign`, tex.web:8983); `em` and `ex` do scan it.
        if !matches!(unit, Unit::Internal { space: false, .. }) {
            self.skip_optional_space();
        }
        if v > i64::from(MAX_DIMEN) {
            self.diag(DiagnosticKind::DimensionTooLarge);
            return (apply_sign(MAX_DIMEN, negative), 0);
        }
        (apply_sign(v as i32, negative), order)
    }

    /// `attach_sign`'s range test (tex.web:8868): an absolute value at or
    /// beyond `0x40000000` is reported and clamped to `\maxdimen`.
    fn check_dimen_range(&mut self, value: i64, negative: bool) -> i32 {
        if value.unsigned_abs() > MAX_DIMEN as u64 {
            self.diag(DiagnosticKind::DimensionTooLarge);
            return apply_sign(MAX_DIMEN, negative);
        }
        apply_sign(value as i32, negative)
    }

    /// The digits after the decimal point (`tex.web:8896`), as a fraction in
    /// 0..65536.
    fn scan_fraction(&mut self) -> i64 {
        let mut digits = Vec::new();
        while let Some((t, sp)) = self.next_expanded_spanned() {
            if self.is_blank(&t) {
                break;
            }
            match t {
                Token::Char(d, _) if d.is_ascii_digit() => {
                    if digits.len() < 17 {
                        digits.push(d as u8 - b'0');
                    }
                }
                _ => {
                    self.push_back((t, sp));
                    break;
                }
            }
        }
        round_decimals(&digits)
    }

    // ------------------------------------------------------------
    // e-TeX expressions
    // ------------------------------------------------------------

    /// `\numexpr` (etex.ch:4969): an integer expression.
    pub fn scan_numexpr(&mut self) -> i32 {
        match self.scan_expression(Level::Int) {
            Value::Int(v) => v,
            _ => 0,
        }
    }

    /// `\dimexpr`: a dimension expression, in scaled points.
    pub fn scan_dimexpr(&mut self) -> i32 {
        match self.scan_expression(Level::Dimen) {
            Value::Dimen(v) => v,
            _ => 0,
        }
    }

    /// `\glueexpr`: a glue expression.
    pub fn scan_glueexpr(&mut self) -> Glue {
        match self.scan_expression(Level::Glue) {
            Value::Glue(g) => g,
            _ => {
                self.glue_id = 0;
                Glue::default()
            }
        }
    }

    /// `\muexpr`: a muglue expression, whose numbers are in mu.
    pub fn scan_muexpr(&mut self) -> Glue {
        match self.scan_expression(Level::Mu) {
            Value::MuGlue(g) => g,
            _ => {
                self.glue_id = 0;
                Glue::default()
            }
        }
    }

    /// `scan_expr` (etex.ch:5006): one expression at `level`, reported once if
    /// any step overflowed, and with the result zeroed when it did.
    fn scan_expression(&mut self, level: Level) -> Value {
        let outer = std::mem::replace(&mut self.arith_error, false);
        let outer_paren = std::mem::replace(&mut self.expr_paren_depth, 0);
        let mut result = self.expression(level);
        self.expr_paren_depth = outer_paren;
        if std::mem::take(&mut self.arith_error) {
            self.diag(DiagnosticKind::ArithmeticOverflow);
            result = ExprValue {
                value: zero_value(level),
                glue_id: 0,
            };
        }
        self.arith_error = outer;
        self.glue_id = result.glue_id;
        result.value
    }

    /// `expr := term (('+'|'-') term)*` (etex.ch:5043).
    fn expression(&mut self, level: Level) -> ExprValue {
        let (mut e, mut op) = self.expr_term(level);
        while op != ExprOp::End {
            let (t, next) = self.expr_term(level);
            e = self.add_values(e, t, op == ExprOp::Sub);
            op = next;
        }
        e
    }

    /// `term := factor (('*'|'/') factor)*`.
    ///
    /// A multiplication followed by a division is one scaling operation, so
    /// `2*3/4` is 2 and not two roundings (etex.ch:5305).  The factor of a
    /// `*` waits for the next operator before it is applied, which is how the
    /// two are combined.
    fn expr_term(&mut self, level: Level) -> (ExprValue, ExprOp) {
        let mut t = self.expr_factor(level);
        let mut pending: Option<Value> = None;
        loop {
            let op = self.next_expr_op();
            match op {
                ExprOp::Mul => {
                    let f = self.expr_factor(Level::Int);
                    if let Some(f0) = pending.take() {
                        t = self.mul_values(t, ExprValue::plain(f0));
                    }
                    pending = Some(f.value);
                }
                ExprOp::Div => {
                    let f = self.expr_factor(Level::Int);
                    t = match pending.take() {
                        Some(n) => self.scale_values(t, ExprValue::plain(n), f),
                        None => self.div_values(t, f),
                    };
                }
                ExprOp::Add | ExprOp::Sub | ExprOp::End => {
                    if let Some(f0) = pending.take() {
                        t = self.mul_values(t, ExprValue::plain(f0));
                    }
                    return (t, op);
                }
            }
        }
    }

    /// One factor: a parenthesized expression, or a value of the factor's own
    /// type.  A factor after `*` or `/` is an integer, which is what makes
    /// `1pt*2` legal and `1pt*2pt` not (etex.ch:5083).
    fn expr_factor(&mut self, level: Level) -> ExprValue {
        let Some((token, span)) = self.next_expr_token() else {
            self.diag(DiagnosticKind::MissingNumber);
            return ExprValue::plain(zero_value(level));
        };
        if token == Token::Char('(', Catcode::Other) {
            if self.expr_depth >= EXPR_DEPTH {
                self.diag_at(DiagnosticKind::ExpansionLimit, span);
                return ExprValue::plain(zero_value(level));
            }
            self.expr_depth += 1;
            self.expr_paren_depth += 1;
            let value = self.expression(level);
            self.expr_paren_depth -= 1;
            self.expr_depth -= 1;
            return value;
        }
        self.push_back((token, span));
        match level {
            Level::Int => ExprValue::plain(Value::Int(self.scan_int())),
            Level::Dimen => ExprValue::plain(Value::Dimen(self.scan_dimen())),
            Level::Glue => {
                let g = self.scan_glue();
                ExprValue {
                    value: Value::Glue(g),
                    glue_id: self.glue_id,
                }
            }
            Level::Mu => {
                let g = self.scan_glue_mu();
                ExprValue {
                    value: Value::MuGlue(g),
                    glue_id: self.glue_id,
                }
            }
            // No expression is scanned at the token level.
            Level::Tok => ExprValue::plain(Value::Int(0)),
        }
    }

    /// The next token of an expression, expanded and without blanks
    /// (`@<Get the next non-blank non-call token@>`, tex.web:8220, used at
    /// etex.ch:5066 and 5084).
    ///
    /// The read expands, because `get_x_token` does.  That is what makes
    /// `\numexpr 1 \m` with `\def\m{+2}` come out as 3: the scan reads the
    /// token after the number with `get_x_token`, so `\m` becomes `+2` and
    /// the expression goes on.  Reading it raw stopped the expression at
    /// `\m` and left it in the stream, which is how expl3's
    /// `\int_step_function:nnnN` lost its second argument: it reads
    /// `\number\numexpr #2 \expandafter\__int_sep:` and needs the
    /// `\expandafter` expanded before the delimiter scan begins.
    fn next_expr_token(&mut self) -> Option<Spanned> {
        self.next_expanded_nonspace()
    }

    /// The next operator (`@<Scan the next op...@>`, etex.ch:5060).  At the
    /// outermost level `\relax` ends the expression and is consumed, and any
    /// other token is put back silently.  Inside parentheses `)` is consumed
    /// as the terminator; anything else is TeX's "Missing ) inserted for
    /// expression", backed up with `back_error` so it is read again.
    fn next_expr_op(&mut self) -> ExprOp {
        let Some((token, span)) = self.next_expr_token() else {
            return ExprOp::End;
        };
        match token {
            Token::Char('+', Catcode::Other) => ExprOp::Add,
            Token::Char('-', Catcode::Other) => ExprOp::Sub,
            Token::Char('*', Catcode::Other) => ExprOp::Mul,
            Token::Char('/', Catcode::Other) => ExprOp::Div,
            _ if self.expr_paren_depth > 0 => {
                if token == Token::Char(')', Catcode::Other) {
                    ExprOp::End
                } else {
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingRightParen, span);
                    ExprOp::End
                }
            }
            Token::Cs(cs) if self.eqtb.get(cs) == Meaning::Relax => ExprOp::End,
            _ => {
                self.push_back((token, span));
                ExprOp::End
            }
        }
    }

    /// `+` or `-` of two values of the same level.  A glue result is a fresh
    /// specification, as the in-place mutation of the copied term is.
    fn add_values(&mut self, e: ExprValue, t: ExprValue, negative: bool) -> ExprValue {
        let ExprValue {
            value: ev,
            glue_id: eid,
        } = e;
        let tv = t.value;
        match (ev, tv) {
            (Value::Int(a), Value::Int(b)) => {
                ExprValue::plain(Value::Int(self.add_or_sub(a, b, i32::MAX, negative)))
            }
            (Value::Dimen(a), Value::Dimen(b)) => {
                ExprValue::plain(Value::Dimen(self.add_or_sub(a, b, MAX_DIMEN, negative)))
            }
            (Value::Glue(a), Value::Glue(b)) => ExprValue {
                value: Value::Glue(self.glue_add(a, b, negative)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            (Value::MuGlue(a), Value::MuGlue(b)) => ExprValue {
                value: Value::MuGlue(self.glue_add(a, b, negative)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            // The level of an expression is fixed by its first factor, so a
            // pair of different levels cannot happen.
            (a, _) => ExprValue {
                value: a,
                glue_id: eid,
            },
        }
    }

    /// `add_or_sub` (etex.ch:5196): a sum whose absolute value must not
    /// exceed `max_answer`.
    fn add_or_sub(&mut self, x: i32, y: i32, max_answer: i32, negative: bool) -> i32 {
        let y = if negative {
            -i64::from(y)
        } else {
            i64::from(y)
        };
        let a = i64::from(x) + y;
        if a > i64::from(max_answer) || a < -i64::from(max_answer) {
            self.arith_error = true;
            0
        } else {
            a as i32
        }
    }

    /// `t*f`, the factor being an integer (`expr_m`, etex.ch:5308).
    fn mul_values(&mut self, t: ExprValue, f: ExprValue) -> ExprValue {
        let Value::Int(f) = f.value else {
            return t;
        };
        let f = i64::from(f);
        let ExprValue {
            value: tv,
            glue_id: tid,
        } = t;
        match tv {
            Value::Int(a) => ExprValue::plain(Value::Int(self.times(a, f, i32::MAX))),
            Value::Dimen(a) => ExprValue::plain(Value::Dimen(self.times(a, f, MAX_DIMEN))),
            Value::Glue(g) => ExprValue {
                value: Value::Glue(self.glue_times(g, f)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            Value::MuGlue(g) => ExprValue {
                value: Value::MuGlue(self.glue_times(g, f)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            other => ExprValue {
                value: other,
                glue_id: tid,
            },
        }
    }

    /// `quotient` of one component, for `expr_d` (etex.ch:5334).
    fn div_values(&mut self, t: ExprValue, f: ExprValue) -> ExprValue {
        let Value::Int(d) = f.value else {
            return t;
        };
        let ExprValue {
            value: tv,
            glue_id: tid,
        } = t;
        match tv {
            Value::Int(a) => ExprValue::plain(Value::Int(self.quotient(a, d))),
            Value::Dimen(a) => ExprValue::plain(Value::Dimen(self.quotient(a, d))),
            Value::Glue(g) => ExprValue {
                value: Value::Glue(self.glue_quotient(g, d)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            Value::MuGlue(g) => ExprValue {
                value: Value::MuGlue(self.glue_quotient(g, d)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            other => ExprValue {
                value: other,
                glue_id: tid,
            },
        }
    }

    /// `t*n/d` in one step, for `expr_scale` (etex.ch:5360).
    fn scale_values(&mut self, t: ExprValue, n: ExprValue, d: ExprValue) -> ExprValue {
        let (Value::Int(n), Value::Int(d)) = (n.value, d.value) else {
            return t;
        };
        let ExprValue {
            value: tv,
            glue_id: tid,
        } = t;
        match tv {
            Value::Int(a) => ExprValue::plain(Value::Int(self.fract(a, n, d, i32::MAX))),
            Value::Dimen(a) => ExprValue::plain(Value::Dimen(self.fract(a, n, d, MAX_DIMEN))),
            Value::Glue(g) => ExprValue {
                value: Value::Glue(self.glue_fract(g, n, d)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            Value::MuGlue(g) => ExprValue {
                value: Value::MuGlue(self.glue_fract(g, n, d)),
                glue_id: self.eqtb.fresh_glue_id(),
            },
            other => ExprValue {
                value: other,
                glue_id: tid,
            },
        }
    }

    /// `x*f` with a range check; an overflow is reported by the caller's
    /// expression.
    fn times(&mut self, x: i32, f: i64, max: i32) -> i32 {
        let v = i64::from(x) * f;
        if v > i64::from(max) || v < -i64::from(max) {
            self.arith_error = true;
            0
        } else {
            v as i32
        }
    }

    /// `quotient(n,d)` (etex.ch:5336): `floor(n/d + 1/2)`, with the sign of
    /// the answer taken from the operands, so `-7/2` is -4.
    fn quotient(&mut self, n: i32, d: i32) -> i32 {
        if d == 0 {
            self.arith_error = true;
            return 0;
        }
        let mut negative = d < 0;
        let d = i64::from(d).abs();
        let mut n = i64::from(n);
        if n < 0 {
            negative = !negative;
            n = -n;
        }
        let mut a = n / d;
        if 2 * (n - a * d) >= d {
            a += 1;
        }
        let a = if negative { -a } else { a };
        a as i32
    }

    /// `fract(x,n,d,max_answer)` (etex.ch:5366): `floor(x*n/d + 1/2)`
    /// computed exactly, so that `2*3/4` rounds once and not twice.
    fn fract(&mut self, x: i32, n: i32, d: i32, max_answer: i32) -> i32 {
        if d == 0 {
            self.arith_error = true;
            return 0;
        }
        let mut negative = d < 0;
        let d = i64::from(d).abs();
        let n = i64::from(n);
        let x = i64::from(x);
        let (n, x) = if n < 0 {
            negative = !negative;
            (-n, x)
        } else {
            (n, x)
        };
        let x = if x < 0 {
            negative = !negative;
            -x
        } else {
            x
        };
        // Exact in 128 bits: |x*n| is below 2^62 for the values TeX allows.
        let q = (2 * i128::from(x) * i128::from(n) + i128::from(d)) / (2 * i128::from(d));
        if q > i128::from(max_answer) {
            self.arith_error = true;
            return 0;
        }
        let q = q as i64;
        let q = if negative { -q } else { q };
        q as i32
    }

    /// `@<Compute the sum or diff...@>` (etex.ch:5210): component-wise, and
    /// an order of infinity that only one side has wins.
    fn glue_add(&mut self, e: Glue, t: Glue, negative: bool) -> Glue {
        let mut out = Glue {
            width: self.add_or_sub(e.width, t.width, MAX_DIMEN, negative),
            ..e
        };
        // The first factor is copied and normalized before the operator is
        // applied (`expr_none`, etex.ch:5173), so a zero component has
        // already lost its infinite order.
        normalize_glue(&mut out);
        if out.stretch_order == t.stretch_order {
            out.stretch = self.add_or_sub(out.stretch, t.stretch, MAX_DIMEN, negative);
        } else if out.stretch_order < t.stretch_order && t.stretch != 0 {
            out.stretch = t.stretch;
            out.stretch_order = t.stretch_order;
        }
        if out.shrink_order == t.shrink_order {
            out.shrink = self.add_or_sub(out.shrink, t.shrink, MAX_DIMEN, negative);
        } else if out.shrink_order < t.shrink_order && t.shrink != 0 {
            out.shrink = t.shrink;
            out.shrink_order = t.shrink_order;
        }
        normalize_glue(&mut out);
        out
    }

    fn glue_times(&mut self, g: Glue, f: i64) -> Glue {
        let mut out = g;
        for c in [&mut out.width, &mut out.stretch, &mut out.shrink] {
            *c = self.times(*c, f, MAX_DIMEN);
        }
        normalize_glue(&mut out);
        out
    }

    fn glue_quotient(&mut self, g: Glue, d: i32) -> Glue {
        let mut out = g;
        for c in [&mut out.width, &mut out.stretch, &mut out.shrink] {
            *c = self.quotient(*c, d);
        }
        normalize_glue(&mut out);
        out
    }

    fn glue_fract(&mut self, g: Glue, n: i32, d: i32) -> Glue {
        let mut out = g;
        for c in [&mut out.width, &mut out.stretch, &mut out.shrink] {
            *c = self.fract(*c, n, d, MAX_DIMEN);
        }
        normalize_glue(&mut out);
        out
    }

    /// `prepare_mag` (tex.web:6132): freeze the magnification ratio for the
    /// job.  A later change is reported and reverted to the first value;
    /// an out-of-range value is reported and becomes 1000.
    pub fn prepare_mag(&mut self) {
        let mut mag = self.eqtb.int_par(IntPar::Mag);
        if self.mag_set > 0 && mag != self.mag_set {
            let retained = self.mag_set;
            self.diag(DiagnosticKind::IncompatibleMagnification {
                value: mag,
                retained,
            });
            mag = retained;
            self.eqtb_mut().set_int_par(IntPar::Mag, mag, true);
        }
        if !(1..=32_768).contains(&mag) {
            self.diag(DiagnosticKind::IllegalMagnification);
            mag = 1000;
            self.eqtb_mut().set_int_par(IntPar::Mag, mag, true);
        }
        self.mag_set = mag;
    }

    /// `scan_glue` (tex.web:9074): a width, then an optional `plus` and
    /// `minus`.  A glue register may stand for the whole value, and a sign
    /// negates all three components.
    pub fn scan_glue(&mut self) -> Glue {
        self.scan_glue_level(false)
    }

    /// The pointer identity of the glue specification just scanned.
    #[must_use]
    pub fn scanned_glue_id(&self) -> u32 {
        self.glue_id
    }

    /// `scan_glue(mu_val,...)` (tex.web:9074): the same scanner with mu units,
    /// for `\muskip` and the three mu glue parameters.
    pub fn scan_glue_mu(&mut self) -> Glue {
        self.scan_glue_level(true)
    }

    fn scan_glue_level(&mut self, mu: bool) -> Glue {
        let mut negative = false;
        let mut signs: Vec<Spanned> = Vec::new();
        let token = loop {
            let Some((t, sp)) = self.next_expanded_nonspace() else {
                self.diag(DiagnosticKind::MissingNumber);
                self.glue_id = 0;
                return Glue::default();
            };
            match t {
                Token::Char('-', Catcode::Other) => {
                    negative = !negative;
                    signs.push((t, sp));
                }
                Token::Char('+', Catcode::Other) => signs.push((t, sp)),
                _ => break (t, sp),
            }
        };
        if let (Token::Cs(cs), _) = token {
            // A glue or muglue register stands for the whole value, stretch and
            // shrink included, and a sign negates all three components
            // (`tex.web:9083`).  Anything else is put back for scan_dimen.
            let glue_internal = matches!(
                self.eqtb.get(cs),
                Meaning::Skip(_)
                    | Meaning::MuSkip(_)
                    | Meaning::GluePar(_)
                    | Meaning::Primitive(Primitive::Skip)
                    | Meaning::Primitive(Primitive::Muskip)
                    // An expression is a whole specification, stretch and
                    // shrink included, so it is read here rather than as a
                    // width (etex.ch:4981).
                    | Meaning::Primitive(Primitive::Glueexpr)
                    | Meaning::Primitive(Primitive::Muexpr)
                    | Meaning::Primitive(Primitive::Lastskip)
                    // The unit conversions preserve the specification pointer
                    // (etex.ch:5404), which is what the identity test uses.
                    | Meaning::Primitive(Primitive::Mutoglue)
                    | Meaning::Primitive(Primitive::Gluetomu)
                    // A dimension expression is a width, not a glue, but its
                    // `mu` mismatch and following plus/minus are scanned here
                    // (`scan_glue`, tex.web:9083).
                    | Meaning::Primitive(Primitive::Dimexpr)
            );
            if glue_internal {
                let level = if mu { Level::Mu } else { Level::Glue };
                match self.internal_of(token.0, token.1, level) {
                    Some(Value::Glue(mut g) | Value::MuGlue(mut g)) => {
                        if negative {
                            g.width = -g.width;
                            g.stretch = -g.stretch;
                            g.shrink = -g.shrink;
                            // Negating copies the specification (`new_spec`).
                            self.glue_id = self.eqtb.fresh_glue_id();
                        }
                        return g;
                    }
                    Some(Value::Dimen(v)) => {
                        if mu {
                            self.diag(DiagnosticKind::IncompatibleGlueUnits);
                        }
                        let width = if negative { -v } else { v };
                        let mut glue = Glue {
                            width,
                            ..Glue::default()
                        };
                        if self.scan_keyword(b"plus") {
                            let (v, order) = self.scan_dimen_order(true, mu);
                            glue.stretch = v;
                            glue.stretch_order = order;
                        }
                        if self.scan_keyword(b"minus") {
                            let (v, order) = self.scan_dimen_order(true, mu);
                            glue.shrink = v;
                            glue.shrink_order = order;
                        }
                        self.glue_id = self.eqtb.fresh_glue_id();
                        return glue;
                    }
                    _ => {}
                }
            }
        }
        // Not a register: put the sign and the value back for scan_dimen,
        // which is where the width comes from.
        signs.push(token);
        self.push_back_all(signs);
        let mut glue = Glue {
            width: self.scan_dimen_order(false, mu).0,
            ..Glue::default()
        };
        if self.scan_keyword(b"plus") {
            let (v, order) = self.scan_dimen_order(true, mu);
            glue.stretch = v;
            glue.stretch_order = order;
        }
        if self.scan_keyword(b"minus") {
            let (v, order) = self.scan_dimen_order(true, mu);
            glue.shrink = v;
            glue.shrink_order = order;
        }
        self.glue_id = self.eqtb.fresh_glue_id();
        glue
    }

    /// `@<Scan an optional space@>` (`tex.web:8746`): one space token after a
    /// number is not part of it.  TeX reads it with `get_x_token`, so a macro
    /// that expands to a space ends the number too.
    fn skip_optional_space(&mut self) {
        if let Some((token, span)) = self.next_expanded_spanned() {
            if !self.is_blank(&token) {
                self.push_back((token, span));
            }
        }
    }

    /// The unit after a dimension (`tex.web:9013`).
    fn scan_unit(&mut self, infinity: bool, mu: bool) -> (Unit, bool) {
        // `@<Scan for fil units@>` (tex.web:8930): only glue stretch and
        // shrink may be infinite, and a fourth `l` is clamped to `filll`.
        if infinity && self.scan_keyword(b"fil") {
            let mut order = 1u8;
            while self.scan_keyword(b"l") {
                if order == 3 {
                    self.diag(DiagnosticKind::IllegalUnitFilll);
                } else {
                    order += 1;
                }
            }
            return (Unit::Fil(order), false);
        }
        // `@<Scan for units that are internal dimensions@>` (tex.web:8963):
        // any internal quantity is a unit, so `\vskip 2\p@` is twice the
        // value of `\p@`.  An integer register is not scaled here: TeX's
        // `scan_something_internal(dimen_val)` leaves an integer at its raw
        // value, which is a number of scaled points (tex.web:8982), so
        // `5\count0` is five times the count's value in sp.
        if let Some((token, span)) = self.next_expanded_nonspace() {
            let internal = match token {
                Token::Cs(cs) => self.is_internal(cs),
                _ => false,
            };
            if internal {
                let level = if mu { Level::Mu } else { Level::Dimen };
                if let Some(value) = self.internal_of(token, span, level) {
                    let unit = match value {
                        Value::Dimen(v) | Value::Int(v) => i64::from(v),
                        Value::Glue(g) | Value::MuGlue(g) => i64::from(g.width),
                        Value::Ident(_) | Value::Tokens(_) => 0,
                    };
                    return (
                        Unit::Internal {
                            size: unit,
                            space: false,
                        },
                        false,
                    );
                }
            } else {
                self.push_back((token, span));
            }
        }
        // `em` and `ex` (tex.web:8977): the quad and the x-height of the
        // current font.  They are looked for after the internal dimensions
        // and before `mu`, and a mu scan skips them entirely (`if mu then
        // goto not_found`), because a mu is not a font dimension.
        if !mu {
            if self.scan_keyword(b"em") {
                return (
                    Unit::Internal {
                        size: self.font_quad(),
                        space: true,
                    },
                    false,
                );
            }
            if self.scan_keyword(b"ex") {
                return (
                    Unit::Internal {
                        size: self.font_x_height(),
                        space: true,
                    },
                    false,
                );
            }
        }
        // `@<Scan for mu units@>` (tex.web:8969): only a muglue scan knows
        // the unit, and one mu is stored as one unit of 65536, which is what
        // makes 1mu print as "1.0mu".
        if mu && self.scan_keyword(b"mu") {
            return (Unit::Ratio(1, 1), false);
        }
        let mut true_unit = false;
        if !mu && self.scan_keyword(b"true") {
            true_unit = true;
        }
        for (kw, ratio) in [
            (&b"pt"[..], (1, 1)),
            (&b"in"[..], (7227, 100)),
            (&b"pc"[..], (12, 1)),
            (&b"cm"[..], (7227, 254)),
            (&b"mm"[..], (7227, 2540)),
            (&b"bp"[..], (7227, 7200)),
            (&b"dd"[..], (1238, 1157)),
            (&b"cc"[..], (14856, 1157)),
        ] {
            if self.scan_keyword(kw) {
                return (Unit::Ratio(ratio.0, ratio.1), true_unit);
            }
        }
        if self.scan_keyword(b"sp") {
            return (Unit::Sp, true_unit);
        }
        // The scan knows which kind of measure it is after, and names it
        // (tex.web:8973).
        self.diag(if mu {
            DiagnosticKind::IllegalMuUnit
        } else {
            DiagnosticKind::IllegalUnit
        });
        (Unit::Ratio(1, 1), true_unit)
    }

    /// `quad(cur_font)` (`tex.web:8977`): the em width of the current font,
    /// which is its sixth parameter.  The null font has seven zero
    /// parameters, so `1em` before a font is chosen is `0pt`.
    fn font_quad(&self) -> i64 {
        self.font_param(5)
    }

    /// `x_height(cur_font)`: the fifth parameter.
    fn font_x_height(&self) -> i64 {
        self.font_param(4)
    }

    /// One of the seven font parameters, zero when the font has fewer.
    fn font_param(&self, slot: usize) -> i64 {
        let font = self.eqtb.font(self.eqtb.cur_font());
        i64::from(font.params.get(slot).copied().unwrap_or(0))
    }

    /// scan_keyword (`tex.web:8239`): match a keyword made of characters,
    /// case-insensitively, and put it back if it does not match.
    ///
    /// TeX reads each character with `get_x_token`, so a macro or a
    /// conditional between two of them is expanded and the keyword can be
    /// split across it: `5fil\ifdim...\fi lll` is the unit `filll`
    /// (tex.web:8246).  The test is on the character code, not the catcode,
    /// which is why trip's `plUs` is `plus` even though `U` is a parameter
    /// character there (tex.web:8248).
    pub fn scan_keyword(&mut self, kw: &[u8]) -> bool {
        let mut read: Vec<Spanned> = Vec::with_capacity(kw.len());
        for k in kw {
            let mut next = self.next_expanded_spanned();
            // A space before the first character is skipped, not put back
            // (tex.web:8252).
            while read.is_empty() {
                match next {
                    Some((Token::Char(' ', _), _)) => next = self.next_expanded_spanned(),
                    _ => break,
                }
            }
            let Some((t, sp)) = next else {
                break;
            };
            match t {
                Token::Char(c, _) if c.to_ascii_lowercase() == char::from(*k) => { read.push((t, sp)) }
                _ => {
                    self.push_back((t, sp));
                    break;
                }
            }
        }
        if read.len() == kw.len() {
            return true;
        }
        self.push_back_all(read);
        false
    }

    /// `scan_register_num` (pdftex.web:39416): a register number.  Out of
    /// range is reported and becomes zero, as `scan_eight_bit_int` does
    /// (tex.web:8618).
    ///
    /// The range is `max_reg_num`: 255 in compatibility mode and 32767 in
    /// extended mode, which is the one this engine implements.
    pub fn scan_register(&mut self) -> u16 {
        let n = self.scan_int();
        if !(0..REGISTERS as i32).contains(&n) {
            self.diag(DiagnosticKind::BadRegisterCode(n));
            return 0;
        }
        n as u16
    }

    /// `scan_four_bit_int` (`tex.web:8643`) or, under the Unicode engines,
    /// XeTeX's `scan_math_fam_int` (xetex.web:10348): a math family number.
    /// Out of range is reported and becomes zero, as in TeX.
    pub fn scan_math_family(&mut self) -> u8 {
        let n = self.scan_int();
        let limit = if self.lexer.personality().is_unicode() {
            256
        } else {
            16
        };
        if !(0..limit).contains(&n) {
            self.diag(DiagnosticKind::BadNumber(n));
            return 0;
        }
        n as u8
    }

    /// The identifier of a font: the one `\font` defined, or `\nullfont`
    /// for the null font (`font_id_text`, `tex.web:5507`).
    fn font_identifier(&mut self, f: u16) -> Cs {
        match self.eqtb.font(f).id {
            Some(cs) => cs,
            None => self.lexer.interner_mut().intern_multi(b"nullfont"),
        }
    }

    /// `scan_font_ident` (`tex.web:11210`): a control sequence whose meaning
    /// is a font.  Anything else is reported, put back, and becomes the null
    /// font.
    ///
    /// A math font is a font identifier too: `def_family` scans a family and
    /// reads the table, so `\fontdimen2\textfont2` names the font in that
    /// slot.
    pub fn scan_font_ident(&mut self) -> u16 {
        let Some((token, span)) = self.next_expanded_nonspace() else {
            self.diag(DiagnosticKind::MissingFontIdentifier);
            return 0;
        };
        if let Token::Cs(cs) = token {
            match self.eqtb.get(cs) {
                Meaning::Font(f) => return f,
                // `def_font` is \font itself: where a font is expected it
                // means the current one (`tex.web:11233`).
                Meaning::Primitive(Primitive::Font) => return self.eqtb.cur_font(),
                Meaning::Primitive(p) => {
                    if let Some(size) = p.math_size() {
                        let family = self.scan_math_family();
                        return self.eqtb.math_font(size, family);
                    }
                }
                _ => {}
            }
        }
        self.push_back((token, span));
        self.diag_at(DiagnosticKind::MissingFontIdentifier, span);
        0
    }

    /// `find_font_dimen` (`tex.web:11254`): the font and the parameter slot a
    /// `\fontdimen` operand names.
    ///
    /// `None` is TeX's dummy slot: the parameter is out of range and has been
    /// reported.  Only the last font loaded may be given more parameters;
    /// every other font reports how many it has.  The growth happens even when
    /// the caller only reads, because `find_font_dimen` does not know.
    pub fn find_font_dimen(&mut self) -> Option<(u16, usize)> {
        let n = self.scan_int();
        let f = self.scan_font_ident();
        let count = self.eqtb.font(f).params.len();
        let is_last = usize::from(f) + 1 == self.eqtb.font_count();
        if n <= 0 || (n as usize > count && !is_last) {
            let name = String::from_utf8_lossy(&self.eqtb.font(f).name).into_owned();
            self.diag(DiagnosticKind::FontDimenOutOfRange {
                name,
                params: count,
            });
            return None;
        }
        if n as usize > count {
            self.eqtb.font_mut(f).params.resize(n as usize, 0);
        }
        Some((f, n as usize - 1))
    }

    /// One of the five code tables (`@<Fetch a character code from some
    /// table@>`, `tex.web:8360`): the character number is scanned first.
    fn code_value(&mut self, kind: Code) -> Value {
        let n = self.scan_int();
        let ch = self.char_code(n);
        if self.lexer.personality() == Personality::XeTeX {
            // The math and delimiter tables are keyed by the scalar there
            // (xetex.web:5654), and the old primitives read them through the
            // fifteen-bit and 27-bit views the reference reports.
            match kind {
                Code::Math => {
                    return Value::Int(self.narrow_math_value(
                        self.eqtb.wide_math_code(u32::from(ch)),
                    ));
                }
                Code::Delimiter => {
                    // XeTeX's `del_code` is a signed integer: `-1` is the
                    // "no delimiter" default (xetex.web:6194), while the
                    // extended-delimiter flag sits at `0x40000000`
                    // (xetex.web:9852).
                    let wide = self.eqtb.wide_del_code(u32::from(ch)) as i32;
                    if wide >= 0x4000_0000 {
                        self.diag(DiagnosticKind::ExtendedDelimiter);
                        return Value::Int(0);
                    }
                    return Value::Int(wide);
                }
                _ => {}
            }
        }
        // Below 256 this reads the dense table; under xetex a scalar above it
        // reads the sparse part that `\lccode` fills (xetex.web:5654).
        Value::Int(self.eqtb.code_at(kind, u32::from(ch)))
    }

    /// The fifteen-bit view of a wide math code, or ACTIVE for an active one.
    /// XeTeX reports a code that does not fit and reads zero
    /// (xetex.web:9838-9849).
    fn narrow_math_value(&mut self, wide: u32) -> i32 {
        if wide == ACTIVE_MATH_CHAR {
            return 0x8000;
        }
        let family = (wide >> 24) & 0xFF;
        let scalar = wide & CHAR_FIELD;
        if family > 15 || scalar > 255 {
            self.diag(DiagnosticKind::ExtendedMathchar);
            return 0;
        }
        let class = (wide >> 21) & 0x07;
        (class * 0x1000 + family * 0x100 + scalar) as i32
    }

    /// A character code: `scan_char_num` (`tex.web:8629`).  Out of range is
    /// reported and becomes zero, as in TeX.
    /// `<Scan a character code>` (tex.web:8670): 0..=255 under `pdftex`,
    /// and every Unicode scalar under `xetex` (xetex.web uses
    /// `biggest_usv`).  An illegal value is reported and becomes the null
    /// character, which is what TeX stores.
    pub fn char_code(&mut self, n: i32) -> char {
        let max = if self.lexer.personality().is_unicode() {
            0x10FFFF
        } else {
            255
        };
        match u32::try_from(n).ok().filter(|&v| v <= max).and_then(char::from_u32) {
            Some(ch) => ch,
            None => {
                self.diag(DiagnosticKind::BadCharacterCode(n));
                '\0'
            }
        }
    }

    /// The character code of a single-character control sequence: what
    /// `` `\cs `` asks for (tex.web:8732, xetex.web:8746).
    ///
    /// A control symbol is one BMP scalar.  XeTeX also accepts a hashed name
    /// that is exactly one non-BMP scalar: its string is one surrogate pair,
    /// which `scan_alphabetic` turns back into the scalar.  Any other hashed
    /// name is not a character.
    fn single_char(&self, cs: Cs) -> Option<u32> {
        let name = self.lexer.interner().name(cs);
        let code = prelum_input::name_code(name)?;
        if !self.lexer.personality().is_unicode() {
            return u8::try_from(code).ok().map(u32::from);
        }
        match self.lexer.interner().kind(cs) {
            // A control symbol or an active character: TeX's
            // `cur_tok<cs_token_flag+single_base` branch, which subtracts
            // `active_base` for an active character (tex.web:8736).
            Some(prelum_input::NameKind::Single | prelum_input::NameKind::Active) => Some(code),
            Some(prelum_input::NameKind::Multi) if code > 0xFFFF => Some(code),
            _ => None,
        }
    }

    // ------------------------------------------------------------
    // Conditionals
    // ------------------------------------------------------------

    /// Conditionals open and not yet closed.
    #[must_use]
    pub fn conditional_depth(&self) -> usize {
        self.cond.len()
    }

    /// The lines `\showifs` prints: each open conditional, innermost first.
    #[must_use]
    pub fn if_stack_lines(&self) -> Vec<String> {
        if self.cond.is_empty() {
            return vec!["### no active conditionals".to_string()];
        }
        let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
        let mut out = Vec::new();
        for i in (0..self.cond.len()).rev() {
            let (p, unless) = self.cond_kind[i];
            let mut line = format!("### level {}: ", i + 1);
            if unless {
                line.push(esc);
                line.push_str("unless");
            }
            line.push(esc);
            line.push_str(&String::from_utf8_lossy(p.name()));
            if self.cond_else[i] {
                line.push_str("\\else");
            }
            line.push_str(&format!(" entered on line {}", self.cond_line[i]));
            out.push(line);
        }
        out
    }

    /// `\unless` (etex.ch:4743): read the next token with `get_token` and,
    /// if it is a conditional that can be negated, perform it with its
    /// result reversed.
    ///
    /// TeX adds `unless_code` to that conditional's own command code, so the
    /// negation travels with the token.  A flag meaning "the next
    /// conditional" is not the same thing: the scan of the conditional's
    /// operands expands macros, and a conditional expanded there would take
    /// the flag.  `\reverse_if:N \if_int_compare:w` in expl3's
    /// `\__int_compare:nnN` is exactly that -- the `\if_int_compare:w` of
    /// the comparison is read after the operand scan has run
    /// `\__int_compare_error:`'s own `\if_int_compare:w`, which took the
    /// flag and left the comparison inverted.  That turned every `<`
    /// comparison into `<=`, and the `<=` variant then scanned for a `<`
    /// followed by `=` that the text did not contain.
    fn unless(&mut self) {
        let Some((token, span)) = self.next_spanned() else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        // `\ifcase` cannot be negated (etex.ch:4747).
        let negatable = match token {
            Token::Cs(cs) => matches!(
                self.eqtb.get(cs),
                Meaning::Primitive(
                    Primitive::If
                        | Primitive::Ifcat
                        | Primitive::Ifx
                        | Primitive::Ifdefined
                        | Primitive::Ifcsname
                        | Primitive::Iffontchar
                        | Primitive::Ifincsname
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
                        | Primitive::Iftrue
                        | Primitive::Iffalse
                        | Primitive::Ifcondition
                )
            ),
            _ => false,
        };
        let Token::Cs(cs) = token else {
            self.diag_at(DiagnosticKind::UnlessNotConditional, span);
            self.push_back((token, span));
            return;
        };
        let Meaning::Primitive(p) = self.eqtb.get(cs) else {
            self.diag_at(DiagnosticKind::UnlessNotConditional, span);
            self.push_back((token, span));
            return;
        };
        if !negatable {
            self.diag_at(DiagnosticKind::UnlessNotConditional, span);
            self.push_back((token, span));
            return;
        }
        self.unless_next = true;
        if self.eqtb.int_par(IntPar::TracingIfs) > 0
            && self.eqtb.int_par(IntPar::TracingCommands) > 1
        {
            let line = self.lexer.line();
            self.trace_conditional(true, p, true, self.cond.len() + 1, line);
        }
        if self.eqtb.int_par(IntPar::TracingCommands) > 1
            && self.eqtb.int_par(IntPar::TracingIfs) <= 0
        {
            let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
            let name = String::from_utf8_lossy(p.name());
            let prefix = self.trace_prefix();
            self.trace_line(&format!("{{{prefix}{esc}unless{esc}{name}}}"));
        }
        self.conditional(p, token, span);
    }

    fn conditional(&mut self, p: Primitive, token: Token, span: SourceSpan) {
        // LuaTeX's `\ifcondition` is a no-op flagged as an if-test: the
        // following macro expands to the real conditional.  It pushes no
        // condition stack entry itself, but branch skipping counts it as
        // one (`is_if`).
        if p == Primitive::Ifcondition {
            self.unless_next = false;
            self.unless_at = None;
            return;
        }
        self.pending_if = Some(p);
        match p {
            // The condition is pushed *before* its operands are scanned, as
            // TeX does (@<Push the condition stack@>, tex.web:9725), so a
            // delimiter that a scanner meets mid-condition is recognised as
            // this conditional's own.
            // \if and \ifcat read both operands with get_x_token
            // (tex.web:9827), so a macro is expanded before it is compared.
            Primitive::If => {
                let at = self.push_cond();
                self.do_if(true, at);
            }
            Primitive::Ifcat => {
                let at = self.push_cond();
                self.do_if(false, at);
            }
            Primitive::Ifx => {
                let at = self.push_cond();
                self.do_ifx(at);
            }
            // `\ifdefined` (e-TeX): the next token, read unexpanded, is a
            // defined control sequence.  A character is always defined.
            Primitive::Ifdefined => {
                let at = self.push_cond();
                let defined = match self.next_token() {
                    Some(Token::Cs(cs)) => !matches!(self.eqtb.get(cs), Meaning::Undefined),
                    Some(_) => true,
                    None => false,
                };
                self.condition(at, defined);
            }
            // `\ifeof<n>` (tex.web:10036): no stream, or every line read.
            Primitive::Ifeof => {
                let at = self.push_cond();
                let n = self.scan_int();
                let eof = match usize::try_from(n) {
                    Ok(n) if n < 16 => self.is_eof(n),
                    _ => true,
                };
                self.condition(at, eof);
            }
            // `\ifcsname` (e-TeX): build the name the way `\csname` does,
            // but only ask whether it was defined -- the name is not made
            // `\relax` and does not appear in the eqtb because of the test.
            Primitive::Ifcsname => {
                let at = self.push_cond();
                let suppress = self.eqtb.int_par(IntPar::SuppressIfcsnameError) != 0;
                let name = if suppress {
                    self.scan_csname_suppressed()
                } else {
                    Some(self.scan_csname())
                };
                let mut last_cs = None;
                let defined = match name {
                    Some(name) => {
                        let unicode = self.lexer.personality().is_unicode();
                        let cs = self.lexer.interner_mut().intern_text(&name, unicode);
                        last_cs = Some(cs);
                        !matches!(self.eqtb.get(cs), Meaning::Undefined)
                    }
                    None => false,
                };
                self.last_named_cs = last_cs;
                self.condition(at, defined);
            }
            // `\iffontchar` (etex.ch:3444): a font identifier and a
            // character code; true when the font has that character, which
            // is the test `\fontcharwd` makes by reading zero.
            Primitive::Iffontchar => {
                let at = self.push_cond();
                let f = self.scan_font_ident();
                let n = self.scan_int();
                let ch = self.char_code(n);
                let present = self.eqtb.font(f).metrics.as_ref().is_some_and(|metrics| {
                    let code = match metrics {
                        FontMetrics::Tfm(_) => u16::try_from(u32::from(ch)).ok(),
                        FontMetrics::OpenType(otf) => otf.glyph(ch),
                    };
                    code.is_some_and(|code| metrics.metrics().char_exists(code))
                });
                self.condition(at, present);
            }
            Primitive::Ifnum => {
                let at = self.push_cond();
                self.do_ifnum(at, false);
            }
            Primitive::Ifdim => {
                let at = self.push_cond();
                self.do_ifdim(at, false);
            }
            // \ifvoid, \ifhbox and \ifvbox read a box number and test what
            // is in the register (tex.web:10036).
            Primitive::Ifvoid | Primitive::Ifhbox | Primitive::Ifvbox => {
                let at = self.push_cond();
                let n = self.scan_register();
                let ok = match self.eqtb.box_register(n) {
                    None => matches!(p, Primitive::Ifvoid),
                    Some(Node::HList(_)) => matches!(p, Primitive::Ifhbox),
                    Some(Node::VList(_)) => matches!(p, Primitive::Ifvbox),
                    Some(_) => false,
                };
                self.condition(at, ok);
            }
            // The parity of the low bit, so -1 is odd as well as 1.
            Primitive::Ifodd => {
                let at = self.push_cond();
                let v = self.scan_int();
                self.condition(at, v & 1 == 1);
            }
            // `\ifincsname` (pdftex.web:38723): true while the tokens of a
            // `\csname` name are being read.
            Primitive::Ifincsname => {
                let at = self.push_cond();
                self.condition(at, self.in_csname);
            }
            // The absolute comparisons (pdftex web, line 38724): both operands are
            // magnitudes, then the relation.
            Primitive::Ifpdfabsnum | Primitive::Ifabsnum => {
                let at = self.push_cond();
                self.do_ifnum(at, true);
            }
            Primitive::Ifpdfabsdim | Primitive::Ifabsdim => {
                let at = self.push_cond();
                self.do_ifdim(at, true);
            }
            // `\ifpdfprimitive` and XeTeX's `\ifprimitive`: the next
            // control sequence, read unexpanded, is a primitive under its
            // own name (pdftex web, line 38626).
            Primitive::Ifpdfprimitive | Primitive::Ifprimitive => {
                let at = self.push_cond();
                let primitive = match self.next_token() {
                    Some(Token::Cs(cs)) => self.is_primitive_name(cs),
                    _ => false,
                };
                self.condition(at, primitive);
            }
            // The four mode tests (`tex.web:9885`): `\ifvmode` and `\ifhmode`
            // ask what kind of list is open, and `\ifinner` asks whether it
            // is the inside of a box.  TeX compares `abs(mode)`, which is
            // why the inner modes answer their outer test too.  There is no
            // math mode yet, so `\ifmmode` is always false.
            Primitive::Ifvmode | Primitive::Ifhmode | Primitive::Ifmmode | Primitive::Ifinner => {
                let at = self.push_cond();
                let mode = self.mode;
                let taken = match p {
                    Primitive::Ifvmode => {
                        matches!(mode, Mode::Vertical | Mode::InternalVertical)
                    }
                    Primitive::Ifhmode => mode.is_horizontal(),
                    Primitive::Ifmmode => mode == Mode::Math,
                    _ => match mode {
                        Mode::InternalVertical | Mode::RestrictedHorizontal => true,
                        // Inline math is `-mmode` in TeX; display math is
                        // `+mmode` (tex.web:21691, 21772, 9762).
                        Mode::Math => !self.display_math,
                        _ => false,
                    },
                };
                self.condition(at, taken);
            }
            Primitive::Ifcase => self.do_ifcase(),
            Primitive::Or => self.do_or(token, span),
            // \iftrue and \iffalse scan nothing, so they go through the
            // same recording as the rest: that is what lets \unless invert
            // them.
            Primitive::Iftrue => {
                let at = self.push_cond();
                self.condition(at, true);
            }
            Primitive::Iffalse => {
                let at = self.push_cond();
                self.condition(at, false);
            }
            Primitive::Else => self.do_else(token, span),
            Primitive::Fi => self.do_fi(token, span),
            _ => unreachable!("not a conditional"),
        }
    }

    /// `\if` compares character codes, `\ifcat` command codes
    /// (tex.web:9826).  Both read with `get_x_token`, so the operands are
    /// expanded, and a non-character becomes one fixed value (relax, 256):
    /// two control sequences are equal to each other under `\if`.
    fn do_if(&mut self, compare_chars: bool, at: usize) {
        let (a, a_frozen) = self.next_expanded_with_frozen();
        let (b, b_frozen) = self.next_expanded_with_frozen();
        let (cmd_a, chr_a) = self.classify_if_operand(a, a_frozen);
        let (cmd_b, chr_b) = self.classify_if_operand(b, b_frozen);
        self.condition(
            at,
            if compare_chars {
                chr_a == chr_b
            } else {
                cmd_a == cmd_b
            },
        );
    }

    /// TeX's `get_x_token_or_active_char` (tex.web:9820) together with
    /// `@<Get the next token, suppressing expansion@>` (tex.web:7510).
    ///
    /// A `\noexpand` marker only turns a token into `(relax, no_expand_flag)`
    /// when its command code is above `max_command` -- macros, undefined
    /// control sequences and expandable primitives.  A control sequence
    /// `\let` to a character stays that character (`\futurelet` onto `{`
    /// keeps `\l_peek_token` a `begin_group`), and an active character whose
    /// meaning is such a control sequence keeps the character it denotes.
    /// The frozen active character with a macro or undefined meaning is the
    /// case the flag exists for: `\ifcat\noexpand~a` sees category 13.
    fn classify_if_operand(&mut self, token: Option<Token>, frozen: bool) -> (Option<Catcode>, i32) {
        if !frozen {
            return self.classify(token);
        }
        let Some(token) = token else {
            return (None, 256);
        };
        let token = self.active_to_cs(token);
        match token {
            Token::Char(c, cat) => (Some(cat), c as i32),
            Token::Cs(cs) => {
                if let Meaning::CharToken { ch, cat } = self.eqtb.get(cs) {
                    return (Some(cat), ch as i32);
                }
                if self.lexer.interner().kind(cs) == Some(prelum_input::NameKind::Active) {
                    let name = self.lexer.interner().name(cs);
                    let ch = std::str::from_utf8(name)
                        .ok()
                        .and_then(|s| s.chars().next())
                        .map_or(0, |c| c as i32);
                    (Some(Catcode::Active), ch)
                } else {
                    (None, 256)
                }
            }
            _ => (None, 256),
        }
    }

    /// The (command, character) pair `\if` and `\ifcat` compare.  A token
    /// that is not a character is `(relax, 256)` (`tex.web:9828`), so two
    /// control sequences are equal to each other under `\if`.
    ///
    /// A control sequence that `\let` bound to a character *is* a
    /// character: its eqtb entry carries the catcode and the code, which is
    /// what `get_x_token` hands the test (tex.web:9826).  A `\chardef`
    /// control sequence is not: its command code is `char_given`, well past
    /// `active_char` (tex.web:4148).
    fn classify(&self, token: Option<Token>) -> (Option<Catcode>, i32) {
        match token {
            Some(Token::Char(c, cat)) => (Some(cat), c as i32),
            Some(Token::Cs(cs)) => match self.eqtb.get(cs) {
                Meaning::CharToken { ch, cat } => (Some(cat), ch as i32),
                _ => (None, 256),
            },
            _ => (None, 256),
        }
    }

    fn do_ifx(&mut self, at: usize) {
        // get_token, not next_nonspace: a space after a character operand is
        // a token, because the lexer has left skip_blanks (tex.web:7299).
        let a = self.ifx_operand();
        let b = self.ifx_operand();
        let equal = match (a, b) {
            (Some(a), Some(b)) => self.same_operand(a, b),
            _ => false,
        };
        self.condition(at, equal);
    }

    /// One `\ifx` operand: the token and whether a `\noexpand` marker
    /// turned it into the special `\relax` (`@<Get the next token,
    /// suppressing expansion@>`, tex.web:7510).
    ///
    /// A marker only does that to a token `expand` would have acted on; a
    /// `\relax` keeps its meaning, which is why `\ifx\noexpand\relax\relax`
    /// is true and `\ifx\noexpand\a\a` is false.
    fn ifx_operand(&mut self) -> Option<(Token, bool)> {
        let (token, _, frozen) = self.next_raw()?;
        // An active character is a control sequence in disguise: `\ifx`
        // compares the meaning its eqtb entry holds (`~` in LaTeX is a
        // protected macro), not the character token itself (tex.web:7395).
        let token = self.active_to_cs(token);
        let frozen = frozen && self.would_expand_token(token);
        Some((token, frozen))
    }

    /// Whether `expand` would have acted on this token.  An active character
    /// is a control sequence in disguise, so a `\noexpand` marker freezes it
    /// the same way (tex.web:7302, 9821).
    fn would_expand_token(&mut self, token: Token) -> bool {
        match token {
            Token::Cs(cs) => self.would_expand(cs),
            Token::Char(c, Catcode::Active) => {
                let cs = self.lexer.interner_mut().intern_active(u32::from(c));
                self.would_expand(cs)
            }
            _ => false,
        }
    }

    /// Two operands of `\ifx` are equal when they are the same token, and
    /// the two special `\relax`es are equal whatever they were made from.
    fn same_operand(&self, (a, a_frozen): (Token, bool), (b, b_frozen): (Token, bool)) -> bool {
        match (a_frozen, b_frozen) {
            (true, true) => true,
            (true, false) | (false, true) => false,
            (false, false) => self.same_meaning(a, b),
        }
    }

    fn do_ifnum(&mut self, at: usize, absolute: bool) {
        let mut a = self.scan_int();
        let rel = self.next_nonblank_noncall();
        let mut b = self.scan_int();
        if absolute {
            a = a.saturating_abs();
            b = b.saturating_abs();
        }
        let equal = match rel {
            Some(Token::Char(op, _)) => match op {
                '<' => a < b,
                '>' => a > b,
                '=' => a == b,
                _ => false,
            },
            _ => false,
        };
        self.condition(at, equal);
    }

    fn do_ifdim(&mut self, at: usize, absolute: bool) {
        let mut a = self.scan_dimen();
        let rel = self.next_nonblank_noncall();
        let mut b = self.scan_dimen();
        if absolute {
            a = a.saturating_abs();
            b = b.saturating_abs();
        }
        let equal = match rel {
            Some(Token::Char(op, _)) => match op {
                '<' => a < b,
                '>' => a > b,
                '=' => a == b,
                _ => false,
            },
            _ => false,
        };
        self.condition(at, equal);
    }

    /// Whether the meaning under `cs` is the primitive bound under that same
    /// name: an alias, a macro or an undefined name is not.
    fn is_primitive_name(&self, cs: Cs) -> bool {
        let name = self.lexer.interner().name(cs);
        match self.eqtb.get(cs) {
            Meaning::Primitive(p) => p.name() == name,
            Meaning::IntPar(p) => p.name() == name,
            Meaning::DimenPar(p) => p.name() == name,
            Meaning::GluePar(p) => p.name() == name,
            Meaning::ToksPar(p) => p.name() == name,
            Meaning::Relax => name == b"relax",
            _ => false,
        }
    }

    /// `\ifcase` (`tex.web:9875`): skip whole cases until the selected one.
    /// A negative or too-large value selects the `\else` branch, and a
    /// `\fi` before the case is reached ends the conditional.
    fn do_ifcase(&mut self) {
        let at = self.push_cond();
        let mut remaining = self.scan_int();
        // `if tracing_commands>1` prints the number before the cases are
        // skipped (tex.web:9876).
        if self.eqtb.int_par(IntPar::TracingCommands) > 1 {
            self.trace_bare(&format!("{{case {remaining}}}"));
        }
        // The number scan expands macros, so it may have left a conditional
        // of its own open above this one; see `push_cond`.  The guard in
        // `insert_relax` can also have dropped this one altogether.
        if at >= self.cond.len() {
            return;
        }
        self.truncate_cond(at + 1);
        while remaining != 0 {
            match self.pass_text() {
                Some(Delim::Or) => remaining -= 1,
                // The `\else` starts the default branch, which executes.
                Some(Delim::Else) => {
                    self.cond[at] = Cond::Case;
                    self.cond_else[at] = true;
                    return;
                }
                Some(Delim::Fi) => {
                    self.truncate_cond(at);
                    return;
                }
                None => {
                    self.truncate_cond(at);
                    self.diag(DiagnosticKind::UnbalancedConditional);
                    return;
                }
            }
        }
        self.cond[at] = Cond::Case;
    }

    /// `\or` (`tex.web:9901`): only meaningful in an `\ifcase` branch, where
    /// it ends the case that is executing.
    fn do_or(&mut self, token: Token, span: SourceSpan) {
        // A delimiter that reaches a conditional which is no longer being
        // scanned is progress: whatever `insert_relax` recorded before
        // cannot repeat, and leaving the record in place would make the
        // next `\else` at this depth look like a repeat of that one.
        if !matches!(self.cond.last(), Some(Cond::Pending)) {
            self.relax_guard = None;
        }
        match self.cond.last() {
            Some(Cond::Pending) => self.insert_relax(token, span),
            Some(Cond::Case) => {
                if self.eqtb.int_par(IntPar::TracingIfs) > 0
                    && self.eqtb.int_par(IntPar::TracingCommands) <= 1
                {
                    self.trace_conditional_delimiter(Delim::Or);
                }
                self.skip_to_fi();
            }
            Some(Cond::True | Cond::Skipping) | None => {
                self.diag(DiagnosticKind::UnbalancedConditional);
            }
        }
    }

    /// `pass_text` (`tex.web:9659`): skip tokens until `\or`, `\else` or
    /// `\fi` at this conditional's own level.  A nested conditional is
    /// skipped whole, `\fi` included.
    fn pass_text(&mut self) -> Option<Delim> {
        let saved_scanner = std::mem::replace(&mut self.scanner, ScanStatus::Skipping);
        self.skip_line = self.lexer.line();
        let mut depth = 0;
        let result = loop {
            let Some((token, _)) = self.next_spanned() else {
                break None;
            };
            let Token::Cs(cs) = token else { continue };
            if self.is(cs, Primitive::Fi) {
                if depth == 0 {
                    break Some(Delim::Fi);
                }
                depth -= 1;
            } else if depth == 0 && self.is(cs, Primitive::Or) {
                break Some(Delim::Or);
            } else if depth == 0 && self.is(cs, Primitive::Else) {
                break Some(Delim::Else);
            } else if self.is_if(cs) {
                depth += 1;
            }
        };
        self.scanner = saved_scanner;
        if let Some(delim) = result {
            self.trace_conditional_delimiter(delim);
        }
        result
    }
    /// Push a conditional whose condition is still being scanned and return
    /// its place in the stack.
    ///
    /// The place, not the top of the stack, is what the condition is written
    /// to afterwards.  Scanning the operands of `\ifnum` and its relatives
    /// expands macros, and an expanded macro may begin a conditional of its
    /// own that is still open when the scan ends — `\def\a{\iftrue}\ifnum\a
    /// 1=1` is enough.  Writing to the top would then record the value on
    /// the wrong conditional and leave this one `Pending` for ever, and a
    /// `Pending` entry turns every later `\or`, `\else` and `\fi` into an
    /// `insert_relax` that never terminates.  TeX keeps the entry's address
    /// in `save_cond_ptr` for the same reason (tex.web:9723).
    fn push_cond(&mut self) -> usize {
        // A `\unless` whose conditional never reached the stack -- the
        // entry was dropped by `insert_relax` -- must not invert whatever
        // entry reuses its place.
        if self.unless_at.is_some_and(|at| at >= self.cond.len()) {
            self.unless_at = None;
        }
        let kind = self.pending_if.take().unwrap_or(Primitive::If);
        self.cond.push(Cond::Pending);
        self.cond_kind.push((kind, false));
        self.cond_else.push(false);
        self.cond_line.push(self.lexer.line());
        let at = self.cond.len() - 1;
        let unless = std::mem::take(&mut self.unless_next);
        if unless {
            self.cond_kind[at].1 = true;
            self.unless_at = Some(at);
        }
        if self.eqtb.int_par(IntPar::TracingIfs) > 0
            && self.eqtb.int_par(IntPar::TracingCommands) <= 1
        {
            let line = self.cond_line[at];
            let level = self.cond.len();
            self.trace_conditional(true, kind, unless, level, line);
        }
        at
    }

    /// The random state, made on first use with pdfTeX's initial table for
    /// seed zero.  The engine never reads the host clock; a host or document
    /// that wants another stream asks for it with `\pdfsetrandomseed`.
    fn randoms_mut(&mut self) -> &mut Randoms {
        self.randoms.get_or_insert_with(|| Randoms::new(0))
    }

    /// `\pdfsetrandomseed`: a new seed and a fresh table.
    pub fn set_random_seed(&mut self, seed: i32) {
        self.randoms = Some(Randoms::new(seed));
    }

    /// `\pdfuniformdeviate`: one random value in the range of the operand.
    fn uniform_deviate(&mut self) {
        let x = self.scan_int();
        let value = self.randoms_mut().uniform(x);
        let span = self.lexer.span();
        self.push_back_all(string_tokens(&print_int(value), span));
    }

    /// `\pdfresettimer`: the base `\pdfelapsedtime` measures from.
    pub fn reset_timer(&mut self) {
        self.timer_start = Some(std::time::Instant::now());
    }

    /// The scaled seconds `\pdfelapsedtime` reports, starting the timer on
    /// first read.  A fresh engine therefore reads zero until a reset or the
    /// first read establishes the base.
    fn elapsed_time(&mut self) -> i32 {
        let start = *self.timer_start.get_or_insert_with(std::time::Instant::now);
        let nanos = start.elapsed().as_nanos();
        (nanos * 65_536 / 1_000_000_000).min(i32::MAX as u128) as i32
    }

    /// Cut the conditional stack to `n`, with the data that belongs to it.
    fn truncate_cond(&mut self, n: usize) {
        self.cond.truncate(n);
        self.cond_kind.truncate(n);
        self.cond_else.truncate(n);
        self.cond_line.truncate(n);
        for frame in &mut self.file_frames {
            if frame.if_mark > n {
                frame.if_mark = n;
            }
        }
    }

    /// Pop the innermost conditional and its data.
    fn pop_cond(&mut self) {
        let before = self.cond.len();
        if before == 0 {
            return;
        }
        let (kind, unless) = self.cond_kind[before - 1];
        let line = self.cond_line[before - 1];
        self.cond.pop();
        self.cond_kind.pop();
        self.cond_else.pop();
        self.cond_line.pop();
        let mut changed = false;
        for frame in &mut self.file_frames {
            if frame.if_mark == before {
                frame.if_mark = before - 1;
                changed = true;
            }
        }
        let nesting = self.eqtb.int_par(IntPar::TracingNesting);
        if changed && nesting > 0 {
            let esc = crate::print::escape_char(&self.eqtb).unwrap_or('\\');
            let name = String::from_utf8_lossy(kind.name());
            let mut label = if unless {
                format!("{esc}unless{esc}{name}")
            } else {
                format!("{esc}{name}")
            };
            if line != 0 {
                label.push_str(&format!(" entered on line {line}"));
            }
            let text = format!("Warning: end of {label} of a different file");
            let context = if nesting > 1 {
                Some(self.context_entries())
            } else {
                None
            };
            self.queue_notice(Notice::Warning { text, context });
        }
    }

    /// Record the value of the condition at `at`.
    ///
    /// A conditional the operand scan left open above `at` stays on the
    /// stack: TeX keeps it too, and `skip_branch` pops one entry per `\fi`
    /// met until the skip is back at this level (tex.web:9731).  Writing to
    /// `at` rather than to the top is what `change_if_limit` does with
    /// `save_cond_ptr` (tex.web:9699).
    fn condition(&mut self, at: usize, taken: bool) {
        // The guard in `insert_relax` is for one scan of this condition's
        // operands.  The scan ends here, so the delimiter it put back will be
        // read normally: the same `\fi` seen by the next conditional is not
        // a repeat.
        self.relax_guard = None;
        // The negation belongs to this entry, not to whichever conditional
        // is recorded next: the operand scan of `\ifnum` and its relatives
        // expands macros, and one of those may run a conditional of its own
        // before this one is recorded.  expl3's
        // `\reverse_if:N \if_int_compare:w` is exactly that case.
        let unless = self.unless_at == Some(at);
        if unless {
            self.unless_at = None;
        }
        let taken = taken != unless;
        // `if tracing_commands>1 then @<Display the value of |b|@>`
        // (tex.web:9727): `{true}` or `{false}`, with no mode prefix.
        self.trace_bare(if taken { "{true}" } else { "{false}" });
        // The entry can be gone: the guard in `insert_relax` drops a
        // conditional it cannot match up, and the scanner that pushed it
        // still reports here.
        if at >= self.cond.len() {
            return;
        }
        // A conditional the operand scan left open above `at` stays: its own
        // `\fi` closes it, and `skip_branch` pops one per `\fi` until it is
        // back at this level (tex.web:9731).  TeX keeps the same entries --
        // `save_cond_ptr` is the address, not a truncated stack.
        self.cond[at] = if taken { Cond::True } else { Cond::Skipping };
        if !taken {
            self.skip_branch(at);
        }
    }

    /// Skip to the `else` of the conditional at `at` (execute the other
    /// branch) or to its `fi` (close it).
    /// `\if\iftrue abc\else d\fi` has two `\else`s, and the first one is
    /// not the one this skip is looking for.  The stack tells them apart: an
    /// entry above `at` belongs to a conditional the *operand* scan left
    /// open, so a `\fi` met now closes that one and the skip goes on
    /// (tex.web:9731).  That is how
    /// `\if:w #4 \__cs_generate_variant_loop_base:N #2 \else:` works with
    /// the nine `\fi:` the second operand leaves behind.
    fn skip_branch(&mut self, at: usize) {
        loop {
            let Some(delim) = self.pass_text() else {
                self.truncate_cond(at);
                self.diag(DiagnosticKind::UnbalancedConditional);
                return;
            };
            // An entry above `at` belongs to a conditional the operand scan
            // left open: the `\fi` met now closes that one and the skip goes
            // on (tex.web:9731).
            if self.cond.len() > at + 1 {
                if delim == Delim::Fi {
                    self.pop_cond();
                }
                continue;
            }
            match delim {
                Delim::Else => {
                    self.cond[at] = Cond::True;
                    self.cond_else[at] = true;
                    return;
                }
                Delim::Fi => {
                    self.pop_cond();
                    return;
                }
                // TeX prints "Extra \or" and keeps looking (tex.web:9737).
                Delim::Or => self.diag(DiagnosticKind::ExtraConditionalDelimiter {
                    delimiter: "\\or",
                }),
            }
        }
    }

    fn do_else(&mut self, token: Token, span: SourceSpan) {
        if !matches!(self.cond.last(), Some(Cond::Pending)) {
            self.relax_guard = None;
        }
        match self.cond.last() {
            // The condition is still being scanned: this `\else` is that
            // conditional's own, met too early by a scanner.
            Some(Cond::Pending) => self.insert_relax(token, span),
            // The branch that just ended was executed, so the other one is
            // skipped; skip_to_fi closes the conditional.  An `\ifcase`
            // behaves the same way: its `\else` is the default branch.
            Some(Cond::True | Cond::Case) => {
                if self.eqtb.int_par(IntPar::TracingIfs) > 0
                    && self.eqtb.int_par(IntPar::TracingCommands) <= 1
                {
                    self.trace_conditional_delimiter(Delim::Else);
                }
                self.skip_to_fi();
            }
            // Not reachable: a skipping conditional is consumed by
            // skip_branch, which stops at its else or its fi.
            Some(Cond::Skipping) => self.diag(DiagnosticKind::UnbalancedConditional),
            None => {
                self.diag(DiagnosticKind::ExtraConditionalDelimiter {
                    delimiter: "\\else",
                });
            }
        }
    }

    fn do_fi(&mut self, token: Token, span: SourceSpan) {
        if !matches!(self.cond.last(), Some(Cond::Pending)) {
            self.relax_guard = None;
        }
        match self.cond.last() {
            Some(Cond::Pending) => self.insert_relax(token, span),
            Some(_) => {
                if self.eqtb.int_par(IntPar::TracingIfs) > 0
                    && self.eqtb.int_par(IntPar::TracingCommands) <= 1
                {
                    self.trace_conditional_delimiter(Delim::Fi);
                }
                self.pop_cond();
            }
            None => {
                self.diag(DiagnosticKind::ExtraConditionalDelimiter {
                    delimiter: "\\fi",
                });
            }
        }
    }

    /// `insert_relax` (tex.web:9898): a conditional delimiter met while its
    /// condition is still being scanned.  TeX puts a `\relax` in front of the
    /// delimiter and lets the scanner end there; the delimiter is read again
    /// once the branch is known.  Without this, `\ifnum 1>2\else x\fi` would
    /// lose its `\else` to the scan of `2`.
    fn insert_relax(&mut self, token: Token, span: SourceSpan) {
        // TeX relies on the scanner that asked for the relax to eat it and
        // then read the delimiter again (tex.web:9898).  A scanner that does
        // not -- an expanding scan such as \edef or \message -- reads the
        // same delimiter for ever, pushing one input level each time until
        // memory runs out.  The same request twice in a row means the
        // conditional cannot be matched up at all: drop it and say so, which
        // is what TeX's error limit would do to the run.
        if self.relax_guard == Some((token, self.cond.len())) {
            self.relax_guard = None;
            self.pop_cond();
            self.diag_at(DiagnosticKind::UnbalancedConditional, span);
            return;
        }
        self.relax_guard = Some((token, self.cond.len()));
        // `insert_relax` (tex.web:7816): the delimiter goes back as
        // `backed_up`, then a `\relax` in front of it as `inserted`.  They
        // are two input levels, which is why `show_context` prints them as
        // two entries.
        self.push_back((token, span));
        self.push_tokens_as(vec![(Token::Cs(self.relax), span)], TokenListKind::Inserted);
    }

    /// Skip the branch that just ended, to its `\fi` (`@<Terminate the
    /// current conditional and skip to \.{\fi}@>`, tex.web:9901):
    /// `pass_text` until a `\fi`, then pop one entry.
    ///
    /// One entry, not necessarily the conditional this `\else` belongs to.
    /// A conditional the operand scan left open sits above it, and the first
    /// `\fi` met closes that one; the next `\fi` closes the next, and the
    /// last closes this conditional.  Popping the wrong one here made
    /// `\if n\base{n}...` run its `\else` branch as well.
    fn skip_to_fi(&mut self) {
        loop {
            match self.pass_text() {
                Some(Delim::Fi) => {
                    self.pop_cond();
                    return;
                }
                Some(_) => {}
                None => {
                    self.diag(DiagnosticKind::UnbalancedConditional);
                    return;
                }
            }
        }
    }

    fn is(&self, cs: Cs, p: Primitive) -> bool {
        self.eqtb.get(cs) == Meaning::Primitive(p)
    }

    fn is_if(&self, cs: Cs) -> bool {
        matches!(
            self.eqtb.get(cs),
            Meaning::Primitive(p) if is_if_test(p)
        )
    }

    fn same_meaning(&self, a: Token, b: Token) -> bool {
        match (a, b) {
            (Token::Char(c1, k1), Token::Char(c2, k2)) => c1 == c2 && k1 == k2,
            // A control sequence `\let` to a character has that character for
            // its meaning, so it equals the character token itself.  This is
            // what `\futurelet` is for: `\ifx\next/` asks what the next token
            // is without removing it (tex.web:9840).
            (Token::Cs(x), Token::Char(c, k)) | (Token::Char(c, k), Token::Cs(x)) => {
                matches!(self.eqtb.get(x), Meaning::CharToken { ch, cat } if ch == c && cat == k)
            }
            (Token::Cs(x), Token::Cs(y)) => {
                let (x, y) = (self.eqtb.get(x), self.eqtb.get(y));
                match (x, y) {
                    // Two macros are equal when their definitions are: the
                    // parameter text, the body and the prefixes.  The names
                    // and the identity of the macro object are not part of
                    // it, so two separate \def's of the same text compare
                    // equal (\ifx, tex.web:9840).
                    (Meaning::Macro(i), Meaning::Macro(j)) => {
                        let (a, b) = (self.eqtb.macro_(i), self.eqtb.macro_(j));
                        a.param_text == b.param_text
                            && a.long == b.long
                            && a.outer == b.outer
                            && a.protected == b.protected
                            && a.body.len() == b.body.len()
                            && a.body.iter().zip(b.body.iter()).all(|(x, y)| x.0 == y.0)
                    }
                    // Everything else is its meaning, and the meaning is a
                    // plain value: two \chardef's of the same code are equal.
                    _ => x == y,
                }
            }
            _ => false,
        }
    }

    // ------------------------------------------------------------
    // Internal quantities
    // ------------------------------------------------------------

    /// The value of a glue specification read at `level`
    /// (`@<Convert cur_val to a lower level@>`, tex.web:8586).  A muglue read
    /// below the mu level, or a pt glue read at the mu level, reports
    /// "Incompatible glue units" and keeps its numbers: 1mu is assumed to be
    /// 1pt.
    fn glue_value(&mut self, g: Glue, mu: bool, level: Level) -> Value {
        if (mu && level < Level::Mu) || (!mu && level == Level::Mu) {
            self.diag(DiagnosticKind::IncompatibleGlueUnits);
        }
        match level {
            Level::Int => Value::Int(g.width),
            Level::Dimen => Value::Dimen(g.width),
            Level::Glue => Value::Glue(g),
            Level::Mu => Value::MuGlue(g),
            Level::Tok => {
                if mu {
                    Value::MuGlue(g)
                } else {
                    Value::Glue(g)
                }
            }
        }
    }

    /// Whether a control sequence is an internal quantity in TeX's sense
    /// (`min_internal` to `max_internal`, tex.web:8288): something
    /// `scan_something_internal` can read, and so something that can be a
    /// unit.
    fn is_internal(&self, cs: Cs) -> bool {
        match self.eqtb.get(cs) {
            Meaning::Count(_)
            | Meaning::Dimen(_)
            | Meaning::Skip(_)
            | Meaning::MuSkip(_)
            | Meaning::IntPar(_)
            | Meaning::DimenPar(_)
            | Meaning::GluePar(_) => true,
            Meaning::Primitive(p) => matches!(
                p,
                Primitive::Count
                    | Primitive::Attribute
                    | Primitive::Dimen
                    | Primitive::Skip
                    | Primitive::Muskip
                    | Primitive::Fontdimen
                    | Primitive::Fontcharwd
                    | Primitive::Fontcharht
                    | Primitive::Fontchardp
                    | Primitive::Fontcharic
                    | Primitive::Wd
                    | Primitive::Ht
                    | Primitive::Dp
                    | Primitive::Inputlineno
                    | Primitive::Pdfelapsedtime
                    | Primitive::Elapsedtime
                    | Primitive::Pdfrandomseed
                    | Primitive::Randomseed
                    | Primitive::Lastkern
                    | Primitive::Lastskip
                    | Primitive::Lastpenalty
                    | Primitive::Parshape
                    | Primitive::Parshapelength
                    | Primitive::Parshapeindent
                    | Primitive::Parshapedimen
                    | Primitive::Interlinepenalties
                    | Primitive::Clubpenalties
                    | Primitive::Widowpenalties
                    | Primitive::Displaywidowpenalties
                    | Primitive::Mutoglue
                    | Primitive::Gluetomu
                    | Primitive::Currentgrouptype
                    | Primitive::Currentiflevel
                    | Primitive::Currentiftype
                    | Primitive::Currentifbranch
                    | Primitive::Pagegoal
                    | Primitive::Pagetotal
                    | Primitive::Pagestretch
                    | Primitive::Pagefilstretch
                    | Primitive::Pagefillstretch
                    | Primitive::Pagefilllstretch
                    | Primitive::Pageshrink
                    | Primitive::Pagedepth
                    | Primitive::Hyphenchar
                    | Primitive::Prehyphenchar
                    | Primitive::Posthyphenchar
                    | Primitive::Preexhyphenchar
                    | Primitive::Postexhyphenchar
                    | Primitive::Hyphenationmin
                    | Primitive::Hjcode
                    | Primitive::Skewchar
                    | Primitive::IgnoreLigaturesInFont
                    | Primitive::Efcode
                    | Primitive::Lpcode
                    | Primitive::Rpcode
                    | Primitive::Knaccode
                    | Primitive::Knbccode
                    | Primitive::Knbscode
                    | Primitive::Shbscode
                    | Primitive::Stbscode
                    | Primitive::Tagcode
                    | Primitive::Lccode
                    | Primitive::Uccode
                    | Primitive::Sfcode
                    | Primitive::XeTeXcharClass
                    | Primitive::Mathcode
                    | Primitive::Delcode
                    | Primitive::Catcode
                    | Primitive::Endlinechar
                    | Primitive::Pdfshellescape
                    | Primitive::Shellescape
                    | Primitive::Interactionmode
                    | Primitive::Lastnodetype
                    | Primitive::Gluestretch
                    | Primitive::Glueshrink
                    | Primitive::Gluestretchorder
                    | Primitive::Glueshrinkorder
                    | Primitive::Pdflastxpos
                    | Primitive::Pdflastypos
                    | Primitive::LastXPos
                    | Primitive::LastYPos
                    | Primitive::Lastsavedboxresourceindex
                    | Primitive::XeTeXcountGlyphs
                    | Primitive::XeTeXcountVariations
                    | Primitive::XeTeXvariation
                    | Primitive::XeTeXvariationMin
                    | Primitive::XeTeXvariationMax
                    | Primitive::XeTeXvariationDefault
                    | Primitive::XeTeXcountFeatures
                    | Primitive::XeTeXfeatureCode
                    | Primitive::XeTeXisExclusiveFeature
                    | Primitive::XeTeXcountSelectors
                    | Primitive::XeTeXselectorCode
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
                    | Primitive::XeTeXpdfPageCount
                    | Primitive::XeTeXmathCode
                    | Primitive::XeTeXmathCodeNum
                    | Primitive::XeTeXdelCode
                    | Primitive::XeTeXdelCodeNum
                    // The e-TeX expressions are internals too, so a number
                    // may use one as its unit: `2\dimexpr4pt\relax` is
                    // 8pt (etex.ch:4969 in the `min_internal..max_internal`
                    // range scanned by `@<Scan for units that are internal
                    // dimensions@>`, tex.web:8965).
                    | Primitive::Numexpr
                    | Primitive::Dimexpr
                    | Primitive::Glueexpr
                    | Primitive::Muexpr
            ),
            _ => false,
        }
    }

    /// The highest kind of quantity `scan_something_internal` may return
    /// (`tex.web:8305`).
    /// Scan the control sequence after `\primitive` and make it mean its
    /// primitive, whether the next step expands it, executes it, or reads
    /// it as an internal value (pdftex web, line 6872).
    pub(crate) fn install_primitive_meaning(&mut self) {
        if let Some((token, span)) = self.next_spanned() {
            if let Token::Cs(target) = token {
                if let Some(meaning) = self.primitive_meaning(target) {
                    self.push_back((token, span));
                    self.primitive_override = Some(meaning);
                    return;
                }
            }
            if self.eqtb.int_par(IntPar::SuppressPrimitiveError) == 0 {
                self.diag_at(DiagnosticKind::MissingPrimitiveName, span);
            }
        }
    }

    /// The primitive meaning a name has when it is not shadowed: what
    /// `\primitive\cs` installs (TeX's `prim_lookup`, pdftex web, line 6872).
    fn primitive_meaning(&self, cs: Cs) -> Option<Meaning> {
        let name = self.lexer.interner().name(cs);
        if name == b"relax" {
            return Some(Meaning::Relax);
        }
        for &p in Primitive::ALL {
            if p.name() == name && p.mask().allows(self.lexer.personality()) {
                return Some(Meaning::Primitive(p));
            }
        }
        for &p in IntPar::ALL {
            if p.name() == name && p.mask().allows(self.lexer.personality()) {
                return Some(Meaning::IntPar(p));
            }
        }
        for &p in DimenPar::ALL {
            if p.name() == name && p.mask().allows(self.lexer.personality()) {
                return Some(Meaning::DimenPar(p));
            }
        }
        for &p in GluePar::ALL {
            if p.name() == name && p.mask().allows(self.lexer.personality()) {
                return Some(Meaning::GluePar(p));
            }
        }
        for &p in ToksPar::ALL {
            if p.name() == name && p.mask().allows(self.lexer.personality()) {
                return Some(Meaning::ToksPar(p));
            }
        }
        None
    }

    fn internal_of(&mut self, token: Token, span: SourceSpan, level: Level) -> Option<Value> {
        let Token::Cs(cs) = token else {
            return None;
        };
        // A `\primitive` meaning travels with the token it was installed
        // on; a scanner that reads it uses the primitive, not the definition
        // (pdftex web, line 9050).
        let meaning = self
            .primitive_override
            .take()
            .unwrap_or_else(|| self.eqtb.get(cs));
        let value = match meaning {
            Meaning::Count(i) => Value::Int(self.eqtb.count(i)),
            Meaning::Dimen(i) => {
                let v = self.eqtb.dimen(i);
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            Meaning::Font(_) => {
                if level == Level::Tok {
                    return Some(Value::Ident(cs));
                }
                // "Fetch a token list or font identifier, provided that
                // level=tok_val" (`tex.web:8366`): a font is not a number, so
                // TeX backs the token up and reports a missing number.
                self.push_back((token, span));
                self.diag_at(DiagnosticKind::MissingNumber, span);
                return Some(Value::Int(0));
            }
            // `char_given` and `math_char_given` are integers wherever they
            // are used (`tex.web:8374`): `\count0=\a` after `\chardef\a=65`
            // stores 65, and `\the\a` prints it.
            Meaning::Char(c) => Value::Int(c as i32),
            Meaning::MathChar(m) | Meaning::UMathChar(m) => Value::Int(m as i32),
            // A glue register is a glue value at the glue level, and its
            // width at every lower level (`@<Convert cur_val to a lower
            // level@>`, tex.web:8586).
            Meaning::Skip(i) => {
                let g = self.eqtb.skip(i);
                self.glue_id = self.eqtb.skip_id(i);
                self.glue_value(g, false, level)
            }
            // A muglue register, and a muglue parameter, carry mu numbers; the
            // conversion and the report are the same as for glue.
            Meaning::MuSkip(i) => {
                let g = self.eqtb.mu_skip(i);
                self.glue_id = self.eqtb.mu_skip_id(i);
                self.glue_value(g, true, level)
            }
            // A named parameter is read at its own level and converted down,
            // exactly like a register: glue becomes its width, a dimension
            // becomes scaled points.
            Meaning::IntPar(p) => Value::Int(self.eqtb.int_par(p)),
            Meaning::DimenPar(p) => {
                // `\prevdepth` is `set_aux` with vmode (tex.web:8465):
                // `abs(mode)<>vmode` reports and reads zero, which is what a
                // formula, an `\hbox` and a `\write` all get.
                let v = if p == DimenPar::Prevdepth && !self.mode.is_vertical() {
                    self.diag(DiagnosticKind::ImproperPrevdepth);
                    0
                } else {
                    self.eqtb.dimen_par(p)
                };
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            Meaning::GluePar(p) => {
                let g = self.eqtb.glue_par(p);
                self.glue_id = self.eqtb.glue_par_id(p);
                self.glue_value(g, p.is_mu(), level)
            }
            Meaning::ToksPar(p) => {
                if level != Level::Tok {
                    // A token list is not a number (tex.web:8366).
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingNumber, span);
                    return Some(Value::Int(0));
                }
                Value::Tokens(self.eqtb.toks_par(p).to_vec())
            }
            Meaning::Toks(i) => {
                if level != Level::Tok {
                    // A token list is not a number: TeX backs the token up and
                    // reports, as it does for a font (`tex.web:8366`).
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingNumber, span);
                    return Some(Value::Int(0));
                }
                Value::Tokens(self.eqtb.toks(i).to_vec())
            }
            // set_page_dimen (tex.web:8497): the page builder's totals.  On
            // an empty page the goal is max_dimen and the rest are zero.
            Meaning::Primitive(p) if p.page_dimen().is_some() => {
                let which = p.page_dimen().expect("the guard checked");
                let v = self.eqtb.page().value(which);
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // `\the\font` is ident_val: the identifier of the current font.
            // TeX backs `\font` up and scans a font identifier
            // (tex.web:8374, 11230), which leaves the one-token backed-up
            // frame visible as `<recently read> \font` in `show_context`.
            Meaning::Primitive(Primitive::Font) => {
                if level != Level::Tok {
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingNumber, span);
                    return Some(Value::Int(0));
                }
                self.push_back((token, span));
                let f = self.scan_font_ident();
                Value::Ident(self.font_identifier(f))
            }
            // A math font slot is a font identifier when read at the token
            // level; below that it is not a number, like any other font.
            Meaning::Primitive(p) if p.math_size().is_some() => {
                if level != Level::Tok {
                    self.push_back((token, span));
                    self.diag_at(DiagnosticKind::MissingNumber, span);
                    return Some(Value::Int(0));
                }
                let size = p.math_size().expect("the guard checked");
                let family = self.scan_math_family();
                let f = self.eqtb.math_font(size, family);
                Value::Ident(self.font_identifier(f))
            }
            Meaning::Primitive(Primitive::XeTeXinterCharToks) if level != Level::Tok => {
                self.push_back((token, span));
                self.diag_at(DiagnosticKind::MissingNumber, span);
                return Some(Value::Int(0));
            }
            Meaning::Primitive(Primitive::Toks) if level != Level::Tok => {
                self.push_back((token, span));
                self.diag_at(DiagnosticKind::MissingNumber, span);
                return Some(Value::Int(0));
            }
            Meaning::Primitive(p) => self.primitive_value(p, level)?,
            // A character token is not a number: TeX backs it up and reports
            // a missing number, as it does for a token list.
            Meaning::CharToken { .. } => {
                self.push_back((token, span));
                self.diag_at(DiagnosticKind::MissingNumber, span);
                return Some(Value::Int(0));
            }
            Meaning::Undefined | Meaning::Relax | Meaning::Macro(_) | Meaning::LuaCall { .. } => {
                return None
            }
        };
        Some(value)
    }

    /// The primitive half of `scan_something_internal`'s case statement.
    /// The current `\language` clamped to the 256 tables, as the scanners
    /// index the per-language settings.
    fn hyphen_language(&self) -> u8 {
        match self.eqtb.int_par(IntPar::Language) {
            n if (0..=255).contains(&n) => n as u8,
            _ => 0,
        }
    }

    fn primitive_value(&mut self, p: Primitive, level: Level) -> Option<Value> {
        let value = match p {
            Primitive::Count => {
                let i = self.scan_register();
                Value::Int(self.eqtb.count(i))
            }
            Primitive::Attribute => {
                let i = self.scan_register();
                Value::Int(self.eqtb.count(crate::eqtb::ATTRIBUTE_BASE + i))
            }
            Primitive::Dimen => {
                let i = self.scan_register();
                let v = self.eqtb.dimen(i);
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // `\spacefactor` is a `set_aux` value: only horizontal mode has
            // one, and anywhere else TeX reports and reads zero
            // (tex.web:8465).  The test is `abs(mode)<>m`, and a `\write`'s
            // text is scanned with `mode:=0` (tex.web:24881), so a write
            // complains even when the list around it is horizontal.
            Primitive::Spacefactor => {
                if self.mode.is_horizontal() && !self.no_mode {
                    Value::Int(self.space_factor)
                } else {
                    self.diag(DiagnosticKind::ImproperSpacefactor);
                    Value::Int(0)
                }
            }
            Primitive::Catcode => {
                let n = self.scan_int();
                let ch = self.char_code(n);
                Value::Int(i32::from(self.lexer.catcodes().get(u32::from(ch)).as_u8()))
            }
            // `\endlinechar` lives in the tokenizer, which is where it is
            // observed; -1 is TeX's "no endline character".
            Primitive::Endlinechar => Value::Int(self.lexer.endlinechar().map_or(-1, i32::from)),
            Primitive::Fontdimen => {
                let slot = self.find_font_dimen();
                let v = slot.map_or(0, |(f, i)| self.eqtb.font(f).params[i]);
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // `@<Fetch a token list or font identifier, provided that
            // level=tok_val@>` (`tex.web:8397`): the register number is
            // scanned, and the list is copied out.
            Primitive::Toks => {
                let i = self.scan_register();
                Value::Tokens(self.eqtb.toks(i).to_vec())
            }
            // `@<Fetch a register@>` (tex.web:8540) for `\skip<n>` and
            // `\muskip<n>`.
            Primitive::Skip => {
                let i = self.scan_register();
                let g = self.eqtb.skip(i);
                self.glue_id = self.eqtb.skip_id(i);
                self.glue_value(g, false, level)
            }
            Primitive::Muskip => {
                let i = self.scan_register();
                let g = self.eqtb.mu_skip(i);
                self.glue_id = self.eqtb.mu_skip_id(i);
                self.glue_value(g, true, level)
            }
            // e-TeX's expressions (etex.ch:4969).  Each is scanned at its own
            // level and converted down like any other internal value.
            Primitive::Numexpr => Value::Int(self.scan_numexpr()),
            // `\eTeXversion` is an internal integer (`eTeX_version_code`,
            // etex.ch:3219), so it is read where a number is scanned and it is
            // not expandable: `\message{[\eTeXversion]}` prints the control
            // sequence, and `\number\eTeXversion` prints 2.
            Primitive::EtexVersion => Value::Int(ETEX_VERSION),
            // `\pdftexversion` is a `last_item` with int_val, so `\the` and
            // `\numexpr` read it and `\message` does not expand it
            // (pdftex.web:9867).
            Primitive::Pdftexversion => Value::Int(PDFTEX_VERSION),
            // XeTeX's identity, a `last_item` too (xetex.web:30919).
            Primitive::XeTeXversion => Value::Int(XETEX_VERSION),
            Primitive::Luatexversion => Value::Int(LUATEX_VERSION),
            // LuaTeX writes a DVI here, as it does wherever dvips is the
            // driver; `\outputmode` is 1 only for a PDF run.
            Primitive::Dimexpr => {
                let v = self.scan_dimexpr();
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            Primitive::Glueexpr => {
                let g = self.scan_glueexpr();
                self.glue_value(g, false, level)
            }
            Primitive::Muexpr => {
                let g = self.scan_muexpr();
                self.glue_value(g, true, level)
            }
            Primitive::Lccode => self.code_value(Code::Lower),
            Primitive::Uccode => self.code_value(Code::Upper),
            Primitive::Sfcode => self.code_value(Code::SpaceFactor),
            Primitive::Mathcode => self.code_value(Code::Math),
            Primitive::Delcode => self.code_value(Code::Delimiter),
            Primitive::XeTeXcharClass => self.code_value(Code::SpaceFactor),
            // The wide codes as numbers: only the ...num spelling is a
            // number, and the ...code spelling is the assignment form
            // (xetex.web:9783-9805).
            Primitive::XeTeXmathCodeNum => {
                let n = self.scan_int();
                let ch = self.char_code(n);
                Value::Int(self.eqtb.wide_math_code(u32::from(ch)) as i32)
            }
            Primitive::XeTeXdelCodeNum => {
                let n = self.scan_int();
                let ch = self.char_code(n);
                Value::Int(self.eqtb.wide_del_code(u32::from(ch)) as i32)
            }
            Primitive::XeTeXmathCode => {
                let _ = self.scan_int();
                self.diag(DiagnosticKind::UmathcodeNotANumber);
                Value::Int(0)
            }
            Primitive::XeTeXdelCode => {
                let _ = self.scan_int();
                self.diag(DiagnosticKind::UdelcodeNotANumber);
                Value::Int(0)
            }
            // The two classes select the list; the pair is the key.
            Primitive::XeTeXinterCharToks => {
                let before = self.scan_int();
                let after = self.scan_int();
                let key = ((before as u32) & 0xFF) << 8 | ((after as u32) & 0xFF);
                Value::Tokens(self.eqtb.inter_char_toks(key).to_vec())
            }
            // XeTeX's font inquiries (xetex.web:30921-30955).  Each scans
            // the arguments the reference scans, so the document is read
            // correctly, and answers from the font's cmap, kind and layout
            // tables; AAT and Graphite have no such tables here.
            Primitive::XeTeXcountGlyphs
            | Primitive::XeTeXcountVariations
            | Primitive::XeTeXvariation
            | Primitive::XeTeXvariationMin
            | Primitive::XeTeXvariationMax
            | Primitive::XeTeXvariationDefault
            | Primitive::XeTeXcountFeatures => {
                let _ = self.scan_font_ident();
                Value::Int(0)
            }
            Primitive::XeTeXOTcountScripts => {
                let f = self.scan_font_ident();
                Value::Int(self.ot_layout_query(f, 0, |font| {
                    prelum_shape::script_tags(font).len() as u32
                }))
            }
            Primitive::XeTeXfeatureCode
            | Primitive::XeTeXisExclusiveFeature
            | Primitive::XeTeXcountSelectors => {
                let _ = self.scan_font_ident();
                let _ = self.scan_int();
                Value::Int(0)
            }
            Primitive::XeTeXOTcountLanguages => {
                let f = self.scan_font_ident();
                let script = (self.scan_int() as u32).to_be_bytes();
                Value::Int(self.ot_layout_query(f, -1, |font| {
                    prelum_shape::language_tags(font, script).len() as u32
                }))
            }
            Primitive::XeTeXOTscriptTag => {
                let f = self.scan_font_ident();
                let index = self.scan_int() as u32 as usize;
                Value::Int(self.ot_layout_query(f, -1, |font| {
                    prelum_shape::script_tags(font)
                        .get(index)
                        .map_or(0, |tag| u32::from_be_bytes(*tag))
                }))
            }
            Primitive::XeTeXselectorCode | Primitive::XeTeXisDefaultSelector => {
                let _ = self.scan_font_ident();
                let _ = self.scan_int();
                let _ = self.scan_int();
                Value::Int(0)
            }
            Primitive::XeTeXOTcountFeatures => {
                let f = self.scan_font_ident();
                let script = (self.scan_int() as u32).to_be_bytes();
                let language = ot_language_arg(self.scan_int());
                Value::Int(self.ot_layout_query(f, -1, |font| {
                    prelum_shape::feature_tags(font, script, language).len() as u32
                }))
            }
            Primitive::XeTeXOTlanguageTag => {
                let f = self.scan_font_ident();
                let script = (self.scan_int() as u32).to_be_bytes();
                let index = self.scan_int() as u32 as usize;
                Value::Int(self.ot_layout_query(f, -1, |font| {
                    prelum_shape::language_tags(font, script)
                        .get(index)
                        .map_or(0, |tag| u32::from_be_bytes(*tag))
                }))
            }
            Primitive::XeTeXOTfeatureTag => {
                let f = self.scan_font_ident();
                let script = (self.scan_int() as u32).to_be_bytes();
                let language = ot_language_arg(self.scan_int());
                let index = self.scan_int() as u32 as usize;
                Value::Int(self.ot_layout_query(f, -1, |font| {
                    prelum_shape::feature_tags(font, script, language)
                        .get(index)
                        .map_or(0, |tag| u32::from_be_bytes(*tag))
                }))
            }
            Primitive::XeTeXfindVariationByName | Primitive::XeTeXfindFeatureByName => {
                let _ = self.scan_font_ident();
                let _ = self.scan_file_name();
                Value::Int(0)
            }
            Primitive::XeTeXfindSelectorByName => {
                let _ = self.scan_font_ident();
                let _ = self.scan_int();
                let _ = self.scan_file_name();
                Value::Int(0)
            }
            Primitive::XeTeXglyphIndex => {
                let f = self.eqtb.cur_font();
                let otf = self
                    .eqtb
                    .font(f)
                    .metrics
                    .as_ref()
                    .and_then(|metrics| metrics.open_type())
                    .cloned();
                match otf {
                    Some(font) => {
                        let name = self.scan_glyph_name();
                        Value::Int(
                            font.font().glyph_id(&name).map_or(0, i32::from),
                        )
                    }
                    None => {
                        let _ = self.scan_file_name();
                        Value::Int(0)
                    }
                }
            }
            Primitive::XeTeXpdfPageCount => {
                let _ = self.scan_file_name();
                Value::Int(0)
            }
            // The cmap of the current font, in both directions.  The reverse
            // direction needs the post table and is phase 3's zero.
            Primitive::XeTeXcharGlyph => {
                let scalar = self.scan_int();
                let v = u32::try_from(scalar)
                    .ok()
                    .and_then(char::from_u32)
                    .and_then(|c| {
                        self.eqtb
                            .font(self.eqtb.cur_font())
                            .metrics
                            .as_ref()
                            .and_then(|m| m.open_type())
                            .and_then(|f| f.glyph(c))
                    })
                    .map_or(0, i32::from);
                Value::Int(v)
            }
            Primitive::XeTeXfontType => {
                let id = self.scan_font_ident();
                let v = if self
                    .eqtb
                    .font(id)
                    .metrics
                    .as_ref()
                    .and_then(|m| m.open_type())
                    .is_some()
                {
                    2
                } else {
                    0
                };
                Value::Int(v)
            }
            Primitive::XeTeXfirstFontChar | Primitive::XeTeXlastFontChar => {
                let _ = self.scan_font_ident();
                Value::Int(0)
            }
            // \XeTeXglyphbounds is a dimension value: an edge and a glyph id,
            // and zero because the reader exposes no glyph boxes through this
            // path yet.
            Primitive::XeTeXglyphBounds => {
                let _ = self.scan_int();
                let _ = self.scan_int();
                if level == Level::Int {
                    Value::Int(0)
                } else {
                    Value::Dimen(0)
                }
            }
            // `@<Fetch a box dimension@>` (tex.web:8553): a void box is
            // zero, and the number is a dimension at every level below.
            Primitive::Wd | Primitive::Ht | Primitive::Dp => {
                let i = self.scan_register();
                let v = self.eqtb.box_register(i).map_or(0, |node| {
                    let dims = node.dims();
                    match p {
                        Primitive::Wd => dims.width,
                        Primitive::Ht => dims.height,
                        _ => dims.depth,
                    }
                });
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // `last_item` (`tex.web:8431`): `\inputlineno` is the line the
            // innermost file has read, so it is 1 on the first line.
            Primitive::Inputlineno => {
                let line = self.lexer.line();
                let line = if line == 0 {
                    self.isolated_line.unwrap_or(0)
                } else {
                    line
                };
                Value::Int(line as i32)
            }
            // The direction of the last display.
            Primitive::Predisplaydirection => Value::Int(self.predisplay_direction),
            // The timer in scaled seconds (65536 per second).
            Primitive::Pdfelapsedtime | Primitive::Elapsedtime => {
                Value::Int(self.elapsed_time())
            }
            Primitive::Pdfrandomseed | Primitive::Randomseed => {
                Value::Int(self.randoms_mut().seed)
            }
            // `\currentgrouplevel` (etex.ch): the number of groups open.
            // `\socket_new:nn` refuses to declare a socket anywhere else
            // than at the top level, so a stray open group here would stop
            // a format load.
            Primitive::Currentgrouplevel => Value::Int(self.eqtb.depth() as i32),
            // `\lastkern` is a `last_item` with dimen_val: the width of the
            // kern node at the tail, or zero when the tail is something else
            // (tex.web:8543).
            Primitive::Lastkern => {
                let v = self.eqtb.last_kern();
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // `\lastskip` is the same kind of `last_item`, for glue: it is a
            // whole specification, not a width (tex.web:8543).
            Primitive::Lastskip => {
                let g = self.eqtb.last_skip();
                self.glue_id = self.eqtb.last_skip_id();
                self.glue_value(g, false, level)
            }
            // `\lastpenalty` is the third: the tail's penalty, or zero when
            // the tail is something else (tex.web:8543).
            Primitive::Lastpenalty => Value::Int(self.eqtb.last_penalty()),
            // `\fontcharwd`, `\fontcharht`, `\fontchardp` and
            // `\fontcharic` (etex.ch:3444): a font identifier and a
            // character code, and the metric of that character in that font.
            // A character the font does not have reads zero, which is TeX's
            // `font_bc`/`font_ec` test in disguise.
            Primitive::Fontcharwd
            | Primitive::Fontcharht
            | Primitive::Fontchardp
            | Primitive::Fontcharic => {
                let f = self.scan_font_ident();
                let n = self.scan_int();
                let ch = self.char_code(n);
                // A TFM code is the character; a native font's codes are
                // glyph ids, and the primitive takes a character code either
                // way, so the cmap runs first, as it does for a character
                // that is set (char_metrics).  A character the font does not
                // have reads zero.
                let info = self.eqtb.font(f).metrics.as_ref().and_then(|metrics| {
                    let code = match metrics {
                        FontMetrics::Tfm(_) => u16::try_from(u32::from(ch)).ok()?,
                        FontMetrics::OpenType(otf) => otf.glyph(ch)?,
                    };
                    metrics.metrics().char_info(code)
                });
                let v = info.map_or(0, |info| match p {
                    Primitive::Fontcharwd => info.width,
                    Primitive::Fontcharht => info.height,
                    Primitive::Fontchardp => info.depth,
                    _ => info.italic,
                });
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // `\pdflastxpos` and `\pdflastypos` (pdftex.web:9879) are
            // `last_item`s of pdfTeX's own: where the last shipped
            // `\pdfsavepos` sat, in scaled points from the page's corner.
            Primitive::Pdflastxpos | Primitive::LastXPos => Value::Int(self.last_x_pos),
            Primitive::Pdflastypos | Primitive::LastYPos => Value::Int(self.last_y_pos),
            // `\currentgrouptype` (etex.ch:4745): the innermost group's kind,
            // or 0 at the top level.  The interpreter keeps the number, since
            // the group stack lives there.
            Primitive::Currentgrouptype => Value::Int(self.group_type),
            // `\currentiflevel` (etex.ch:3378): how many conditionals are
            // open.  `\currentiftype` and `\currentifbranch` would need the
            // conditional's command code, which the stack does not keep.
            Primitive::Currentiflevel => Value::Int(self.cond.len() as i32),
            // `\currentiftype` (etex.ch:3378): the innermost conditional's
            // command code, negated for `\unless`.
            Primitive::Currentiftype => {
                let v = match self.cond_kind.last() {
                    Some((p, unless)) => {
                        let code = if_type_code(*p);
                        if *unless {
                            -code
                        } else {
                            code
                        }
                    }
                    None => 0,
                };
                Value::Int(v)
            }
            // `\currentifbranch`: 1 in the true branch, -1 after `\else`,
            // 0 while the condition is being scanned.
            Primitive::Currentifbranch => {
                let v = match self.cond.last() {
                    Some(Cond::True | Cond::Case) => {
                        if self.cond_else.last().copied().unwrap_or(false) {
                            -1
                        } else {
                            1
                        }
                    }
                    _ => 0,
                };
                Value::Int(v)
            }
            // e-TeX's parshape readers (etex.ch:3455): one one-based line of
            // the `\parshape` list.  `\parshapedimen` numbers the flat list
            // (indent, length, indent, length, ...), and the reference clamps
            // a number past the end to the last line, keeping the parity of
            // the requested element.
            Primitive::Parshapelength | Primitive::Parshapeindent | Primitive::Parshapedimen => {
                let i = i64::from(self.scan_int());
                let shape = self.eqtb.par_shape();
                let n = shape.len() as i64;
                let v = if i <= 0 || n == 0 {
                    0
                } else {
                    match p {
                        Primitive::Parshapelength => {
                            shape[(i.min(n) - 1) as usize].1
                        }
                        Primitive::Parshapeindent => {
                            shape[(i.min(n) - 1) as usize].0
                        }
                        _ => {
                            let odd = i % 2;
                            let line = ((i + odd) / 2).min(n) as usize;
                            let index = 2 * line - odd as usize;
                            let (indent, length) = shape[(index - 1) / 2];
                            if (index - 1) % 2 == 0 {
                                indent
                            } else {
                                length
                            }
                        }
                    }
                };
                if level == Level::Int {
                    Value::Int(v)
                } else {
                    Value::Dimen(v)
                }
            }
            // e-TeX's penalty arrays (etex.ch:6336): an index, one-based;
            // zero reads the count, a number past the end the last entry,
            // and a negative number zero.
            Primitive::Interlinepenalties
            | Primitive::Clubpenalties
            | Primitive::Widowpenalties
            | Primitive::Displaywidowpenalties => {
                let which = match p {
                    Primitive::Interlinepenalties => PenaltyArray::Interline,
                    Primitive::Clubpenalties => PenaltyArray::Club,
                    Primitive::Widowpenalties => PenaltyArray::Widow,
                    _ => PenaltyArray::DisplayWidow,
                };
                let i = self.scan_int();
                let arr = self.eqtb.penalty_array(which);
                let v = if i < 0 || arr.is_empty() {
                    0
                } else {
                    let n = arr.len() as i32;
                    let k = i.min(n);
                    if k == 0 {
                        n
                    } else {
                        arr[(k - 1) as usize]
                    }
                };
                Value::Int(v)
            }
            // e-TeX's glue conversions (etex.ch:5404): a mu glue read where
            // a glue is wanted, and the other way round.  The numbers are the
            // same (1mu is stored like 1pt); the level is what changes, and
            // `glue_value` reports the unit mix-up the reference reports.
            Primitive::Mutoglue => {
                let g = self.scan_glue_mu();
                self.glue_value(g, false, level)
            }
            Primitive::Gluetomu => {
                let g = self.scan_glue();
                self.glue_value(g, true, level)
            }
            // `\parshape` read as a value is the number of lines it has, or
            // zero when the paragraph is the normal shape (tex.web:8511).
            Primitive::Parshape => {
                Value::Int(i32::try_from(self.eqtb.par_shape().len()).unwrap_or(i32::MAX))
            }
            // `@<Fetch a font integer@>` (`tex.web:8575`).
            Primitive::Hyphenchar => {
                let f = self.scan_font_ident();
                Value::Int(self.eqtb.font(f).hyphen_char)
            }
            Primitive::Prehyphenchar
            | Primitive::Posthyphenchar
            | Primitive::Preexhyphenchar
            | Primitive::Postexhyphenchar
            | Primitive::Hyphenationmin => {
                let lang = self.hyphen_language();
                let data = self.hyphen_data.get(usize::from(lang));
                let v = data.map_or(0, |data| match p {
                    Primitive::Prehyphenchar => data.pre_hyphen_char,
                    Primitive::Posthyphenchar => data.post_hyphen_char,
                    Primitive::Preexhyphenchar => data.pre_exhyphen_char,
                    Primitive::Postexhyphenchar => data.post_exhyphen_char,
                    _ => data.hyphenation_min,
                });
                Value::Int(v)
            }
            Primitive::Hjcode => {
                let ch = self.scan_int();
                let lang = self.hyphen_language();
                let mapped = self
                    .hyphen_data
                    .get(usize::from(lang))
                    .and_then(|data| data.hj_codes.get(&(ch as u32)).copied());
                let v = mapped.unwrap_or_else(|| {
                    if (0..=255).contains(&ch) {
                        self.eqtb.code(Code::Lower, ch as u8)
                    } else {
                        0
                    }
                });
                Value::Int(v)
            }
            Primitive::IgnoreLigaturesInFont => {
                let f = self.scan_font_ident();
                let v = self.eqtb.pdf().no_ligatures.get(&f).copied().unwrap_or(false);
                Value::Int(i32::from(v))
            }
            Primitive::Efcode
            | Primitive::Lpcode
            | Primitive::Rpcode
            | Primitive::Knaccode
            | Primitive::Knbccode
            | Primitive::Knbscode
            | Primitive::Shbscode
            | Primitive::Stbscode
            | Primitive::Tagcode => {
                let f = self.scan_font_ident();
                let kind = CharCodeKind::of(p).expect("the arm lists the font integers");
                let native = self
                    .eqtb
                    .font(f)
                    .metrics
                    .as_ref()
                    .and_then(|metrics| metrics.open_type())
                    .is_some();
                let ch = if native && matches!(kind, CharCodeKind::Lp | CharCodeKind::Rp) {
                    self.scan_glyph_number(f)
                } else {
                    self.scan_int()
                };
                let v = if ch < 0 {
                    self.diag(DiagnosticKind::BadCharacterCode(ch));
                    0
                } else {
                    self.eqtb.font(f).char_code(kind, ch as u32)
                };
                Value::Int(v)
            }
            Primitive::Skewchar => {
                let f = self.scan_font_ident();
                Value::Int(self.eqtb.font(f).skew_char)
            }
            Primitive::Pdflastobj => Value::Int(self.eqtb.pdf().last_obj),
            Primitive::Pdflastxform => Value::Int(self.eqtb.pdf().last_xform),
            Primitive::Pdflastximage | Primitive::Lastsavedimageresourceindex => {
                Value::Int(self.eqtb.pdf().last_ximage)
            }
            Primitive::Pdflastximagepages | Primitive::Lastsavedimageresourcepages => {
                Value::Int(self.eqtb.pdf().last_ximage_pages)
            }
            Primitive::Lastsavedboxresourceindex => Value::Int(self.eqtb.pdf().last_xform),
            Primitive::Pdflastximagecolordepth => {
                Value::Int(self.eqtb.pdf().last_ximage_colordepth)
            }
            Primitive::Pdflastannot => Value::Int(self.eqtb.pdf().last_annot),
            Primitive::Pdflastlink => Value::Int(self.eqtb.pdf().last_link),
            Primitive::Pdfretval => Value::Int(self.eqtb.pdf().retval),
            // `\pdfshellescape` (pdftex.web:10029) answers 1 when unrestricted
            // commands may run, 2 when only restricted commands may, and 0
            // when none may.  TeX Live's default is restricted (2), and
            // Prelum never executes a shell: `\write18` reports the command
            // as disabled (restricted).
            Primitive::Pdfshellescape | Primitive::Shellescape => Value::Int(2),
            // `\interactionmode` (pdftex.web:37743): the mode as 0 to 3.
            Primitive::Interactionmode => Value::Int(self.eqtb.interaction().index() as i32),
            // `\lastnodetype` (pdftex.web:10057): the tail node's type, in
            // e-TeX's numbering, or -1 when the list is empty.  The
            // interpreter keeps the field beside `\lastskip`.
            Primitive::Lastnodetype => Value::Int(self.eqtb.last_node_type()),
            // e-TeX's glue components (pdftex.web:39333): each reads a glue
            // specification and reports one part of it.  `\gluestretch`
            // and `\glueshrink` are dimensions, the two `order` readers are
            // the orders of infinity as integers.
            Primitive::Gluestretch
            | Primitive::Glueshrink
            | Primitive::Gluestretchorder
            | Primitive::Glueshrinkorder => {
                let g = self.scan_glue();
                match p {
                    Primitive::Gluestretch => Value::Dimen(g.stretch),
                    Primitive::Glueshrink => Value::Dimen(g.shrink),
                    Primitive::Gluestretchorder => Value::Int(i32::from(g.stretch_order)),
                    _ => Value::Int(i32::from(g.shrink_order)),
                }
            }
            _ => return None,
        };
        Some(value)
    }

    // ------------------------------------------------------------
    // `\the` and `\number`
    // ------------------------------------------------------------

    /// `the_toks` (`tex.web:9179`): what follows `\the`, as a value.
    pub fn the_toks(&mut self) -> Option<Value> {
        let Some((token, span)) = self.next_expanded_nonspace() else {
            self.diag(DiagnosticKind::MissingNumber);
            return None;
        };
        let value = self.internal_of(token, span, Level::Tok);
        if value.is_none() {
            // "You can't use `X' after \the" (`tex.web:8597`), where X is
            // what `print_cmd_chr` calls the token.  The token is consumed,
            // not put back.
            let what = crate::print::describe_token(self.lexer(), self.eqtb(), token);
            self.diag_at(DiagnosticKind::CantUseAfterThe { what }, span);
        }
        value
    }

    /// `\detokenize` (etex.ch:3682): the general text as characters, the way
    /// it would be written to a file.  A control word keeps the space that
    /// separates it from what follows, and `#` is doubled as the printer
    /// shows it.
    fn detokenize(&mut self) -> Vec<Spanned> {
        let tokens = self.scan_tokens(false);
        let text = crate::print::tokens_to_string(self.lexer(), self.eqtb(), &tokens);
        let span = self.lexer.span();
        string_tokens(&text, span)
    }

    /// A general text, expanded, as the string it would be written as
    /// (`tokens_to_string`, pdftex.web:34173).
    pub(crate) fn general_text_string(&mut self) -> String {
        let tokens = self.scan_tokens(true);
        crate::print::tokens_to_string(self.lexer(), self.eqtb(), &tokens)
    }

    /// `\pdfcolorstackinit` (pdftex.web:11295): optional `page`, the
    /// literal mode, and the initial colour tokens; returns the new stack
    /// number.
    fn pdf_colorstack_init(&mut self) {
        let page_start = self.scan_keyword(b"page");
        let literal_mode = if self.scan_keyword(b"direct") {
            2
        } else if self.scan_keyword(b"page") {
            1
        } else {
            let _ = self.scan_keyword(b"text")
                || self.scan_keyword(b"raw")
                || self.scan_keyword(b"origin");
            0
        };
        let tokens = self.scan_tokens(true);
        let init = crate::print::show_tokens(self.lexer(), self.eqtb(), &tokens).into_bytes();
        let index = {
            let stacks = &mut self.eqtb.pdf_mut().color_stacks;
            stacks.push(crate::eqtb::PdfColorStackSpec {
                init,
                literal_mode,
                page_start,
            });
            stacks.len() - 1
        };
        let span = self.lexer.span();
        self.push_string(&index.to_string(), span);
    }

    /// `\pdffontsize` (pdftex.web:11366): the selected font's size in
    /// scaled points, followed by `pt`.
    fn pdf_font_size(&mut self) {
        let f = self.scan_font_ident();
        let size = self.eqtb.font(f).size;
        let span = self.lexer.span();
        self.push_string(&format!("{}pt", print_scaled(size)), span);
    }

    /// `\pdffontname` and `\pdffontobjnum` (`pdftex.web:11359-11364`): both
    /// initialize the font object on first use; the first prints the font
    /// identifier the object records, the second its object number.
    fn pdf_font_name(&mut self, object_number: bool) {
        let font = self.scan_font_ident();
        let primitive = if object_number {
            "pdffontobjnum"
        } else {
            "pdffontname"
        };
        if font == 0 {
            self.diag(DiagnosticKind::PdfBackend {
                primitive,
                message: "invalid font identifier".to_string(),
            });
            let span = self.lexer.span();
            self.push_string("0", span);
            return;
        }
        let pdf = self.eqtb.pdf_mut();
        let number = match pdf.font_objects.get(&font) {
            Some(&number) => number,
            None => {
                let number = pdf.new_obj();
                pdf.font_objects.insert(font, number);
                number
            }
        };
        let value = if object_number {
            number
        } else {
            i32::from(font)
        };
        let span = self.lexer.span();
        self.push_string(&value.to_string(), span);
    }

    /// `\pdfpageref` (`pdftex.web:11370`): the object number of a page,
    /// created on first reference.
    fn pdf_page_ref(&mut self) {
        let page = self.scan_int();
        if page <= 0 {
            self.diag(DiagnosticKind::PdfBackend {
                primitive: "pdfpageref",
                message: "invalid page number".to_string(),
            });
            let span = self.lexer.span();
            self.push_string("0", span);
            return;
        }
        let pdf = self.eqtb.pdf_mut();
        let number = match pdf.page_objects.get(&page) {
            Some(&number) => number,
            None => {
                let number = pdf.new_obj();
                pdf.page_objects.insert(page, number);
                number
            }
        };
        let span = self.lexer.span();
        self.push_string(&number.to_string(), span);
    }

    /// `\pdfxformname` (`pdftex.web:11400`): the xform identifier recorded
    /// when `\pdfxform` created the object.
    fn pdf_xform_name(&mut self) {
        let k = self.scan_int();
        let out = match self.eqtb.pdf().xform_names.get(&k) {
            Some(&name) => name.to_string(),
            None => {
                self.diag(DiagnosticKind::PdfBackend {
                    primitive: "pdfxformname",
                    message: "cannot find referenced object".to_string(),
                });
                "0".to_string()
            }
        };
        let span = self.lexer.span();
        self.push_string(&out, span);
    }

    /// `\pdfximagebbox` (`pdftex.web:11416`): one coordinate of a PDF
    /// image's natural page box, or zero for a bitmap.
    fn pdf_ximage_bbox(&mut self) {
        let k = self.scan_int();
        let ximage = self.eqtb.pdf().ximages.get(&k).cloned();
        let Some(ximage) = ximage else {
            self.diag(DiagnosticKind::PdfBackend {
                primitive: "pdfximagebbox",
                message: "cannot find referenced object".to_string(),
            });
            let _ = self.scan_int();
            let span = self.lexer.span();
            self.push_string("0.0pt", span);
            return;
        };
        let j = self.scan_int();
        let value = if (1..=4).contains(&j) {
            if ximage.mime == "application/pdf" {
                ximage.bbox[(j - 1) as usize]
            } else {
                0
            }
        } else {
            self.diag(DiagnosticKind::PdfBackend {
                primitive: "pdfximagebbox",
                message: "invalid parameter".to_string(),
            });
            0
        };
        let span = self.lexer.span();
        self.push_string(&format!("{}pt", print_scaled(value)), span);
    }

    /// The expanded token list of a pdfTeX string converter, as bytes
    /// (`tokens_to_string`, pdftex.web:15777).  pdfTeX is an 8-bit engine, so
    /// a token's character code up to 255 is one byte, not its UTF-8
    /// encoding.
    fn pdf_converter_bytes(&mut self) -> Vec<u8> {
        let tokens = self.scan_tokens(true);
        let text = crate::print::tokens_to_string(self.lexer(), self.eqtb(), &tokens);
        let mut out = Vec::with_capacity(text.len());
        for ch in text.chars() {
            if let Ok(byte) = u8::try_from(u32::from(ch)) {
                out.push(byte);
            } else {
                let mut buffer = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            }
        }
        out
    }

    /// `\pdfescapestring` (pdftex.web:11036, `utils.c:474`): characters
    /// outside `!`..`~` become `\ooo` octal escapes, and the PDF string
    /// delimiters `(`, `)` and `\` are backslash-escaped.
    fn pdf_escape_string(&mut self) {
        let input = self.pdf_converter_bytes();
        let mut out = Vec::with_capacity(input.len());
        for &byte in &input {
            if !(b'!'..=b'~').contains(&byte) {
                out.extend_from_slice(format!("\\{byte:03o}").as_bytes());
                continue;
            }
            if matches!(byte, b'(' | b')' | b'\\') {
                out.push(b'\\');
            }
            out.push(byte);
        }
        let span = self.lexer.span();
        self.push_bytes(&out, span);
    }

    /// `\pdfescapename` (pdftex.web:11056, `utils.c:545`): characters that
    /// are PDF name delimiters or outside the printable range become
    /// `#XX`; a NUL is dropped.
    fn pdf_escape_name(&mut self) {
        let input = self.pdf_converter_bytes();
        let mut out = Vec::with_capacity(input.len());
        for &byte in &input {
            if byte == 0 {
                continue;
            }
            let escape = (1..=32).contains(&byte)
                || byte >= 127
                || matches!(
                    byte,
                    b'#' | b'%' | b'(' | b')' | b'/' | b'<' | b'>' | b'[' | b']' | b'{' | b'}'
                );
            if escape {
                out.extend_from_slice(format!("#{byte:02X}").as_bytes());
            } else {
                out.push(byte);
            }
        }
        let span = self.lexer.span();
        self.push_bytes(&out, span);
    }

    /// `\pdfescapehex` (pdftex.web:11076, `utils.c:603`): uppercase
    /// hexadecimal of every byte.
    fn pdf_escape_hex(&mut self) {
        let input = self.pdf_converter_bytes();
        let mut out = Vec::with_capacity(input.len() * 2);
        for &byte in &input {
            out.extend_from_slice(format!("{byte:02X}").as_bytes());
        }
        let span = self.lexer.span();
        self.push_bytes(&out, span);
    }

    /// `\pdfunescapehex` (pdftex.web:11096, `utils.c:633`): hex digits to
    /// bytes, ignoring every other character; a trailing lone nibble is
    /// padded with zero, as the PDF specification allows.
    fn pdf_unescape_hex(&mut self) {
        let input = self.pdf_converter_bytes();
        let mut out = Vec::with_capacity(input.len() / 2 + 1);
        let mut high: Option<u8> = None;
        for &byte in &input {
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'A'..=b'F' => byte - b'A' + 10,
                b'a'..=b'f' => byte - b'a' + 10,
                _ => continue,
            };
            match high.take() {
                Some(hi) => out.push((hi << 4) | digit),
                None => high = Some(digit),
            }
        }
        if let Some(hi) = high {
            out.push(hi << 4);
        }
        let span = self.lexer.span();
        self.push_bytes(&out, span);
    }

    /// `\pdfstrcmp` (pdftex.web:34169): both arguments are expanded general
    /// texts, turned into strings and compared byte by byte.  The answer is
    /// `-1`, `0` or `1`, and it is inserted, so an `\edef` keeps it.
    fn pdf_strcmp(&mut self) {
        let a = self.general_text_string();
        let b = self.general_text_string();
        let text = match a.as_bytes().cmp(b.as_bytes()) {
            std::cmp::Ordering::Less => "-1",
            std::cmp::Ordering::Equal => "0",
            std::cmp::Ordering::Greater => "1",
        };
        let span = self.lexer.span();
        self.push_back_all(string_tokens(text, span));
    }

    /// `\pdfmatch` (pdftex.web:11234): optional `icase` and `subcount N`
    /// keywords, then the pattern and the text as expanded general texts.
    /// The answer is `1` for a match, `0` for no match and `-1` when the
    /// pattern does not compile; the captures wait for `\pdflastmatch`.
    fn pdf_match(&mut self) {
        let icase = self.scan_keyword(b"icase");
        let mut subcount = -1i32;
        if self.scan_keyword(b"subcount") {
            subcount = self.scan_int();
        }
        let pattern = self.general_text_string();
        let text = self.general_text_string();
        let span = self.lexer.span();
        match crate::regex::Regex::compile(pattern.as_bytes(), icase) {
            Err(()) => self.push_back_all(string_tokens("-1", span)),
            Ok(regex) => {
                let count = usize::try_from(if subcount < 0 { 10 } else { subcount }).unwrap_or(0);
                let captures = regex.find(text.as_bytes(), count);
                let result = if captures.is_some() { "1" } else { "0" };
                self.pdf_last_match = Some(PdfLastMatch {
                    subcount: count,
                    text: text.into_bytes(),
                    captures,
                });
                self.push_back_all(string_tokens(result, span));
            }
        }
    }

    /// `\pdflastmatch` (pdftex.web:11270): capture `i` of the last match,
    /// as `start->text`, or `-1->` when there is none or `i` is out of range.
    fn pdf_last_match(&mut self) {
        let index = self.scan_int().max(0);
        let span = self.lexer.span();
        let index = usize::try_from(index).unwrap_or(usize::MAX);
        let out = self.pdf_last_match.as_ref().and_then(|last| {
            let captures = last.captures.as_ref()?;
            if index >= last.subcount {
                return None;
            }
            let (start, end) = captures.range(index)?;
            last.text.get(start..end).map(|matched| {
                format!("{start}->{}", String::from_utf8_lossy(matched))
            })
        });
        let text = out.unwrap_or_else(|| "-1->".to_string());
        self.push_back_all(string_tokens(&text, span));
    }

    /// `\pdffilesize` (pdftex.web:11144): the file name is an expanded
    /// general text and the size is inserted as digits.  A file that does not
    /// exist inserts nothing, which is what `getfilesize` leaves behind.
    fn pdf_file_size(&mut self) {
        let name = self.general_text_string();
        let size = self
            .file_source
            .as_mut()
            .and_then(|source| source.read(&name))
            .map(|bytes| bytes.len());
        let text = size.map(|n| n.to_string()).unwrap_or_default();
        let span = self.lexer.span();
        self.push_back_all(string_tokens(&text, span));
    }
    /// `\pdffiledump`/`\filedump`: optional `offset` and `length` keywords,
    /// then a file name; the bytes as uppercase hexadecimal
    /// (`texk/web2c/lib/texmfmp.c:3718,3736`, `%.2X` for XeTeX and the
    /// shared non-XeTeX path alike).  A missing file or a zero length dumps
    /// nothing.
    fn file_dump(&mut self) {
        let mut offset = 0usize;
        let mut length = 0usize;
        loop {
            if self.scan_keyword(b"offset") {
                offset = usize::try_from(self.scan_int().max(0)).unwrap_or(0);
            } else if self.scan_keyword(b"length") {
                length = usize::try_from(self.scan_int().max(0)).unwrap_or(0);
            } else {
                break;
            }
        }
        let name = self.general_text_string();
        let bytes = self
            .file_source
            .as_mut()
            .and_then(|source| source.read(&name))
            .unwrap_or_default();
        let mut text = String::new();
        let end = offset.saturating_add(length).min(bytes.len());
        if offset < bytes.len() {
            for byte in &bytes[offset..end] {
                text.push_str(&format!("{byte:02X}"));
            }
        }
        let span = self.lexer.span();
        self.push_back_all(string_tokens(&text, span));
    }

    /// `\pdffilemoddate`/`\filemoddate`: the named file's modification time
    /// in local time, as a PDF date string (`D:YYYYMMDDhhmmss+hh'mm'`).  A
    /// missing file, or a source that cannot report a time, inserts nothing.
    fn file_moddate(&mut self) {
        let name = self.general_text_string();
        let text = self
            .file_source
            .as_mut()
            .and_then(|source| source.modified(&name))
            .map(pdf_date)
            .unwrap_or_default();
        let span = self.lexer.span();
        self.push_back_all(string_tokens(&text, span));
    }

    /// `\pdfmdfivesum`/`\mdfivesum`: the uppercase MD5 of the file the text
    /// names when the `file` keyword is present, of the text itself otherwise.
    fn file_md5(&mut self) {
        let from_file = self.scan_keyword(b"file");
        let text = self.general_text_string();
        let bytes = if from_file {
            self.file_source
                .as_mut()
                .and_then(|source| source.read(&text))
                .unwrap_or_default()
        } else {
            text.into_bytes()
        };
        let digest = Md5::digest(&bytes);
        let mut hex = String::with_capacity(32);
        for byte in digest {
            hex.push_str(&format!("{byte:02X}"));
        }
        let span = self.lexer.span();
        self.push_back_all(string_tokens(&hex, span));
    }

    /// `ins_the_toks` (`tex.web:9213`): `\the` inserts the printed form of
    /// an internal quantity into the input.
    fn ins_the_toks(&mut self) {
        let span = self.lexer.span();
        let tokens = self.the_toks_tokens(span);
        self.push_back_all(tokens);
    }

    /// What `\the` inserts, as tokens rather than as input.
    ///
    /// An `\edef` needs the list itself: TeX splices it into the body without
    /// expanding it again (`@<Expand the next part of the input@>`,
    /// `tex.web:9399`), which is why `\edef\x{\the\toks0}` keeps `\toks0`'s
    /// tokens as they are.
    fn the_toks_tokens(&mut self, span: SourceSpan) -> Vec<Spanned> {
        match self.the_toks() {
            Some(Value::Int(v)) => string_tokens(&print_int(v), span),
            Some(Value::Dimen(v)) => {
                let mut s = print_scaled(v);
                s.push_str("pt");
                string_tokens(&s, span)
            }
            // The printed form of a font identifier is the identifier itself:
            // put it back, and the main loop selects the font.
            Some(Value::Ident(cs)) => vec![(Token::Cs(cs), span)],
            // A token register's contents are inserted as they are: no
            // expansion here, because the main loop will read them next.
            Some(Value::Tokens(list)) => list,
            Some(Value::Glue(g)) => string_tokens(&print_glue(&g), span),
            Some(Value::MuGlue(g)) => string_tokens(&print_mu_glue(&g), span),
            None => Vec::new(),
        }
    }

    /// Scan the box register after `\leftmarginkern` or
    /// `\rightmarginkern` and answer with the protrusion kern at that margin
    /// (`pdftex.web:11371`).  A void register or a non-hbox is pdfTeX's
    /// margin-kern error; an hbox with no matching margin kern answers 0pt.
    pub(crate) fn margin_kern(&mut self, side: MarginSide) {
        let i = self.scan_register();
        let width = match self.eqtb.box_register(i) {
            Some(Node::HList(hlist)) => hlist_margin_kern(&hlist.list, side),
            _ => {
                self.diag(DiagnosticKind::PdfMarginKern);
                return;
            }
        };
        let span = self.lexer.span();
        if width == 0 {
            self.push_string("0pt", span);
        } else {
            self.push_string(&format!("{}pt", print_scaled(width)), span);
        }
    }

    /// `\number` (`tex.web:9225`): the decimal form of an integer.
    fn number(&mut self) {
        let v = self.scan_int();
        let span = self.lexer.span();
        self.push_string(&print_int(v), span);
    }

    /// `\string` (`tex.web:9273`): one token, read unexpanded, as the
    /// characters that print it.  `conv_toks` scans with `get_token`, not
    /// `get_x_token`, and `str_toks` turns the printed string back into
    /// tokens: a space stays a space, everything else is catcode 12.
    fn string(&mut self) {
        let Some(token) = self.next_token() else {
            // `get_token` at end of input has no character to print.
            return;
        };
        let span = self.lexer.span();
        match token {
            Token::Cs(cs) => {
                // `sprint_cs`: the escape character and the name.  An active
                // character is a control sequence in disguise and prints as
                // itself, with no escape: `utf8.def` builds `u8:` names with
                // `\string` on the active UTF-8 bytes, and a leading backslash
                // makes the character name invalid.  The name is copied byte
                // for byte, so a name that is not UTF-8 survives.
                let name = self.lexer.interner().name(cs);
                let active =
                    self.lexer.interner().kind(cs) == Some(prelum_input::NameKind::Active);
                let mut bytes = Vec::with_capacity(name.len() + 1);
                if !active {
                    if let Some(e) = crate::print::escape_char(&self.eqtb) {
                        bytes.push(u8::try_from(u32::from(e)).unwrap_or(b'\\'));
                    }
                }
                bytes.extend_from_slice(name);
                if self.lexer.personality().is_unicode() {
                    match std::str::from_utf8(&bytes) {
                        Ok(text) => self.push_string(text, span),
                        Err(_) => self.push_bytes(&bytes, span),
                    }
                } else {
                    self.push_bytes(&bytes, span);
                }
            }
            Token::Char(c, _) => {
                let cat = if c == ' ' {
                    Catcode::Space
                } else {
                    Catcode::Other
                };
                self.push_back((Token::Char(c, cat), span));
            }
            // A parameter token only appears inside a body, where the call
            // has already substituted it; `print_char(cur_chr)` would print
            // the parameter number.
            Token::Param(n) => {
                self.push_back((Token::Char(char::from(n), Catcode::Other), span));
            }
            // The marker is consumed by the read that produced this token, so
            // `\string` never sees one; print TeX's name for it anyway.
            Token::DontExpand => {
                let mut bytes = Vec::new();
                if let Some(e) = crate::print::escape_char(&self.eqtb) {
                    bytes.push(u8::try_from(u32::from(e)).unwrap_or(b'\\'));
                }
                bytes.extend_from_slice(b"notexpanded:");
                self.push_bytes(&bytes, span);
            }
        }
    }

    /// `\meaning` (`tex.web:9274`): the printed meaning of one token, read
    /// unexpanded, as characters.  `print_meaning` writes the same text that
    /// `\show` writes after the `=`, except that `print_ln` writes nothing
    /// when the selector is a string (tex.web:1473), so the line break
    /// between a macro's header and its body is not part of it.
    fn meaning(&mut self) {
        let Some(token) = self.next_token() else {
            return;
        };
        let span = self.lexer.span();
        let text = match token {
            Token::Cs(cs) => crate::print::meaning_inline_raw(&self.lexer, &self.eqtb, cs),
            // An active character is a control sequence in disguise, and
            // `get_token` leaves it as that character's meaning (tex.web:7395):
            // `\meaning` reports the macro it is defined to, not `the character`.
            Token::Char(ch, Catcode::Active) => {
                let cs = self.lexer.interner_mut().intern_active(u32::from(ch));
                crate::print::meaning_inline_raw(&self.lexer, &self.eqtb, cs)
            }
            other => crate::print::describe_token(&self.lexer, &self.eqtb, other),
        };
        self.push_string(&text, span);
    }
    /// `\romannumeral` (`tex.web:9260`): an integer as lowercase roman
    /// numerals, inserted as characters.
    fn romannumeral(&mut self) {
        let v = self.scan_int();
        let span = self.lexer.span();
        self.push_string(&print_roman_int(v), span);
    }

    /// `\fontname` (tex.web:9283): the name, and the size when the font is
    /// used at a size other than the one it was designed at.
    fn font_name(&mut self) {
        let font = self.scan_font_ident();
        let (name, size, design) = {
            let def = self.eqtb.font(font);
            let design = def
                .metrics
                .as_ref()
                .map_or(def.size, |metrics| metrics.design_size());
            (def.name.to_vec(), def.size, design)
        };
        let mut bytes = name;
        if size != design {
            bytes.extend_from_slice(b" at ");
            bytes.extend_from_slice(print_scaled(size).as_bytes());
            bytes.extend_from_slice(b"pt");
        }
        let span = self.lexer.span();
        self.push_bytes(&bytes, span);
    }

    /// Push a string as tokens, keeping a Unicode scalar one character.
    fn push_string(&mut self, s: &str, span: SourceSpan) {
        let tokens = string_tokens(s, span);
        self.push_back_all(tokens);
    }

    /// Push bytes as tokens, the way `str_toks` does (`tex.web:9150`): every
    /// byte is catcode 12 except a space, which stays a space.
    fn push_bytes(&mut self, bytes: &[u8], span: SourceSpan) {
        let tokens = bytes.iter().map(|&b| string_token(b, span)).collect();
        self.push_back_all(tokens);
    }

    // ------------------------------------------------------------
    // Token lists
    // ------------------------------------------------------------

    /// `\uppercase` and `\lowercase` (`shift_case`, tex.web:23609): a braced
    /// list, scanned unexpanded, in which each character is replaced by its
    /// `\uccode` or `\lccode` mapping when that is not zero.  The catcode is
    /// kept — only the character code changes — and a control sequence is not
    /// a character, so its name is never touched.  The list is then put back,
    /// and the main loop reads and expands it as usual.
    pub fn shift_case(&mut self, upper: bool) {
        let kind = if upper { Code::Upper } else { Code::Lower };
        let tokens = self.scan_tokens(false);
        let mut out = Vec::with_capacity(tokens.len());
        for (token, span) in tokens {
            let token = match token {
                Token::Char(c, cat) => {
                    // The case tables are scalar-keyed in the Unicode engines,
                    // so a \(l|u)ccode\z@ assignment can name a character
                    // above 255 (LaTeX's TU composites do).
                    let mapped = self.eqtb.code_at(kind, u32::from(c));
                    match u32::try_from(mapped).ok().and_then(char::from_u32) {
                        // A zero mapping leaves the character alone
                        // (tex.web:23621).
                        Some(mapped) if mapped != '\0' => Token::Char(mapped, cat),
                        _ => token,
                    }
                }
                // A control sequence, and a parameter token inside a body,
                // are above `cs_token_flag + single_base` and are left alone.
                other => other,
            };
            out.push((token, span));
        }
        self.push_back_all(out);
    }
    /// The brace catcode a token stands for: `{` and `}` themselves, and a
    /// control sequence whose meaning `\let` copied from one -- TeX stores
    /// `\bgroup` as a `begin_group` command, so every scanner that compares
    /// `cur_cmd` with `left_brace` sees it as the brace it is.
    fn brace_cat(&self, token: &Token) -> Option<Catcode> {
        match token {
            Token::Char(_, Catcode::BeginGroup) => Some(Catcode::BeginGroup),
            Token::Char(_, Catcode::EndGroup) => Some(Catcode::EndGroup),
            Token::Cs(cs) => match self.eqtb.get(*cs) {
                Meaning::CharToken {
                    ch: '{',
                    cat: Catcode::BeginGroup,
                } => Some(Catcode::BeginGroup),
                Meaning::CharToken {
                    ch: '}',
                    cat: Catcode::EndGroup,
                } => Some(Catcode::EndGroup),
                _ => None,
            },
            _ => None,
        }
    }

    /// The `\span` rule of an alignment preamble (`get_preamble_token`,
    /// tex.web:15442): the token after `\span` is expanded once, and the
    /// token the preamble keeps is the one read next -- the first token of
    /// its expansion.  A protected macro takes part here: protection only
    /// stops the expanded-list scanners, not `get_x_token`.
    pub fn expand_once_next(&mut self, first: Token) -> Option<Token> {
        if !self.would_expand_token(first) {
            return Some(first);
        }
        let cs = match first {
            Token::Cs(cs) => cs,
            Token::Char(c, Catcode::Active) => {
                self.lexer.interner_mut().intern_active(u32::from(c))
            }
            _ => return Some(first),
        };
        if !self.expand_one(cs) {
            return Some(first);
        }
        self.next_token()
    }

    /// `scan_toks` (`tex.web:12196`) with `macro_def=false`: one group of
    /// tokens with the braces stripped.  `\message` expands its argument,
    /// which is what the `expand` flag asks for.
    pub fn scan_tokens(&mut self, expand: bool) -> Vec<Spanned> {
        let saved_scanner = std::mem::replace(&mut self.scanner, ScanStatus::Absorbing);
        let result = self.scan_tokens_inner(expand);
        self.scanner = saved_scanner;
        result
    }

    fn scan_tokens_inner(&mut self, expand: bool) -> Vec<Spanned> {
        // `scan_left_brace` (tex.web:8194) expands, and skips spaces and
        // `\relax` on the way: `\toks0=\expandafter{\a}` stores the
        // expansion of `\a`, and `\toks1=\relax{\a}` stores `\a`
        // itself.  This holds even when the body is not expanded, because the
        // brace is looked for before the body is scanned.
        let first = loop {
            match self.next_expanded_nonspace() {
                Some((Token::Cs(cs), _)) if self.eqtb.get(cs) == Meaning::Relax => continue,
                other => break other,
            }
        };
        let Some(first) = first else {
            self.diag(DiagnosticKind::MissingBrace);
            return Vec::new();
        };
        if self.brace_cat(&first.0) != Some(Catcode::BeginGroup) {
            // `scan_toks` wants a brace; TeX reports one missing, inserts it,
            // and scans on to the matching `}`.  Scanning on swallows the rest
            // of the input after a stray `\toks0=x`, so this takes the one
            // token and reports instead — the same diagnosis, one token
            // instead of a whole file.
            self.diag_at(DiagnosticKind::MissingLeftBrace, first.1);
            return vec![first];
        }
        let mut out = Vec::new();
        let mut depth = 1;
        loop {
            let part = if expand {
                match self.next_part() {
                    Some(Part::One(token)) => Some(vec![token]),
                    Some(Part::Spliced(tokens)) => Some(tokens),
                    None => None,
                }
            } else {
                self.next_spanned().map(|t| vec![t])
            };
            let Some(part) = part else {
                break;
            };
            for (token, span) in part {
                // Only a character token counts towards the balance: a
                // control sequence whose meaning is a brace (`\bgroup`)
                // is stored as itself and does not close the scan
                // (tex.web:9350 tests `cur_tok<right_brace_limit`).
                match token {
                    Token::Char(_, Catcode::BeginGroup) => {
                        depth += 1;
                        out.push((token, span));
                    }
                    Token::Char(_, Catcode::EndGroup) => {
                        depth -= 1;
                        if depth == 0 {
                            return out;
                        }
                        out.push((token, span));
                    }
                    _ => out.push((token, span)),
                }
            }
        }
        self.diag(DiagnosticKind::MissingBrace);
        out
    }

    /// `write_out`'s scan (tex.web:24847): expand a token list that was
    /// stored in a whatsit, with the meanings the macros have now.
    ///
    /// TeX puts the list into the input behind a `\endwrite` sentinel and
    /// calls `scan_toks(false,true)`, so the expansion stops at the list.
    /// This sets the current input aside for the same reason: the list is
    /// complete, and a write that runs away must end where the list ends.
    pub fn expand_token_list(&mut self, tokens: &[Token]) -> Vec<Spanned> {
        let spanned: Vec<Spanned> = tokens
            .iter()
            .map(|&token| (token, SourceSpan::SYNTHETIC))
            .collect();
        let outer_context = if self.lexer.has_file_source() {
            Some(self.context_entries())
        } else {
            None
        };
        let outer_line = {
            let line = self.lexer.line();
            (line != 0).then_some(line)
        };
        let saved = self.lexer.isolate_input();
        let saved_meta = std::mem::take(&mut self.context_meta);
        let saved_isolated = self.isolated_context.replace(outer_context.unwrap_or_default());
        let saved_line = self.isolated_line;
        self.isolated_line = outer_line;
        self.push_tokens_as(spanned, TokenListKind::Write);
        let mut out = Vec::new();
        while let Some(part) = self.next_part() {
            match part {
                Part::One(token) => out.push(token),
                Part::Spliced(list) => out.extend(list),
            }
        }
        self.lexer.restore_input(saved);
        self.context_meta = saved_meta;
        self.isolated_context = saved_isolated;
        self.isolated_line = saved_line;
        out
    }

    /// One step of `@<Expand the next part of the input@>` (`tex.web:9399`):
    /// `get_next` and then `expand`, except that `\the` and `\unexpanded`
    /// splice their tokens into the list being built instead of inserting them
    /// into the input, where the next `get_x_token` would expand them again.
    /// A protected macro is not expanded either: it stays in the list as
    /// itself (`etex.ch:2754`).
    ///
    /// The difference between the two cases matters to a definition body:
    /// `\the`, `\unexpanded` and `\detokenize` link their list straight into
    /// the body (`tex.web:9399`), so a `#` in it is never looked at again,
    /// while a token read one at a time goes through the `#` rule.
    fn next_part(&mut self) -> Option<Part> {
        loop {
            let (token, span, frozen) = self.next_raw()?;
            if frozen {
                return Some(Part::One((token, span)));
            }
            let token = self.active_to_cs(token);
            let Token::Cs(cs) = token else {
                return Some(Part::One((token, span)));
            };
            match self.eqtb.get(cs) {
                Meaning::Macro(id) if self.eqtb.macro_(id).protected => {
                    return Some(Part::One((token, span)));
                }
                Meaning::Primitive(Primitive::Unexpanded) => {
                    return Some(Part::Spliced(self.scan_tokens(false)));
                }
                Meaning::Primitive(Primitive::Directlua) => self.directlua(),
                Meaning::Primitive(Primitive::Luaescapestring) => self.lua_escape_string(),
                Meaning::Primitive(Primitive::Detokenize) => {
                    return Some(Part::Spliced(self.detokenize()));
                }
                Meaning::Primitive(Primitive::The) => {
                    return Some(Part::Spliced(self.the_toks_tokens(span)));
                }
                _ => {
                    if !self.expand_one(cs) {
                        return Some(Part::One((token, span)));
                    }
                    // The same budget as next_expanded: a scan of \expanded
                    // or \edef that runs away -- a macro that expands to
                    // itself -- has to stop somewhere, and TeX's limit is
                    // main memory (tex.web:1180).
                    if self.budget == 0 {
                        self.report_runaway();
                        self.diag(DiagnosticKind::ExpansionLimit);
                        self.limit_hit = true;
                        return None;
                    }
                    self.budget -= 1;
                }
            }
        }
    }

    // ------------------------------------------------------------
    // Assignments
    // ------------------------------------------------------------

    /// `\def`, `\gdef`, `\xdef`: the primitive has already been read.
    pub fn define(&mut self, kind: DefKind) {
        let prefixed = std::mem::take(&mut self.global);
        let forced = matches!(kind, DefKind::Gdef | DefKind::Xdef);
        // `\globaldefs` overrides `\global` and `\gdef` both ways
        // (tex.web:23200).
        let global = match self.eqtb.int_par(IntPar::GlobalDefs) {
            0 => forced || prefixed,
            defs => defs > 0,
        };
        let expand = matches!(kind, DefKind::Edef | DefKind::Xdef);
        let long = std::mem::take(&mut self.long);
        let outer = std::mem::take(&mut self.outer);
        let protected = std::mem::take(&mut self.protected);

        let Some(cs) = self.scan_definition_target() else {
            return;
        };
        let saved_warning = self.warning_cs.replace(cs);
        let mut param_text = Vec::new();
        let mut parameters = 0u8;
        // A hash followed by a left brace is not a parameter number: TeX
        // stores the brace as the last token of the parameter text, so it
        // becomes part of the last delimiter, and puts the same brace at the
        // end of the body (tex.web:9338).  That is what makes
        // \def\t12#101001#{...} a one-parameter macro whose call has to
        // spell 01001{.
        let mut hash_brace = false;
        let mut empty_body = false;
        loop {
            let Some((token, span)) = self.next_spanned() else {
                self.diag(DiagnosticKind::MissingBrace);
                self.warning_cs = saved_warning;
                return;
            };
            match token {
                Token::Char(_, Catcode::BeginGroup) => break,
                // `scan_def` (tex.web:9337): an end-group in the parameter
                // text is "Missing { inserted"; TeX interprets `\def\a}` as
                // `\def\a{}` and leaves the rest of the input to run as an
                // ordinary group.
                Token::Char(_, Catcode::EndGroup) => {
                    // `incr(align_state)` (tex.web:9351): the `}` was read
                    // (undoing its group close) and the definition is
                    // treated as having an empty `{}` body.
                    let state = self.lexer.align_state();
                    self.lexer.set_align_state(state + 1);
                    self.diag_at(DiagnosticKind::MissingLeftBrace, span);
                    empty_body = true;
                    break;
                }
                token if self.is_definition_parameter_token(token) => match self.next_spanned() {
                    Some((Token::Char(_, Catcode::BeginGroup), _)) => {
                        param_text.push(Token::Char('{', Catcode::BeginGroup));
                        hash_brace = true;
                        break;
                    }
                    Some((following, following_span)) => {
                        if parameters == 9 {
                            self.diag_at(DiagnosticKind::TooManyParameters, span);
                        } else {
                            parameters += 1;
                            let expected = char::from_digit(u32::from(parameters), 10)
                                .expect("parameters range from one to nine");
                            if following != Token::Char(expected, Catcode::Other) {
                                self.diag_at(
                                    DiagnosticKind::ParametersNotConsecutive,
                                    span,
                                );
                                self.push_back((following, following_span));
                            }
                            param_text.push(Token::Param(parameters));
                        }
                    }
                    None => {
                        self.diag(DiagnosticKind::MissingBrace);
                        self.warning_cs = saved_warning;
                        return;
                    }
                },
                other => param_text.push(other),
            }
        }

        let mut body = if empty_body {
            Vec::new()
        } else {
            self.scan_body(expand, parameters)
        };
        if hash_brace && !empty_body {
            body.push((
                Token::Char('{', Catcode::BeginGroup),
                SourceSpan::SYNTHETIC,
            ));
        }
        let id = self.eqtb.add_macro(Macro {
            param_text: Rc::from(param_text),
            body: Rc::from(body),
            long,
            outer,
            protected,
        });
        self.eqtb.set(cs, Meaning::Macro(id), global);
        // `set` took its own reference; the one `add_macro` handed out is
        // dropped now, as `\def` does with `def_ref` (tex.web:22824).
        self.eqtb.release_macro(id);
        self.warning_cs = saved_warning;
    }

    /// Scan a macro body.  `expand` is true for `\xdef`, whose body is
    /// expanded as it is stored.
    fn scan_body(&mut self, expand: bool, params: u8) -> Vec<Spanned> {
        let saved_scanner = std::mem::replace(&mut self.scanner, ScanStatus::Defining);
        let saved_runaway = std::mem::take(&mut self.runaway_definition);
        let mut body = Vec::new();
        let mut depth = 1;
        loop {
            // A body that reaches `mem_max` is one that never closes --
            // `\def\x{\x{...` or an `\edef` of a macro that expands to
            // itself.  TeX stops with a capacity error; without this the
            // list grows until the host runs out of memory.
            if body.len() >= MEM_MAX {
                self.diag(DiagnosticKind::CapacityExceeded);
                self.scanner = saved_scanner;
                self.runaway_definition = saved_runaway;
                return body;
            }
            let part = if expand {
                self.next_part()
            } else {
                self.next_spanned().map(Part::One)
            };
            let Some(part) = part else { break };
            let (token, span) = match part {
                // `\the`, `\unexpanded` and `\detokenize` are linked into the
                // body as they stand (`tex.web:9399`), so nothing in the list
                // is read again and a `#` in it stays a `#`: `\xdef\a#1{\unexpanded{#1}}`
                // stores `##1`, not the parameter (pdftex prints
                // `macro:#1->##1`).
                Part::Spliced(tokens) => {
                    self.runaway_definition.extend(tokens.iter().copied());
                    body.extend(tokens);
                    continue;
                }
                Part::One(token) => token,
            };
            match token {
                Token::Char(_, Catcode::BeginGroup) => {
                    depth += 1;
                    self.runaway_definition.push((token, span));
                    body.push((token, span));
                }
                Token::Char(_, Catcode::EndGroup) => {
                    depth -= 1;
                    if depth == 0 {
                        self.scanner = saved_scanner;
                        self.runaway_definition = saved_runaway;
                        return body;
                    }
                    self.runaway_definition.push((token, span));
                    body.push((token, span));
                }
                token if self.is_definition_parameter_token(token) => {
                    if let Some(token) = self.hash_parameter(expand, span, params, token) {
                        self.runaway_definition.push((token, span));
                        body.push((token, span));
                    }
                }
                other => {
                    self.runaway_definition.push((other, span));
                    body.push((other, span));
                }
            }
        }
        self.diag(DiagnosticKind::MissingBrace);
        self.scanner = saved_scanner;
        self.runaway_definition = saved_runaway;
        body
    }

    /// `@<Look for parameter number or \.{\#\#}@>` (`tex.web:9411`): the token
    /// after a `#` in a body.  A second `#` is one literal `#`; a digit makes
    /// a parameter; anything else is an error, and TeX drops the `#` and
    /// keeps the token it found (`cur_tok:=s` is not stored, so the token is
    /// read again by the loop -- here it is simply not returned).
    ///
    /// The token is read the way the body is being read: `\xdef` expands it
    /// (`get_x_token`, `tex.web:9413`), `\def` does not (`get_token`).
    fn is_definition_parameter_token(&self, token: Token) -> bool {
        match token {
            Token::Char(_, Catcode::Parameter) => true,
            Token::Cs(cs) => matches!(
                self.eqtb.get(cs),
                Meaning::Primitive(Primitive::Alignmark)
                    | Meaning::CharToken {
                        cat: Catcode::Parameter,
                        ..
                    }
            ),
            _ => false,
        }
    }

    fn hash_parameter(
        &mut self,
        expand: bool,
        at: SourceSpan,
        params: u8,
        original: Token,
    ) -> Option<Token> {
        let next = if expand {
            self.next_part()
        } else {
            self.next_spanned().map(Part::One)
        };
        let (token, rest) = match next {
            Some(Part::One(token)) => (token, Vec::new()),
            Some(Part::Spliced(mut tokens)) if !tokens.is_empty() => {
                let first = tokens.remove(0);
                (first, tokens)
            }
            Some(Part::Spliced(_)) | None => return None,
        };
        // `get_x_token` puts a spliced list on the input stack, so what it
        // did not take is read again by the body loop.
        self.push_back_all(rest);
        if self.is_definition_parameter_token(token.0) {
            return Some(token.0);
        }
        match token.0 {
            Token::Char(d, _) if ('1'..='9').contains(&d) && d as u8 - b'0' <= params => {
                Some(Token::Param(d as u8 - b'0'))
            }
            // `@<Look for parameter number...@>` (tex.web:9411): a `#`
            // followed by anything but `#` or a parameter number the
            // definition declares is an error.  TeX backs the offending
            // token up (`back_error`) and keeps the `#` as a literal token;
            // the body loop then reads the token again.  The hook machinery
            // relies on this report to detect bad `#n` references.
            _ => {
                self.push_back(token);
                self.diag_at(
                    DiagnosticKind::IllegalParameter {
                        name: self.warning_name(),
                    },
                    at,
                );
                Some(original)
            }
        }
    }

    /// `\glet` (luatex: `let_cmd` cur_chr 0): `\let` with the global
    /// prefix already set.
    pub fn glet(&mut self) {
        self.global = true;
        self.let_();
    }

    /// `\let` (`tex.web:12435`).
    pub fn let_(&mut self) {
        let global = self.take_global();
        let Some((name, span)) = self.next_r_token() else {
            self.diag(DiagnosticKind::NotACommand);
            return;
        };
        let Some(target) = self.control_sequence_of(name) else {
            self.diag_at(DiagnosticKind::NotACommand, span);
            return;
        };
        let mut source = self.next_nonspace();
        if matches!(source, Some((Token::Char('=', Catcode::Other), _))) {
            // Only one space token is skipped after the `=` (tex.web:22844),
            // not a run of them: a macro body can end in a space and the next
            // input token be a space as well, and the operand is then the
            // second one.  `\cs_set_eq:NN` relies on it -- its body ends with
            // `#1=~`, and under `\ExplSyntaxOn` a `~` is a space.
            source = self.next_spanned();
            if source
                .as_ref()
                .is_some_and(|(token, _)| self.is_blank(token))
            {
                source = self.next_spanned();
            }
        }
        let Some((token, span)) = source else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let meaning = self.meaning_of(token, span);
        self.eqtb.set(target, meaning, global);
    }

    /// `\futurelet` (`tex.web:22842`): `\futurelet\cs a b` gives `\cs`
    /// the meaning `b` has now, then puts `a` and `b` back, in that order.
    ///
    /// Two tokens are read because the one that is looked at is the one
    /// *after* the next: `\futurelet\@let@token\@ifnch` defines
    /// `\@let@token` from whatever follows `\@ifnch` and leaves both for
    /// the scanner.  Neither read expands.
    pub fn future_let(&mut self) {
        let global = self.take_global();
        let Some((name, span)) = self.next_r_token() else {
            self.diag(DiagnosticKind::NotACommand);
            return;
        };
        let Some(target) = self.control_sequence_of(name) else {
            self.diag_at(DiagnosticKind::NotACommand, span);
            return;
        };
        let Some(first) = self.next_spanned() else {
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let Some((second, span)) = self.next_spanned() else {
            self.push_back(first);
            self.diag(DiagnosticKind::MissingToken);
            return;
        };
        let meaning = self.meaning_of(second, span);
        // The stack is read last-in first-out, so the later token goes back
        // first.
        self.push_back((second, span));
        self.push_back(first);
        self.eqtb.set(target, meaning, global);
    }

    /// The meaning a token has now, as `\let` and `\futurelet` copy it.
    fn meaning_of(&mut self, token: Token, span: SourceSpan) -> Meaning {
        match token {
            Token::Cs(cs) => self.eqtb.get(cs),
            // An active character is a control sequence in disguise: `get_next`
            // turns it into the one that names it before `\let` sees it
            // (tex.web:7299), so what is copied is the meaning the character
            // has now -- `\def~{x}` then `\let\a=~` makes `\a` run x, and a
            // character with no meaning leaves the target undefined
            // (tex.web:22839).
            Token::Char(ch, Catcode::Active) => {
                let cs = self.lexer.interner_mut().intern_active(u32::from(ch));
                self.eqtb.get(cs)
            }
            // `\let\x=a` copies the token, not a meaning: `\x` becomes a
            // character with that catcode, so `\let\x={` opens a group.
            Token::Char(ch, cat) => Meaning::CharToken { ch, cat },
            Token::Param(_) => {
                self.diag_at(DiagnosticKind::MissingToken, span);
                Meaning::Undefined
            }
            // Unreachable: the read that produced this token consumed the
            // marker, so `\let` never has one to copy.
            Token::DontExpand => Meaning::Undefined,
        }
    }

    /// The control sequence a `\def` or `\let` names.
    fn control_sequence_of(&mut self, token: Token) -> Option<Cs> {
        match token {
            Token::Cs(cs) => Some(cs),
            Token::Char(c, Catcode::Active) => {
                Some(self.lexer.interner_mut().intern_active(u32::from(c)))
            }
            Token::Char(c, Catcode::Letter | Catcode::Other) => {
                Some(self.lexer.interner_mut().intern_single(u32::from(c)))
            }
            _ => None,
        }
    }

    /// Record the innermost open group's kind, for `\currentgrouptype`.
    pub fn set_group_type(&mut self, kind: i32) {
        self.group_type = kind;
    }

    /// Record where the page just shipped put its `\pdfsavepos`.
    pub fn set_last_position(&mut self, x: i32, y: i32) {
        self.last_x_pos = x;
        self.last_y_pos = y;
    }

    /// Record the current math style (LuaTeX's `m_style`), `None` outside math.
    pub fn set_math_style(&mut self, style: Option<u8>) {
        self.math_style = style;
    }

    /// Snapshot the page builder's insertion heights for `\insertht`.
    pub fn set_insert_heights(&mut self, heights: [i32; 256]) {
        self.insert_heights = heights;
    }

    /// Snapshot the per-language hyphenation settings for the scanners.
    pub fn set_hyphen_data(&mut self, data: &[prelum_hyphen::LanguageData]) {
        self.hyphen_data.clear();
        self.hyphen_data.extend_from_slice(data);
    }

    fn diag(&mut self, kind: DiagnosticKind) {
        let span = self.lexer.span();
        self.diag_at(kind, span);
    }

    #[track_caller]
    fn diag_at(&mut self, kind: DiagnosticKind, span: SourceSpan) {
        if matches!(kind, DiagnosticKind::MissingNumber) && self.scan_trace.is_some() {
            eprintln!("MISSING from {}", std::panic::Location::caller());
        }
        let context =
            if self.lexer.has_file_source() || self.isolated_context.is_some() {
                Some(self.context_entries())
            } else {
                None
            };
        let seq = self.bump_seq();
        self.diags.push(Diagnostic {
            kind,
            span,
            context,
            seq,
        });
    }
}

// ------------------------------------------------------------
// Fixed point
// ------------------------------------------------------------

/// 2^16 scaled points per point (`unity`, `tex.web:2177`).
const UNITY: i64 = 65_536;
/// 2^17, the accumulator step in `round_decimals` (`two`, `tex.web:2178`).
const TWO: i64 = 131_072;
/// The largest dimension TeX will produce (`max_dimen`).
const MAX_DIMEN: i32 = (1 << 30) - 1;
/// The largest number TeX knows (`infinity`, `@'17777777777`).
const INFINITY: i32 = i32::MAX;

/// One character as a token, the way `str_toks` does (`tex.web:9150`): a
/// space stays a space, everything else is catcode 12.  A Unicode engine
/// keeps a scalar whole; `pdftex` strings only hold byte-valued characters.
fn char_token(c: char, span: SourceSpan) -> Spanned {
    let cat = if c == ' ' {
        Catcode::Space
    } else {
        Catcode::Other
    };
    (Token::Char(c, cat), span)
}

/// One byte as a token.
fn string_token(b: u8, span: SourceSpan) -> Spanned {
    char_token(char::from(b), span)
}

/// A string as tokens, the printed form that `\the` inserts.
fn string_tokens(s: &str, span: SourceSpan) -> Vec<Spanned> {
    s.chars().map(|c| char_token(c, span)).collect()
}

/// A delimited parameter that is one group and nothing else, with its braces
/// off (tex.web:8162).  `m=1` there counts the group as one item, so the
/// braces come off only when the group is the *whole* parameter: `\def\a#1.{<#1>}`
/// shows `<y>` for `\a {y}.` but `<x{y}>` for `\a x{y}.`.  A group that merely
/// happens to end the parameter -- `x{y}` -- leaves `x` in front of it, and
/// stripping the first token then would swallow a token that is not a brace.
fn tidy_group(arg: &mut Vec<Spanned>) {
    // The group has to start at the first token; otherwise there is something
    // in front of it and the parameter is not a single item.  The token is
    // its catcode, not the character: `\lowercase` can remap the brace
    // character and keep the begin-group command (tex.web:8162 tests the
    // token range, not `{`).
    if !matches!(arg.first(), Some((Token::Char(_, Catcode::BeginGroup), _))) {
        return;
    }
    let mut depth = 0i32;
    for (at, (token, _)) in arg.iter().enumerate() {
        match token {
            Token::Char(_, Catcode::BeginGroup) => depth += 1,
            Token::Char(_, Catcode::EndGroup) => {
                depth -= 1;
                if depth == 0 {
                    // A group that closes before the end leaves the rest of
                    // the parameter outside it, so the braces stay.
                    if at + 1 == arg.len() {
                        arg.copy_within(1..at, 0);
                        arg.truncate(at - 1);
                    }
                    return;
                }
            }
            _ => {}
        }
    }
}

/// The operator between two terms of an expression (`o` in `scan_expr`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExprOp {
    /// The expression ended: `\relax`, `)`, or a token that is not an
    /// operator.
    End,
    Add,
    Sub,
    Mul,
    Div,
}

/// How deep parentheses may nest.  TeX's limit is `expand_depth`, 10000;
/// this is lower because each level is a Rust stack frame.
const EXPR_DEPTH: u32 = 500;

/// A value produced by the expression evaluator together with the pointer
/// identity of a glue specification, which TeX carries in the pointer itself.
#[derive(Clone, Debug)]
struct ExprValue {
    value: Value,
    glue_id: u32,
}

impl ExprValue {
    fn plain(value: Value) -> Self {
        Self { value, glue_id: 0 }
    }
}

/// The zero of a level, which is what an expression that overflowed becomes.
fn zero_value(level: Level) -> Value {
    match level {
        Level::Int => Value::Int(0),
        Level::Dimen => Value::Dimen(0),
        Level::Glue => Value::Glue(Glue::default()),
        Level::Mu => Value::MuGlue(Glue::default()),
        Level::Tok => Value::Int(0),
    }
}

/// `normalize_glue` (etex.ch:5172): a component of zero has a normal order,
/// so it prints without `plus` or `minus`.
fn normalize_glue(g: &mut Glue) {
    // Order zero is `normal`, the order of finite glue.
    if g.stretch == 0 {
        g.stretch_order = 0;
    }
    if g.shrink == 0 {
        g.shrink_order = 0;
    }
}

/// Whether a token is a decimal point.  TeX accepts `,` as well as `.`
/// (`continental_point_token`, `tex.web:8689`).
fn is_point(token: Token) -> bool {
    token == Token::Char('.', Catcode::Other) || token == Token::Char(',', Catcode::Other)
}

/// `round_decimals` (`tex.web:2189`): k decimal digits as a fraction in
/// 0..65536, correctly rounded.
fn round_decimals(digits: &[u8]) -> i64 {
    let mut a: i64 = 0;
    for &d in digits.iter().rev() {
        a = (a + i64::from(d) * TWO) / 10;
    }
    (a + 1) / 2
}

/// `xn_over_d` (`tex.web:2299`): x*n/d and its remainder.  WEB splits the
/// product to stay inside 32 bits; i64 makes that unnecessary.
fn xn_over_d(x: i64, n: i64, d: i64) -> (i64, i64) {
    let p = x * n;
    (p / d, p % d)
}

fn apply_sign(v: i32, negative: bool) -> i32 {
    if negative {
        -v
    } else {
        v
    }
}

// ------------------------------------------------------------
// Arithmetic on registers
// ------------------------------------------------------------

/// `mult_and_add` (`tex.web:2260`): `n*x + y`, or `None` for the
/// `arith_error` that TeX reports as "Arithmetic overflow".  Both callers
/// pass `infinity` as the bound, so the answer has to fit in an `i32`.
#[must_use]
pub fn mult_and_add(n: i32, x: i32, y: i32) -> Option<i32> {
    let (n, x) = if n < 0 {
        (n.wrapping_neg(), x.wrapping_neg())
    } else {
        (n, x)
    };
    if n == 0 {
        return Some(y);
    }
    let max = INFINITY;
    if x <= (max - y) / n && x.wrapping_neg() <= (max + y) / n {
        Some(n * x + y)
    } else {
        None
    }
}

/// `x_over_n` (`tex.web:2276`): `x/n` truncating toward zero, and
/// `None` for a division by zero.  TeX negates `x` when `n` is
/// negative and divides the positive magnitudes, which is why -7 divided by 2
/// is -3 and not -4.
#[must_use]
pub fn x_over_n(x: i32, n: i32) -> Option<i32> {
    if n == 0 {
        return None;
    }
    let (x, n) = if n < 0 {
        (x.wrapping_neg(), n.wrapping_neg())
    } else {
        (x, n)
    };
    Some(if x >= 0 {
        x / n
    } else {
        (x.wrapping_neg() / n).wrapping_neg()
    })
}

/// `@<Compute the sum of two glue specs@>` (`tex.web:23140`).  The first
/// argument is the scanned value and the second the register, because TeX
/// clears the order of a zero component on the scanned one before comparing.
#[must_use]
pub fn add_glue(scanned: Glue, register: Glue) -> Glue {
    let mut q = scanned;
    q.width = q.width.wrapping_add(register.width);
    if q.stretch == 0 {
        q.stretch_order = 0;
    }
    if q.stretch_order == register.stretch_order {
        q.stretch = q.stretch.wrapping_add(register.stretch);
    } else if q.stretch_order < register.stretch_order && register.stretch != 0 {
        q.stretch = register.stretch;
        q.stretch_order = register.stretch_order;
    }
    if q.shrink == 0 {
        q.shrink_order = 0;
    }
    if q.shrink_order == register.shrink_order {
        q.shrink = q.shrink.wrapping_add(register.shrink);
    } else if q.shrink_order < register.shrink_order && register.shrink != 0 {
        q.shrink = register.shrink;
        q.shrink_order = register.shrink_order;
    }
    q
}

/// `trap_zero_glue` (`tex.web:23099`): an all-zero specification becomes
/// `zero_glue`, whose orders are normal, so it prints as "0.0pt".
#[must_use]
pub fn trap_zero_glue(g: Glue) -> Glue {
    if g.width == 0 && g.stretch == 0 && g.shrink == 0 {
        Glue::default()
    } else {
        g
    }
}

/// `\multiply` on a glue register: every component is scaled and the orders
/// are left alone (`tex.web:23166`).
#[must_use]
pub fn mul_glue(g: Glue, n: i32) -> Option<Glue> {
    Some(Glue {
        width: mult_and_add(n, g.width, 0)?,
        stretch: mult_and_add(n, g.stretch, 0)?,
        shrink: mult_and_add(n, g.shrink, 0)?,
        ..g
    })
}

/// `\divide` on a glue register.
#[must_use]
pub fn div_glue(g: Glue, n: i32) -> Option<Glue> {
    Some(Glue {
        width: x_over_n(g.width, n)?,
        stretch: x_over_n(g.stretch, n)?,
        shrink: x_over_n(g.shrink, n)?,
        ..g
    })
}

// PORT STATUS: confidence=medium todos=0 spec=spec/expand.allium

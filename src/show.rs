//! The node-list printer: \showbox and \showlists.
//!
//! show_node_list (tex.web:3679) prints a box the way \showbox does, with
//! the indentation, the depth limit and the breadth limit TeX uses.  The
//! numbers are \print_scaled, so 6.83331 is a scaled point count divided by
//! 65536; glue prints its parameter name when the node remembers one.

use prelum_box::{
    is_running, print_scaled, Dimensions, Glue, GlueSetting, Node, Order, Scaled, Sign,
};

/// Sentinel stream numbers for the `\openout` and `\closeout` whatsits,
/// which share the `Node::Write` shape with deferred `\write`s but print
/// and run differently when the page ships.  Real streams are 0 to 17.
pub const OPENOUT_STREAM_BASE: i32 = 0x4000_0000;
pub const CLOSEOUT_STREAM_BASE: i32 = 0x5000_0000;
/// Sentinel streams for `\latelua` and `\lateluafunction` whatsits.
pub const LATE_LUA_CODE_STREAM: i32 = 0x6000_0000;
pub const LATE_LUA_FUNCTION_STREAM: i32 = 0x6100_0000;

/// One point, in scaled points.
const UNITY: i32 = 65_536;
use prelum_input::Lexer;
use prelum_math::{Atom, Bar, Class, Delimiter, Fraction, Item, Limits, Nucleus, Script};

use crate::eqtb::{Eqtb, IntPar};
use crate::interp::Mode;
use crate::print;

/// Internal tag values carried immediately before a kern node to keep the
/// e-TeX/pdfTeX kern subtype through layout.  They are never printed.
pub(crate) use prelum_box::{
    KERN_TAG_ACCENT, KERN_TAG_EXPLICIT, KERN_TAG_FONT, KERN_TAG_ITALIC,
    KERN_TAG_LEFT_MARGIN, KERN_TAG_RIGHT_MARGIN, LOCAL_PAR_TAG,
};
/// Marks an hlist as e-TeX's `dlist` (a display formula): show_box prints
/// `, display` and the node itself is not mirrored in right-to-left text.
pub(crate) const DISPLAY_TAG: u32 = 0x4b45_0003;

#[derive(Clone, Copy, PartialEq, Eq)]
enum KernSpelling {
    Normal,
    Explicit,
    Accent,
    Font,
    Italic,
    LeftMargin,
    RightMargin,
}

/// The language/hyphenmin triple packed into a paragraph language tag by
/// `prelum-par::language_tag`.  TeX prints this node as
/// `\\setlanguage<lang> (hyphenmin <left>,<right>)`.
fn language_tag_parts(id: u32) -> Option<(u8, u8, u8)> {
    if id & 0xff00_0000 != 0x4c00_0000 {
        return None;
    }
    Some((
        ((id >> 16) & 0xff) as u8,
        ((id >> 10) & 0x3f) as u8,
        ((id >> 4) & 0x3f) as u8,
    ))
}

fn kern_tag_kind(id: u32) -> Option<KernSpelling> {
    match id {
        KERN_TAG_EXPLICIT => Some(KernSpelling::Explicit),
        KERN_TAG_ACCENT => Some(KernSpelling::Accent),
        KERN_TAG_FONT => Some(KernSpelling::Font),
        KERN_TAG_ITALIC => Some(KernSpelling::Italic),
        KERN_TAG_LEFT_MARGIN => Some(KernSpelling::LeftMargin),
        KERN_TAG_RIGHT_MARGIN => Some(KernSpelling::RightMargin),
        _ => None,
    }
}

/// One level of the nest, as \showlists sees it.
pub struct LevelView<'a> {
    /// The mode of the level.
    pub mode: Mode,
    /// The line the level was entered on.
    pub line: i32,
    /// \prevdepth, for a vertical level.
    pub prevdepth: i32,
    /// \spacefactor, for a horizontal level.
    pub space_factor: i32,
    /// \prevgraf, printed after \prevdepth when it is not zero.
    pub prev_graf: i32,
    /// The level's list.  For the outermost level this is the page, which
    /// show_activities prints under `### current page:` (tex.web:19290).
    pub list: &'a [Node],
    /// `link(contrib_head)`: the contributions the page builder has not taken.
    /// TeX keeps them on a list of their own and prints them after the page
    /// under `### recent contributions:` (tex.web:4415); the output routine
    /// sees the material the fired page left over here.
    pub contributions: &'a [&'a Node],
    /// The page's running totals, for the outermost level, when it has
    /// measured something (tex.web:19290).
    pub page: Option<PageView>,
    /// The formula of a math level (`Mode::Math`).
    pub math: Option<MathView<'a>>,
}

/// One math level, as `\showlists` prints it.  TeX keeps the formula on the
/// list stack as noads; this engine keeps the scanned [`Item`]s and the
/// pending fraction fields in its math level, so the view hands them to the
/// printer directly.
pub struct MathView<'a> {
    /// `$$` rather than `$`: `showlists` names the level display math.
    pub display: bool,
    /// The list the level has built so far (the denominator after `\over`).
    pub items: &'a [Item],
    /// The numerator taken by `\over`, `\atop` or `\above`, if any.
    pub numerator: Option<&'a [Item]>,
    /// The fraction bar the pending fraction will draw.
    pub bar: Option<Bar>,
    /// The delimiters a delimited fraction will draw.
    pub delims: (Delimiter, Delimiter),
    /// The opening delimiter of the enclosing `\left` group, which TeX
    /// keeps in the pending fraction's numerator as a `left_noad`.
    pub left: Option<Delimiter>,
}

/// What show_activities says about the page after its list.
#[derive(Clone)]
pub struct PageView {
    /// `output_active`: the page is waiting for the routine of the last fire.
    pub held_over: bool,
    /// `page_contents>empty`: the page has been measured, so its totals and
    /// its insertion classes are printed (tex.web:19296).
    pub measured: bool,
    /// `page_total`.
    pub total: i32,
    /// `page_so_far[2..6]`, by order of infinity.
    pub stretch: [i32; 4],
    /// `page_shrink`.
    pub shrink: i32,
    /// `page_goal`.
    pub goal: i32,
    /// One entry per insertion class: the class, the height it adds (already
    /// weighted by `\count<n>`), and, when the class overflowed, how many
    /// insertions of it are on the page before the split.
    pub inserts: Vec<(u8, i32, Option<usize>)>,
}

/// The printer.  It borrows the tables because a glyph prints its font's
/// identifier and the escape character comes from the eqtb.
pub struct Printer<'a> {
    lexer: &'a Lexer,
    eqtb: &'a Eqtb,
    depth: i32,
    breadth: i32,
    out: String,
    kern_kind: Option<KernSpelling>,
    unset_boxes: bool,
    /// LuaTeX prints `, direction TLT` on every box.
    lua_direction: bool,
}

impl<'a> Printer<'a> {
    /// A printer limited by \showboxdepth and \showboxbreadth.
    #[must_use]
    pub fn new(lexer: &'a Lexer, eqtb: &'a Eqtb) -> Self {
        let depth = eqtb.int_par(IntPar::ShowBoxDepth);
        let mut breadth = eqtb.int_par(IntPar::ShowBoxBreadth);
        // show_box (tex.web:3894): a breadth of zero or less means five.
        if breadth <= 0 {
            breadth = 5;
        }
        Printer {
            lexer,
            eqtb,
            depth,
            breadth,
            out: String::new(),
            kern_kind: None,
            unset_boxes: false,
            lua_direction: lexer.personality() == prelum_input::Personality::LuaTeX,
        }
    }

    /// \showbox n (tex.web:23714): the header and the box, or "void".
    #[must_use]
    pub fn show_box(mut self, n: u16, node: Option<&Node>) -> String {
        self.out.push_str("> \\box");
        self.out.push_str(&n.to_string());
        self.out.push('=');
        match node {
            None => self.out.push_str("void"),
            Some(node) => {
                self.list(std::slice::from_ref(node), 0);
                self.out.push('\n');
            }
        }
        self.out
    }

    /// `show_box` (tex.web:3894): the box as the overfull warning prints it,
    /// at the current `\showboxdepth` and `\showboxbreadth`, with no
    /// `> \boxN=` header.  The listing starts with a newline, as
    /// `show_node_list` does.
    #[must_use]
    pub fn box_dump(mut self, node: &Node) -> String {
        self.list(std::slice::from_ref(node), 0);
        self.out
    }

    /// The overfull `\halign` prototype box: an hbox whose entries are the
    /// alignment's `unset_node`s (tex.web:3741 prints them as `\unsetbox`).
    #[must_use]
    pub fn alignment_dump(mut self, dims: Dimensions, list: &[Node]) -> String {
        self.out.push('\n');
        self.box_line("h", dims, 0, GlueSetting::NORMAL);
        self.unset_boxes = true;
        self.list(list, 1);
        self.out
    }

    /// The value `show_eqtb` prints after a box register's `=`
    /// (tex.web:4866): `void`, or the node at depth zero and breadth one.
    /// The node list starts with a newline, as `show_node_list` does.
    #[must_use]
    pub fn box_value(mut self, node: Option<&Node>) -> String {
        match node {
            None => String::from("void"),
            Some(node) => {
                self.depth = 0;
                self.breadth = 1;
                self.list(std::slice::from_ref(node), 0);
                self.out
            }
        }
    }

    /// `\showlists` (show_activities, tex.web:4394): every level, from the top
    /// of the nest down to the page, with the line it was entered on.
    #[must_use]
    pub fn show_lists(mut self, levels: &[LevelView<'_>]) -> String {
        // show_activities starts with `print_nl(""); print_ln`
        // (tex.web:4400), so the dump is always preceded by a blank line.
        self.out.push('\n');
        for level in levels {
            self.out.push_str("### ");
            if level.mode == Mode::Math {
                let display = level.math.as_ref().is_some_and(|math| math.display);
                self.out.push_str(if display { "display math mode" } else { "math mode" });
            } else {
                self.out.push_str(mode_name(level.mode));
            }
            self.out.push_str(" entered at line ");
            // The output routine's nest is entered at a negative line
            // (tex.web:19927), which is how show_activities marks it.
            self.out.push_str(&level.line.abs().to_string());
            if level.line < 0 {
                self.out.push_str(" (\\output routine)");
            }
            if let Some(math) = &level.math {
                if math.numerator.is_none() {
                    if let Some(left) = math.left {
                        self.out.push('\n');
                        self.out.push_str(&print::escape(self.eqtb));
                        self.out.push_str("left");
                        self.math_delimiter(left);
                    }
                }
                self.math_list(math.items, "");
                self.out.push('\n');
                if let Some(numerator) = math.numerator {
                    self.out.push_str("this will begin denominator of:");
                    self.out.push('\n');
                    self.math_fraction_header(math.bar, math.delims);
                    let history = String::from("\\");
                    if let Some(left) = math.left {
                        self.out.push('\n');
                        self.out.push_str(&history);
                        self.out.push_str(&print::escape(self.eqtb));
                        self.out.push_str("left");
                        self.math_delimiter(left);
                    }
                    if numerator.is_empty() && math.left.is_none() {
                        self.out.push('\n');
                        self.out.push_str(&history);
                        self.out.push_str("{}");
                    } else {
                        self.math_list(numerator, &history);
                    }
                    self.out.push('\n');
                }
                continue;
            }
            match &level.page {
                Some(page) => {
                    self.out.push_str("\n### current page:");
                    if page.held_over {
                        self.out.push_str(" (held over for next output)");
                    }
                    self.list(level.list, 0);
                    if page.measured {
                        self.totals(page);
                    }
                }
                None => self.list(level.list, 0),
            }
            if !level.contributions.is_empty() {
                self.out.push_str("\n### recent contributions:");
                self.list(level.contributions, 0);
            }
            self.out.push('\n');
            if !level.mode.is_horizontal() {
                if level.prevdepth == crate::interp::IGNORE_DEPTH {
                    self.out.push_str("prevdepth ignored");
                } else {
                    self.out.push_str("prevdepth ");
                    self.out.push_str(&print_scaled(level.prevdepth));
                }
                // The number of lines the last paragraph made, when there
                // is one (tex.web:4428).
                if level.prev_graf != 0 {
                    self.out.push_str(", prevgraf ");
                    self.out.push_str(&level.prev_graf.to_string());
                    self.out.push_str(if level.prev_graf == 1 {
                        " line"
                    } else {
                        " lines"
                    });
                }
                self.out.push('\n');
            } else {
                self.out.push_str("spacefactor ");
                self.out.push_str(&level.space_factor.to_string());
                self.out.push('\n');
            }
        }
        self.out
    }

    // ---- math lists (show_node_list, tex.web:13615-13752) ----

    fn math_list(&mut self, items: &[Item], history: &str) {
        if history.len() as i32 > self.depth {
            if !items.is_empty() {
                self.out.push_str(" []");
            }
            return;
        }
        let mut n = 0;
        for item in items {
            self.out.push('\n');
            self.out.push_str(history);
            n += 1;
            if n > self.breadth {
                self.out.push_str("etc.");
                return;
            }
            self.math_item(item, history);
        }
    }

    fn math_item(&mut self, item: &Item, history: &str) {
        match item {
            Item::Atom(atom) => self.math_atom(atom, history),
            Item::Style(style) => {
                let name = match (*style as u8) / 2 {
                    0 => "displaystyle",
                    1 => "textstyle",
                    2 => "scriptstyle",
                    _ => "scriptscriptstyle",
                };
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str(name);
            }
            Item::Choice {
                display,
                text,
                script,
                script_script,
            } => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("mathchoice");
                for (suffix, list) in [
                    ('D', display),
                    ('T', text),
                    ('S', script),
                    ('s', script_script),
                ] {
                    let branch = format!("{history}{suffix}");
                    self.math_list(list, &branch);
                }
            }
            Item::Middle(delimiter) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("middle");
                self.math_delimiter(*delimiter);
            }
            Item::Kern(width) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("kern");
                self.out.push_str(&print_scaled(*width));
            }
            Item::ExplicitKern(width) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("kern ");
                self.out.push_str(&print_scaled(*width));
            }
            Item::MuKern(width) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("mkern");
                self.out.push_str(&print_scaled(*width));
                self.out.push_str("mu");
            }
            Item::Penalty(value) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("penalty ");
                self.out.push_str(&value.to_string());
            }
            Item::Glue(glue) | Item::MuGlue(glue) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("glue");
                if matches!(item, Item::MuGlue(_)) {
                    self.out.push_str("(mskip)");
                }
                self.out.push(' ');
                self.out.push_str(&spec(glue));
            }
            Item::NonScript => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("glue(\\nonscript)");
            }
            Item::Leaders(leaders) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("leaders ");
                self.out.push_str(&spec(&leaders.glue));
            }
            Item::Node(node) => self.node(node, history.len() as i32),
        }
    }

    fn math_atom(&mut self, atom: &Atom, history: &str) {
        if let Nucleus::Fraction(fraction) = &atom.nucleus {
            self.math_fraction(fraction, history);
            return;
        }
        let name = match atom.class {
            Class::Ord => "mathord",
            Class::Op => "mathop",
            Class::Bin => "mathbin",
            Class::Rel => "mathrel",
            Class::Open => "mathopen",
            Class::Close => "mathclose",
            Class::Punct => "mathpunct",
            Class::Inner => "mathinner",
        };
        self.out.push_str(&print::escape(self.eqtb));
        self.out.push_str(name);
        match atom.limits {
            Limits::Normal => {}
            Limits::Always => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("limits");
            }
            Limits::Never => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("nolimits");
            }
        }
        match &atom.nucleus {
            Nucleus::Char(ch) => {
                let h = format!("{history}.");
                self.out.push('\n');
                self.out.push_str(&h);
                self.math_fam_char(ch.family, ch.ch);
            }
            Nucleus::Node(node) => {
                let h = format!("{history}.");
                self.out.push('\n');
                self.out.push_str(&h);
                self.node(node, h.len() as i32);
            }
            Nucleus::List(items) => {
                let h = format!("{history}.");
                if items.is_empty() {
                    self.out.push('\n');
                    self.out.push_str(&h);
                    self.out.push_str("{}");
                } else {
                    self.math_list(items, &h);
                }
            }
            Nucleus::LeftRight(lr) => {
                let h = format!("{history}.");
                self.out.push('\n');
                self.out.push_str(&h);
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("left");
                self.math_delimiter(lr.left);
                self.math_list(&lr.body, &h);
                self.out.push('\n');
                self.out.push_str(&h);
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("right");
                self.math_delimiter(lr.right);
            }
            Nucleus::Over(body) => self.math_delimited_body("overline", body, history),
            Nucleus::Under(body) => self.math_delimited_body("underline", body, history),
            Nucleus::Empty | Nucleus::Fraction(_) => {}
            _ => {}
        }
        self.math_script(atom.sup.as_ref(), '^', history);
        self.math_script(atom.sub.as_ref(), '_', history);
    }

    fn math_delimited_body(&mut self, name: &str, body: &[Item], history: &str) {
        self.out.push_str(&print::escape(self.eqtb));
        self.out.push_str(name);
        let h = format!("{history}.");
        if body.is_empty() {
            self.out.push('\n');
            self.out.push_str(&h);
            self.out.push_str("{}");
        } else {
            self.math_list(body, &h);
        }
    }

    fn math_script(&mut self, script: Option<&Script>, symbol: char, history: &str) {
        let Some(script) = script else {
            return;
        };
        let h = format!("{history}{symbol}");
        match script {
            Script::Char(ch) => {
                self.out.push('\n');
                self.out.push_str(&h);
                self.math_fam_char(ch.family, ch.ch);
            }
            Script::List(items) => {
                if items.is_empty() {
                    self.out.push('\n');
                    self.out.push_str(&h);
                    self.out.push_str("{}");
                } else {
                    self.math_list(items, &h);
                }
            }
        }
    }

    fn math_fraction(&mut self, fraction: &Fraction, history: &str) {
        self.math_fraction_header(Some(fraction.bar), (fraction.left, fraction.right));
        for (sign, items) in [("\\", &fraction.numerator), ("/", &fraction.denominator)] {
            let h = format!("{history}{sign}");
            if items.is_empty() {
                self.out.push('\n');
                self.out.push_str(&h);
                self.out.push_str("{}");
            } else {
                self.math_list(items, &h);
            }
        }
    }

    fn math_fraction_header(&mut self, bar: Option<Bar>, delims: (Delimiter, Delimiter)) {
        self.out.push_str(&print::escape(self.eqtb));
        self.out.push_str("fraction, thickness ");
        match bar.unwrap_or(Bar::Default) {
            Bar::Default => self.out.push_str("= default"),
            Bar::None => self.out.push_str(&print_scaled(0)),
            Bar::Thickness(t) => self.out.push_str(&print_scaled(t)),
        }
        if delims.0 != Delimiter::NULL {
            self.out.push_str(", left-delimiter ");
            self.math_delimiter(delims.0);
        }
        if delims.1 != Delimiter::NULL {
            self.out.push_str(", right-delimiter ");
            self.math_delimiter(delims.1);
        }
    }

    fn math_fam_char(&mut self, family: u8, ch: u32) {
        self.out.push_str(&print::escape(self.eqtb));
        self.out.push_str("fam");
        self.out.push_str(&family.to_string());
        self.out.push(' ');
        if let Some(c) = char::from_u32(ch) {
            self.out.push(c);
        }
    }

    fn math_delimiter(&mut self, delimiter: Delimiter) {
        let small = u32::from(delimiter.small.family & 0x0F) * 256
            + (delimiter.small.ch & 0xFF);
        let large = u32::from(delimiter.large.family & 0x0F) * 256
            + (delimiter.large.ch & 0xFF);
        let value = small * 0x1000 + large;
        self.out.push('"');
        self.out.push_str(&format!("{value:X}"));
    }

    /// The totals and the insertion classes of a page (tex.web:19273).
    fn totals(&mut self, page: &PageView) {
        self.out.push_str("\ntotal height ");
        self.out.push_str(&print_scaled(page.total));
        for (order, unit) in ["", "fil", "fill", "filll"].into_iter().enumerate() {
            if page.stretch[order] != 0 {
                self.out.push_str(" plus ");
                self.out.push_str(&print_scaled(page.stretch[order]));
                self.out.push_str(unit);
            }
        }
        if page.shrink != 0 {
            self.out.push_str(" minus ");
            self.out.push_str(&print_scaled(page.shrink));
        }
        self.out.push_str("\n goal height ");
        self.out.push_str(&print_scaled(page.goal));
        for (class, adds, split_after) in &page.inserts {
            self.out.push_str("\n\\insert");
            self.out.push_str(&class.to_string());
            self.out.push_str(" adds ");
            self.out.push_str(&print_scaled(*adds));
            if let Some(k) = split_after {
                self.out.push_str(", #");
                self.out.push_str(&k.to_string());
                self.out.push_str(" might split");
            }
        }
    }

    /// node_list_display: the prefix of periods, then the nodes.
    fn list<T: std::borrow::Borrow<Node>>(&mut self, nodes: &[T], level: i32) {
        if level > self.depth {
            if !nodes.is_empty() {
                self.out.push_str(" []");
            }
            return;
        }
        let mut n = 0;
        let mut pending_kern = None;
        let mut index = 0;
        while index < nodes.len() {
            let node = nodes[index].borrow();
            index += 1;
            if let Node::Tag(id) = node {
                if let Some(kind) = kern_tag_kind(*id) {
                    pending_kern = Some(kind);
                    continue;
                }
                if *id == DISPLAY_TAG {
                    continue;
                }
                if self.lua_direction && language_tag_parts(*id).is_some() {
                    continue;
                }
                if *id == prelum_box::PDF_REFXFORM_TAG {
                    if let Some(next) = nodes.get(index).map(std::borrow::Borrow::borrow) {
                        if matches!(next, Node::HList(_) | Node::VList(_)) {
                            self.out.push('\n');
                            for _ in 0..level {
                                self.out.push('.');
                            }
                            n += 1;
                            if n > self.breadth {
                                self.out.push_str("etc.");
                                return;
                            }
                            let dims = next.dims();
                            self.out.push_str(&print::escape(self.eqtb));
                            self.out.push_str("pdfrefxform(");
                            self.out.push_str(&print_scaled(dims.height));
                            self.out.push('+');
                            self.out.push_str(&print_scaled(dims.depth));
                            self.out.push_str(")x");
                            self.out.push_str(&print_scaled(dims.width));
                            index += 1;
                            pending_kern = None;
                            continue;
                        }
                    }
                    continue;
                }
            }
            self.out.push('\n');
            for _ in 0..level {
                self.out.push('.');
            }
            n += 1;
            if n > self.breadth {
                self.out.push_str("etc.");
                return;
            }
            self.kern_kind = pending_kern.take();
            self.node(node, level);
            self.kern_kind = None;
        }
    }

    fn node(&mut self, node: &Node, level: i32) {
        match node {
            Node::Glyph(g) => {
                let native = self
                    .eqtb
                    .font(g.font)
                    .metrics
                    .as_ref()
                    .and_then(|metrics| metrics.open_type())
                    .is_some();
                if native && !self.lua_direction {
                    if let Some(cs) = self.eqtb.font(g.font).id {
                        self.out
                            .push_str(&print::sprint_cs(self.lexer, self.eqtb, cs));
                    }
                    self.out.push_str(" glyph#");
                    self.out.push_str(&g.ch.to_string());
                } else {
                    self.font_and_char(g.font, g.ch);
                }
            }
            // tex.web:3840: the ligature's own character, then the characters
            // it replaced, with a bar for each implicit boundary that took
            // part.
            Node::Ligature(l) => {
                self.font_and_char(l.font, l.ch);
                self.out.push_str(" (ligature ");
                if l.boundaries > 1 {
                    self.out.push('|');
                }
                for &c in &l.components {
                    self.out.push_str(&print::print_char_with_lua(
                        self.eqtb,
                        u32::from(c),
                        self.lua_direction,
                    ));
                }
                if l.boundaries % 2 == 1 {
                    self.out.push('|');
                }
                self.out.push(')');
            }
            // A native word is a run of characters: the font, then the text
            // (xetex.web:4366).
            Node::Word(w) => {
                self.font_and_char(w.font, w.chars.first().copied().unwrap_or(0));
                for &c in w.chars.iter().skip(1) {
                    self.out.push_str(&print::print_char_with_lua(
                        self.eqtb,
                        c,
                        self.lua_direction,
                    ));
                }
            }
            Node::HList(b) => {
                let kind = if self.unset_boxes { "unset" } else { "h" };
                self.box_line(kind, b.dims, b.shift, b.setting);
                if matches!(b.list.first(), Some(Node::Tag(DISPLAY_TAG))) {
                    self.out.push_str(", display");
                }
                self.list(&b.list, level + 1);
            }
            Node::VList(b) => {
                self.box_line("v", b.dims, b.shift, b.setting);
                self.list(&b.list, level + 1);
            }
            Node::Rule(r) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str(if r.empty { "norule(" } else { "rule(" });
                self.rule_dimen(r.dims.height);
                self.out.push('+');
                self.rule_dimen(r.dims.depth);
                self.out.push_str(")x");
                self.rule_dimen(r.dims.width);
            }
            Node::Glue(g) => self.glue(g),
            // e-TeX's print_mark: a non-zero class prints as `\marks<n>`
            // (etex.ch:322-325); class 0 stays plain TeX's `\mark`.
            Node::Mark(m) => {
                self.out.push_str(&print::escape(self.eqtb));
                if m.class != 0 {
                    self.out.push_str("marks");
                    self.out.push_str(&m.class.to_string());
                } else {
                    self.out.push_str("mark");
                }
                self.out.push('{');
                let spanned: Vec<prelum_input::Spanned> = m
                    .text
                    .iter()
                    .map(|token| (*token, prelum_input::SourceSpan::SYNTHETIC))
                    .collect();
                self.out
                    .push_str(&print::show_tokens(self.lexer, self.eqtb, &spanned));
                self.out.push('}');
            }
            // print_write_whatsit (tex.web:24728): \write, then the stream
            // -- a number, * for the log and - for the terminal -- and the
            // text in braces.
            Node::Write(w) => {
                let esc = print::escape(self.eqtb);
                if w.stream == LATE_LUA_CODE_STREAM || w.stream == LATE_LUA_FUNCTION_STREAM {
                    self.out.push_str(&esc);
                    self.out.push_str(if w.stream == LATE_LUA_CODE_STREAM {
                        "late_lua "
                    } else {
                        "lateluafunction "
                    });
                    let spanned: Vec<prelum_input::Spanned> = w
                        .tokens
                        .iter()
                        .map(|token| (*token, prelum_input::SourceSpan::SYNTHETIC))
                        .collect();
                    self.out
                        .push_str(&print::show_tokens(self.lexer, self.eqtb, &spanned));
                } else if w.stream >= CLOSEOUT_STREAM_BASE {
                    self.out.push_str(&esc);
                    self.out.push_str("closeout");
                    self.out
                        .push_str(&(w.stream - CLOSEOUT_STREAM_BASE).to_string());
                } else if w.stream >= OPENOUT_STREAM_BASE {
                    self.out.push_str(&esc);
                    self.out.push_str("openout");
                    self.out
                        .push_str(&(w.stream - OPENOUT_STREAM_BASE).to_string());
                    self.out.push('=');
                    let spanned: Vec<prelum_input::Spanned> = w
                        .tokens
                        .iter()
                        .map(|token| (*token, prelum_input::SourceSpan::SYNTHETIC))
                        .collect();
                    self.out
                        .push_str(&print::show_tokens(self.lexer, self.eqtb, &spanned));
                } else {
                    self.out.push_str(&esc);
                    self.out.push_str("write");
                    match w.stream {
                        n if n < 16 => self.out.push_str(&n.to_string()),
                        16 => self.out.push('*'),
                        _ => self.out.push('-'),
                    }
                    self.out.push('{');
                    let spanned: Vec<prelum_input::Spanned> = w
                        .tokens
                        .iter()
                        .map(|token| (*token, prelum_input::SourceSpan::SYNTHETIC))
                        .collect();
                    self.out
                        .push_str(&print::show_tokens(self.lexer, self.eqtb, &spanned));
                    self.out.push('}');
                }
            }
            // print_spec (tex.web:13520): the bytes the driver will read.
            // Internal PDF whatsits print as the primitive that produced
            // them, the way pdfTeX's show_box names its extension nodes
            // (pdftex.web:35562-35633).
            Node::Special(s) => {
                let esc = print::escape(self.eqtb);
                match prelum_box::pdf_whatsit::decode(&s.text) {
                    Some(prelum_box::pdf_whatsit::PdfWhat::Save) => {
                        self.out.push_str(&esc);
                        self.out.push_str("pdfsave");
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::Restore) => {
                        self.out.push_str(&esc);
                        self.out.push_str("pdfrestore");
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::SetMatrix(data)) => {
                        self.out.push_str(&esc);
                        self.out.push_str("pdfsetmatrix{");
                        self.out.push_str(&String::from_utf8_lossy(data));
                        self.out.push('}');
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::Literal { mode, data }) => {
                        self.out.push_str(&esc);
                        self.out.push_str("pdfliteral");
                        match mode {
                            prelum_box::pdf_whatsit::LiteralMode::SetOrigin => {}
                            prelum_box::pdf_whatsit::LiteralMode::DirectPage => {
                                self.out.push_str(" page");
                            }
                            prelum_box::pdf_whatsit::LiteralMode::DirectAlways => {
                                self.out.push_str(" direct");
                            }
                        }
                        self.out.push('{');
                        self.out.push_str(&String::from_utf8_lossy(data));
                        self.out.push('}');
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::ColorStack {
                        stack,
                        command,
                        data,
                    }) => {
                        use prelum_box::pdf_whatsit::ColorStackCommand;
                        self.out.push_str(&esc);
                        self.out.push_str("pdfcolorstack ");
                        self.out.push_str(&stack.to_string());
                        match command {
                            ColorStackCommand::Set => {
                                self.out.push_str(" set {");
                                self.out.push_str(&String::from_utf8_lossy(data));
                                self.out.push('}');
                            }
                            ColorStackCommand::Push => {
                                self.out.push_str(" push {");
                                self.out.push_str(&String::from_utf8_lossy(data));
                                self.out.push('}');
                            }
                            ColorStackCommand::Pop => self.out.push_str(" pop"),
                            ColorStackCommand::Current => self.out.push_str(" current"),
                        }
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::Dest(data)) => {
                        self.out.push_str(&esc);
                        self.out.push_str("pdfdest ");
                        self.out.push_str(&String::from_utf8_lossy(data));
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::Extension(extension)) => {
                        use prelum_box::pdf_whatsit::PdfExtension;
                        self.out.push_str(&esc);
                        match extension {
                            PdfExtension::InterwordSpaceOn => {
                                self.out.push_str("pdfinterwordspaceon");
                            }
                            PdfExtension::InterwordSpaceOff => {
                                self.out.push_str("pdfinterwordspaceoff");
                            }
                            PdfExtension::FakeSpace => self.out.push_str("pdffakespace"),
                            PdfExtension::RunningLinkOff => {
                                self.out.push_str("pdfrunninglinkoff");
                            }
                            PdfExtension::RunningLinkOn => {
                                self.out.push_str("pdfrunninglinkon");
                            }
                            PdfExtension::SnapRefPoint => {
                                self.out.push_str("pdfsnaprefpoint");
                            }
                            PdfExtension::SnapYComp(ratio) => {
                                self.out.push_str("pdfsnapycomp ");
                                self.out.push_str(&ratio.to_string());
                            }
                            PdfExtension::EndThread => self.out.push_str("pdfendthread"),
                            PdfExtension::SnapY(glue) => {
                                self.out.push_str("pdfsnapy ");
                                self.out.push_str(&spec(&glue));
                                self.out.push_str(" 0.0");
                            }
                        }
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::RefObj(data)) => {
                        self.out.push_str(&esc);
                        self.out.push_str("pdfrefobj{");
                        self.out.push_str(&String::from_utf8_lossy(data));
                        self.out.push('}');
                    }
                    Some(prelum_box::pdf_whatsit::PdfWhat::Thread {
                        start,
                        named,
                        id,
                    }) => {
                        self.out.push_str(&esc);
                        self.out.push_str(if start {
                            "pdfstartthread"
                        } else {
                            "pdfthread"
                        });
                        self.out.push_str("(*+*)x*");
                        if named {
                            self.out.push_str(" name{");
                            self.out.push_str(&String::from_utf8_lossy(id));
                            self.out.push('}');
                        } else {
                            self.out.push_str(" num");
                            self.out.push_str(&String::from_utf8_lossy(id));
                        }
                    }
                    None => {
                        self.out.push_str(&esc);
                        self.out.push_str("special{");
                        self.out.push_str(&String::from_utf8_lossy(&s.text));
                        self.out.push('}');
                    }
                }
            }
            // The whatsit itself says nothing; pdfTeX lists its name.
            Node::SavePos => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("pdfsavepos");
            }
            Node::Tag(id) => {
                if let Some((language, left, right)) = language_tag_parts(*id) {
                    if !self.lua_direction {
                        self.out.push_str(&print::escape(self.eqtb));
                        self.out.push_str(&format!(
                            "setlanguage{language} (hyphenmin {left},{right})"
                        ));
                    }
                } else if *id == LOCAL_PAR_TAG {
                    self.out.push_str(&print::escape(self.eqtb));
                    self.out.push_str("localpar");
                    for line in [
                        "localinterlinepenalty=0",
                        "localbrokenpenalty=0",
                        "localleftbox=null",
                        "localrightbox=null",
                    ] {
                        self.out.push('\n');
                        for _ in 0..=level {
                            self.out.push('.');
                        }
                        self.out.push_str(&print::escape(self.eqtb));
                        self.out.push_str(line);
                    }
                } else if *id == prelum_box::PDF_REFXFORM_TAG {
                    // The form itself is printed by the list loop.
                } else {
                    // A host's tag is not a TeX node; the printer names it so
                    // a host debugging its own list can see it.
                    self.out.push_str(&print::escape(self.eqtb));
                    self.out.push_str("tag");
                    self.out.push_str(&id.to_string());
                }
            }
            // `\mathon` and `\mathoff` print as their names, and say what
            // `\mathsurround` put between them (tex.web:3831).
            Node::Math(m) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str(if m.before { "mathon" } else { "mathoff" });
                if m.width != 0 {
                    self.out.push_str(", surrounded ");
                    self.out.push_str(&print_scaled(m.width));
                }
            }
            // A direction directive prints as the primitive that made it
            // (etex.ch:3865), which is what `\showbox` shows in e-TeX too:
            // the list keeps the source order and the writers do the
            // reversal.
            Node::Dir(kind) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str(kind.name());
            }
            // A leader is a glue node that knows what to repeat
            // (tex.web:22070).
            Node::Leaders(l) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str(match l.kind {
                    prelum_box::LeaderKind::Normal => "leaders",
                    prelum_box::LeaderKind::Centered => "cleaders",
                    prelum_box::LeaderKind::Expanded => "xleaders",
                    prelum_box::LeaderKind::Global => "gleaders",
                });
                self.out.push(' ');
                self.out.push_str(&spec(&l.glue));
                self.list(std::slice::from_ref(&l.leader), level + 1);
            }
            Node::Kern(w) => {
                // A normal kern has no space; explicit and accent kerns do
                // under plain TeX (tex.web:3813).  LuaTeX never separates the
                // value and names font, italic and accent kerns in parentheses.
                let kind = self.kern_kind.unwrap_or(KernSpelling::Normal);
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("kern");
                if !self.lua_direction && matches!(kind, KernSpelling::Explicit | KernSpelling::Accent)
                {
                    self.out.push(' ');
                }
                self.out.push_str(&print_scaled(*w));
                if self.lua_direction {
                    match kind {
                        KernSpelling::Accent => self.out.push_str(" (accent)"),
                        KernSpelling::Font | KernSpelling::Normal => {
                            self.out.push_str(" (font)")
                        }
                        KernSpelling::Italic => self.out.push_str(" (italic)"),
                        KernSpelling::LeftMargin => self.out.push_str(" (left margin)"),
                        KernSpelling::RightMargin => self.out.push_str(" (right margin)"),
                        KernSpelling::Explicit => {}
                    }
                } else {
                    match kind {
                        KernSpelling::Accent => self.out.push_str(" (for accent)"),
                        KernSpelling::LeftMargin => self.out.push_str(" (left margin)"),
                        KernSpelling::RightMargin => self.out.push_str(" (right margin)"),
                        KernSpelling::Normal
                        | KernSpelling::Explicit
                        | KernSpelling::Font
                        | KernSpelling::Italic => {}
                    }
                }
            }
            Node::Penalty(p) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("penalty ");
                self.out.push_str(&p.to_string());
            }
            Node::Discretionary(d) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("discretionary");
                if self.lua_direction {
                    let penalty = d.penalty.unwrap_or_else(|| {
                        if d.pre.is_empty() {
                            self.eqtb.int_par(IntPar::ExHyphenPenalty)
                        } else {
                            self.eqtb.int_par(IntPar::HyphenPenalty)
                        }
                    });
                    self.out.push_str(" (penalty ");
                    self.out.push_str(&penalty.to_string());
                    self.out.push(')');
                }
                if d.replace_count > 0 {
                    self.out.push_str(" replacing ");
                    self.out.push_str(&d.replace_count.to_string());
                }
                if self.lua_direction {
                    for (marker, list) in [
                        ('<', &d.pre),
                        ('>', &d.post),
                        ('=', &d.replace),
                    ] {
                        for node in list {
                            self.out.push('\n');
                            for _ in 0..=level {
                                self.out.push('.');
                            }
                            self.out.push(marker);
                            self.out.push(' ');
                            self.node(node, level + 1);
                        }
                    }
                } else {
                    if !d.pre.is_empty() {
                        self.list(&d.pre, level + 1);
                    }
                    if !d.post.is_empty() {
                        // TeX prefixes every post-break node with `|` at the
                        // discretionary's own indentation.
                        for node in &d.post {
                            self.out.push('\n');
                            for _ in 0..level {
                                self.out.push('.');
                            }
                            self.out.push('|');
                            self.node(node, level);
                        }
                    }
                }
            }
            // @<Display adjustment |p|@>: the escape, then the material at
            // the same level.  It only reaches a listing when a line is
            // shown before it is packed.
            Node::Adjust(list) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("vadjust");
                self.list(list, level + 1);
            }
            Node::Ins(ins) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("insert");
                self.out.push_str(&ins.class.to_string());
                self.out.push_str(", natural size ");
                self.out.push_str(&print_scaled(ins.height));
                self.out.push_str("; split(");
                self.out.push_str(&spec(&ins.split_top));
                self.out.push(',');
                self.out.push_str(&print_scaled(ins.split_depth));
                self.out.push_str("); float cost ");
                self.out.push_str(&ins.float_cost.to_string());
                self.list(&ins.list, level + 1);
            }
        }
    }

    /// \hbox(h+d)xw, with the glue set and the shift TeX prints after it.
    fn box_line(
        &mut self,
        kind: &str,
        dims: prelum_box::Dimensions,
        shift: Scaled,
        setting: GlueSetting,
    ) {
        self.out.push_str(&print::escape(self.eqtb));
        self.out.push_str(kind);
        self.out.push_str("box(");
        self.out.push_str(&print_scaled(dims.height));
        self.out.push('+');
        self.out.push_str(&print_scaled(dims.depth));
        self.out.push_str(")x");
        self.out.push_str(&print_scaled(dims.width));
        if setting.sign != Sign::Normal {
            self.out.push_str(", glue set ");
            if setting.sign == Sign::Shrinking {
                self.out.push_str("- ");
            }
            let num = setting.ratio.num().unsigned_abs();
            let den = setting.ratio.den().unsigned_abs();
            if num > 20_000u64 * den {
                if setting.ratio.num() >= 0 {
                    self.out.push('>');
                } else {
                    self.out.push_str("< -");
                }
                self.out.push_str(&print_scaled(20_000 * UNITY));
            } else {
                // LuaTeX stores `glue_set` as a C `float` (`glue_ratio` is
                // 32-bit there) and prints `round(unity * g)`; TeX's other
                // engines keep a double.
                let ratio = setting.ratio.num() as f64 / setting.ratio.den() as f64;
                let ratio = if self.lua_direction {
                    f64::from(ratio as f32)
                } else {
                    ratio
                };
                let product = ratio * f64::from(UNITY);
                let value = if product >= 0.0 {
                    (product + 0.5) as i64
                } else {
                    (product - 0.5) as i64
                };
                self.out.push_str(&print_scaled(value as Scaled));
            }
            match setting.order {
                Order::Normal => {}
                Order::Fil => self.out.push_str("fil"),
                Order::Fill => self.out.push_str("fill"),
                Order::Filll => self.out.push_str("filll"),
            }
        }
        if shift != 0 {
            self.out.push_str(", shifted ");
            self.out.push_str(&print_scaled(shift));
        }
        if self.lua_direction {
            self.out.push_str(", direction TLT");
        }
    }

    fn rule_dimen(&mut self, d: Scaled) {
        if is_running(d) {
            self.out.push('*');
        } else {
            self.out.push_str(&print_scaled(d));
        }
    }

    /// \glue(\baselineskip) 5.16669: the name only when the node remembers
    /// the parameter it came from (tex.web:3793).
    fn glue(&mut self, g: &Glue) {
        self.out.push_str(&print::escape(self.eqtb));
        self.out.push_str("glue");
        if let Some(name) = g.name {
            self.out.push('(');
            self.out.push_str(&print::escape(self.eqtb));
            self.out.push_str(&String::from_utf8_lossy(name));
            self.out.push(')');
        }
        self.out.push(' ');
        self.out.push_str(&spec(g));
    }

    /// print_font_and_char (tex.web:3752): the font's identifier, a space,
    /// then the character.
    fn font_and_char(&mut self, font: u16, ch: u32) {
        let id = self.eqtb.font(font).id;
        if let Some(cs) = id {
            self.out
                .push_str(&print::sprint_cs(self.lexer, self.eqtb, cs));
        }
        self.out.push(' ');
        self.out
            .push_str(&print::print_char_with_lua(self.eqtb, ch, self.lua_direction));
    }
}

/// `short_display` (tex.web:3541): the top-level outline of a list, used by
/// the overfull/underfull warning.  A glyph prints its font when the font
/// changes, boxes and whatnots are `[]`, a rule is `|`, glue is a space, math
/// is `$`, and a direction node is `[]` (etex.ch:293).  A ligature and a
/// discretionary print the characters they stand for.
#[must_use]
pub fn short_display(lexer: &Lexer, eqtb: &Eqtb, nodes: &[Node]) -> String {
    let mut out = String::new();
    let mut font = None;
    short_display_into(lexer, eqtb, nodes, &mut font, &mut out);
    out
}

fn short_display_into(
    lexer: &Lexer,
    eqtb: &Eqtb,
    nodes: &[Node],
    font: &mut Option<u16>,
    out: &mut String,
) {
    let mut index = 0;
    while index < nodes.len() {
        let node = &nodes[index];
        index += 1;
        match node {
            Node::Glyph(glyph) => {
                if *font != Some(glyph.font) {
                    match eqtb.font(glyph.font).id {
                        Some(cs) => out.push_str(&print::sprint_cs(lexer, eqtb, cs)),
                        None => out.push('*'),
                    }
                    out.push(' ');
                    *font = Some(glyph.font);
                }
                out.push_str(&print::print_char_with_lua(
                    eqtb,
                    glyph.ch,
                    lexer.personality() == prelum_input::Personality::LuaTeX,
                ));
            }
            // TeX follows `lig_ptr` into the characters the ligature replaced
            // (tex.web:3568).
            Node::Ligature(l) => {
                for &c in &l.components {
                    if *font != Some(l.font) {
                        if let Some(cs) = eqtb.font(l.font).id {
                            out.push_str(&print::sprint_cs(lexer, eqtb, cs));
                        } else {
                            out.push('*');
                        }
                        out.push(' ');
                        *font = Some(l.font);
                    }
                    out.push_str(&print::print_char_with_lua(
                        eqtb,
                        u32::from(c),
                        lexer.personality() == prelum_input::Personality::LuaTeX,
                    ));
                }
            }
            Node::Word(w) => {
                if *font != Some(w.font) {
                    match eqtb.font(w.font).id {
                        Some(cs) => out.push_str(&print::sprint_cs(lexer, eqtb, cs)),
                        None => out.push('*'),
                    }
                    out.push(' ');
                    *font = Some(w.font);
                }
                for &c in &w.chars {
                    out.push_str(&print::print_char_with_lua(
                        eqtb,
                        c,
                        lexer.personality() == prelum_input::Personality::LuaTeX,
                    ));
                }
            }
            Node::HList(_)
            | Node::VList(_)
            | Node::Ins(_)
            | Node::Write(_)
            | Node::Special(_)
            | Node::Mark(_)
            | Node::Adjust(_)
            | Node::SavePos
            | Node::Dir(_) => out.push_str("[]"),
            Node::Tag(id) => {
                // A language node is a whatsit in pdfTeX, and `short_display`
                // prints every whatsit as `[]` (pdftex.web:4150).  LuaTeX
                // keeps the language on its glyphs and has no such node.
                if language_tag_parts(*id).is_some()
                    && lexer.personality() != prelum_input::Personality::LuaTeX
                {
                    out.push_str("[]");
                }
            }
            Node::Rule(_) => out.push('|'),
            Node::Glue(glue) => {
                if glue.width != 0 || glue.stretch != 0 || glue.shrink != 0 {
                    out.push(' ');
                }
            }
            Node::Math(_) => out.push('$'),
            Node::Discretionary(d) => {
                short_display_into(lexer, eqtb, &d.pre, font, out);
                short_display_into(lexer, eqtb, &d.post, font, out);
                // A built line moved the replacement material to following
                // siblings (tex.web:3569 skips them here).
                if d.replace.is_empty() && d.replace_count > 0 {
                    index = index.saturating_add(d.replace_count as usize);
                }
            }
            // Kerns, penalties, leaders and anything else print nothing.
            _ => {}
        }
    }
}

/// print_spec with an empty unit (tex.web:2300): the width, then "plus" and
/// "minus" only when they are non-zero.
fn spec(g: &Glue) -> String {
    let mut s = print_scaled(g.width);
    for (amount, order, word) in [
        (g.stretch, g.stretch_order, " plus "),
        (g.shrink, g.shrink_order, " minus "),
    ] {
        if amount == 0 {
            continue;
        }
        s.push_str(word);
        s.push_str(&print_scaled(amount));
        match order {
            Order::Normal => {}
            Order::Fil => s.push_str("fil"),
            Order::Fill => s.push_str("fill"),
            Order::Filll => s.push_str("filll"),
        }
    }
    s
}

/// print_ASCII (tex.web:3720): a character of the font's own encoding.
/// print_mode (tex.web:3752): the mode's name, without the word "mode".
pub(crate) fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Vertical => "vertical mode",
        Mode::InternalVertical => "internal vertical mode",
        Mode::Horizontal => "horizontal mode",
        Mode::RestrictedHorizontal => "restricted horizontal mode",
        Mode::Math => "math mode",
    }
}

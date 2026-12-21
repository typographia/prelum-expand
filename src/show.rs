//! The node-list printer: \showbox and \showlists.
//!
//! show_node_list (tex.web:3679) prints a box the way \showbox does, with
//! the indentation, the depth limit and the breadth limit TeX uses.  The
//! numbers are \print_scaled, so 6.83331 is a scaled point count divided by
//! 65536; glue prints its parameter name when the node remembers one.

use prelum_box::{is_running, print_scaled, Glue, GlueSetting, Node, Order, Scaled, Sign};

/// One point, in scaled points.
const UNITY: i32 = 65_536;
use prelum_input::Lexer;

use crate::eqtb::{Eqtb, IntPar};
use crate::interp::Mode;
use crate::print;

/// One level of the nest, as \showlists sees it.
pub struct LevelView<'a> {
    /// The mode of the level.
    pub mode: Mode,
    /// The line the level was entered on.
    pub line: i32,
    /// \prevdepth, for a vertical level.
    pub prevdepth: i32,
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
            self.out.push_str(mode_name(level.mode));
            self.out.push_str(" entered at line ");
            // The output routine's nest is entered at a negative line
            // (tex.web:19927), which is how show_activities marks it.
            self.out.push_str(&level.line.abs().to_string());
            if level.line < 0 {
                self.out.push_str(" (\\output routine)");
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
            }
        }
        self.out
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
        for node in nodes {
            self.out.push('\n');
            for _ in 0..level {
                self.out.push('.');
            }
            n += 1;
            if n > self.breadth {
                self.out.push_str("etc.");
                return;
            }
            self.node(node.borrow(), level);
        }
    }

    fn node(&mut self, node: &Node, level: i32) {
        match node {
            Node::Glyph(g) => self.font_and_char(g.font, g.ch),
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
                    self.out
                        .push_str(&print::print_char_with(self.eqtb, u32::from(c)));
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
                    self.out
                        .push_str(&print::print_char_with(self.eqtb, c));
                }
            }
            Node::HList(b) => {
                self.box_line("h", b.dims, b.shift, b.setting);
                self.list(&b.list, level + 1);
            }
            Node::VList(b) => {
                self.box_line("v", b.dims, b.shift, b.setting);
                self.list(&b.list, level + 1);
            }
            Node::Rule(r) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("rule(");
                self.rule_dimen(r.dims.height);
                self.out.push('+');
                self.rule_dimen(r.dims.depth);
                self.out.push_str(")x");
                self.rule_dimen(r.dims.width);
            }
            Node::Glue(g) => self.glue(g),
            // print_mark (tex.web:3793): the class is not printed, because
            // plain TeX has only class 0.
            Node::Mark(m) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("mark{");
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
                self.out.push_str(&print::escape(self.eqtb));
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
            // print_spec (tex.web:13520): the bytes the driver will read.
            Node::Special(s) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("special{");
                self.out.push_str(&String::from_utf8_lossy(&s.text));
                self.out.push('}');
            }
            // The whatsit itself says nothing; pdfTeX lists its name.
            Node::SavePos => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("pdfsavepos");
            }
            // A host's tag is not a TeX node; the printer names it so a
            // host debugging its own list can see it.
            Node::Tag(id) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("tag");
                self.out.push_str(&id.to_string());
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
                });
                self.out.push(' ');
                self.out.push_str(&spec(&l.glue));
                self.list(std::slice::from_ref(&l.leader), level + 1);
            }
            Node::Kern(w) => {
                // An explicit kern is set off from the word by a space
                // (tex.web:3813).
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("kern ");
                self.out.push_str(&print_scaled(*w));
            }
            Node::Penalty(p) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("penalty ");
                self.out.push_str(&p.to_string());
            }
            Node::Discretionary(d) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("discretionary");
                self.list(&d.pre, level + 1);
                self.out.push('|');
                self.list(&d.post, level + 1);
            }
            // @<Display adjustment |p|@>: the escape, then the material at
            // the same level.  It only reaches a listing when a line is
            // shown before it is packed.
            Node::Adjust(list) => {
                self.out.push_str(&print::escape(self.eqtb));
                self.out.push_str("vadjust");
                self.list(list, level);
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
            let value = setting.ratio.apply(UNITY);
            self.out.push_str(&print_scaled(value));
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
            .push_str(&print::print_char_with(self.eqtb, ch));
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
    for node in nodes {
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
                out.push_str(&print::print_char_with(eqtb, glyph.ch));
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
                    out.push_str(&print::print_char_with(eqtb, u32::from(c)));
                }
            }
            Node::Word(w) => {
                for &c in &w.chars {
                    out.push_str(&print::print_char_with(eqtb, c));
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
            | Node::Dir(_)
            | Node::Tag(_) => out.push_str("[]"),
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

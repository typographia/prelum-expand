//! Alignments: \halign and \valign.
//!
//! Reference: init_align (tex.web:15327), align_peek (tex.web:15510),
//! init_row (tex.web:15532), init_col (tex.web:15560), fin_col
//! (tex.web:15587), fin_row (tex.web:15719) and fin_align (tex.web:15743).
//!
//! TeX threads the alignment through a save stack and seven globals.  This
//! engine keeps the same quantities in an `Alignment`, one per open alignment,
//! and builds the rows as data: an entry is packed when its column ends, and
//! the column widths are known only at `fin_align`, which is why the rows are
//! not boxes until then.

use super::{box_glue, Interpreter, Mode};
use crate::eqtb::{DimenPar, GluePar, IntPar, Meaning, Primitive};
use prelum_box::{is_running, Dimensions, Glue as BoxGlue, HList, Node, Target, VList};
use prelum_input::{Catcode, SourceSpan, Spanned, Token};

/// What ended a column: the token that fired the `v` template.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnEnd {
    /// An alignment tab, `&`.
    Tab,
    /// `\span`: the entry continues into the next column.
    Span,
    /// `\cr` or `\crcr`.
    Cr,
}

/// One column of the preamble: the template before `#`, the template after it,
/// and the tabskip glue that follows it.
struct AlignRecord {
    u: Vec<Token>,
    v: Vec<Token>,
    after_skip: BoxGlue,
    /// The natural width of the widest entry in this column, or `None` for
    /// TeX's `-infinity`.
    width: Option<i32>,
    /// `(j - i, w)`: an entry starting here and covering `j - i + 1` columns
    /// was `w` wide.
    spans: Vec<(usize, i32)>,
}

/// One entry of a row, already packed to its natural size.
struct Entry {
    list: Vec<Node>,
    /// How many columns the entry covers; 1 unless `\span` merged them.
    span: usize,
}

/// A row, as the boxes and glue between them.
struct Row {
    /// `tab_skips[i]` precedes `entries[i]`; there is one more than entries.
    tab_skips: Vec<BoxGlue>,
    entries: Vec<Entry>,
    /// The interline glue this row takes in the enclosing vertical list,
    /// measured when the row ends (`fin_row`, tex.web:15723).  `None` when
    /// `\prevdepth` says to ignore it, or for a `\valign`, whose columns
    /// are already stacked.
    interline: Option<BoxGlue>,
    /// The row's depth, which `fin_align` hands to the enclosing list as
    /// TeX's `aux_save` (tex.web:22620).
    depth: i32,
    /// Adjustment material detached from the entries when they were packed
    /// with `adjust_tail` set (tex.web:15667): it joins the enclosing
    /// vertical list right after this row's box.
    hoisted: Vec<Node>,
}

/// One item of the alignment: a row, or material `\noalign` contributed.
enum AlignItem {
    Row(Row),
    Node(Node),
}

/// The state of one open alignment.
pub(super) struct Alignment {
    /// The source line the alignment opened on, for the negative
    /// `pack_begin_line` alignment diagnostics use (tex.web:15780).
    line: i32,
    /// `InternalVertical` for `\halign`, `RestrictedHorizontal` for `\valign`.
    mode: Mode,
    /// The `to` or `spread` of the whole alignment.
    spec: Target,
    preamble: Vec<AlignRecord>,
    /// The tabskip before the first column (the preamble's leading glue).
    leading: BoxGlue,
    cur_align: usize,
    cur_span: usize,
    /// The periodic part of the preamble: where it starts, and how many
    /// columns it has.  Every column past the end repeats it in turn.
    cur_loop: Option<(usize, usize)>,
    items: Vec<AlignItem>,
    row: Row,
    end: ColumnEnd,
    /// Whether the current column is `\omit`ted.
    omit: bool,
    /// `align_state` before this alignment opened: `push_alignment` saves it
    /// and `pop_alignment` restores it (tex.web:15289), so a nested
    /// `\halign` inside an alignment cell gives the outer one its state back.
    saved_align_state: i32,
}

impl Alignment {
    fn vertical(&self) -> bool {
        self.mode == Mode::InternalVertical
    }

    /// The natural size an entry is measured by: its width for `\halign`, its
    /// height for `\valign`.
    fn measure(&self, dims: Dimensions) -> i32 {
        if self.vertical() {
            dims.width
        } else {
            dims.height
        }
    }
}

impl Interpreter {
    /// `init_align` (tex.web:15327).
    pub(super) fn init_align(&mut self, command: prelum_input::Cs, halign: bool) {
        let mode = if halign {
            Mode::InternalVertical
        } else {
            Mode::RestrictedHorizontal
        };
        // `push_alignment` (tex.web:15284) saves align_state before
        // `scan_spec` reads the alignment's own `{`.  Saving it afterwards
        // would count that brace twice: the closing brace read by align_peek
        // has already undone it, so the enclosing alignment would end up one
        // brace too deep and miss its next tab.
        let saved_align_state = self.ex.align_state();
        let spec = self.scan_box_spec();
        // `scan_spec` opens the alignment's outer group before the brace
        // (tex.web:12875).
        let outer_line = self.ex.lexer().line();
        if !self.scan_left_brace() {
            return;
        }
        self.ex.begin_group();
        // A `\halign` inside a formula: the alignment's cells are read as
        // text, not as math, and the packed box becomes one atom of the
        // formula when it closes (`mmode+halign`, tex.web:21680).  In a
        // display it is the whole formula: anything already set there is
        // deleted (tex.web:15350).
        if halign {
            let dirty = self.math().is_some_and(|state| {
                state.display && (!state.items.is_empty() || state.numerator.is_some())
            });
            if dirty {
                self.diag(crate::diag::DiagnosticKind::ImproperHalignInDisplay);
                // `flush_math` (tex.web:15364): "So I've deleted the formulas
                // that preceded this alignment."  The display goes on with the
                // alignment alone.
                self.flush_math();
            }
        }
        self.push_group_with(
            super::Group::Align,
            super::GroupInfo {
                code: 6,
                line: outer_line,
                show: super::GroupShow::AlignOuter { halign, spec },
            },
        );
        self.ex.set_align_state(-1_000_000);
        let saved_scan = self.ex.begin_alignment_scan(command);
        let (leading, preamble, loop_at) = self.scan_preamble();
        self.ex.restore_scan(saved_scan);
        let cur_loop = loop_at.map(|start| (start, preamble.len() - start));
        self.aligns.push(Alignment {
            line: outer_line as i32,
            mode,
            spec,
            preamble,
            leading,
            cur_align: 0,
            cur_span: 0,
            cur_loop,
            items: Vec::new(),
            row: Row {
                tab_skips: Vec::new(),
                entries: Vec::new(),
                interline: None,
                depth: 0,
                hoisted: Vec::new(),
            },
            end: ColumnEnd::Cr,
            omit: false,
            saved_align_state,
        });
        let first_v = self
            .aligns
            .last()
            .and_then(|a| a.preamble.get(a.cur_align))
            .map_or_else(Vec::new, |r| r.v.clone());
        self.ex.push_align_hook(first_v);
        // `new_save_level(align_group)` (tex.web:15338): the alignment keeps
        // two groups open, this one for the body and the one opened above it
        // for the specification and the preamble.  The first cell runs in
        // this group and `fin_col` replaces it with the next cell's, so the
        // preamble's assignments survive until `fin_align` and each cell's
        // end with the cell.
        self.ex.begin_group();
        self.push_group(super::Group::Align);
        // The alignment's own level: the rows are appended to it in the
        // alignment's mode, and they are set when the closing brace arrives.
        // In vertical modes the alignment keeps the enclosing list's
        // `\prevdepth`, so the first row's interline glue is measured
        // against the line before the alignment.  In a display the math
        // level's own value is "ignore", so TeX reaches past it to the
        // enclosing vertical level (tex.web:15343).
        let prev = if self.mode() == Mode::Math {
            self.levels
                .last()
                .map_or(super::IGNORE_DEPTH, |level| level.saved_prevdepth)
        } else {
            self.ex.eqtb().dimen_par(DimenPar::Prevdepth)
        };
        self.push_level(mode, self.ex.lexer().line() as i32);
        self.ex
            .eqtb_mut()
            .set_dimen_par(DimenPar::Prevdepth, prev, true);
        self.push_every_cr();
        self.align_peek();
    }

    /// `\everycr`, inserted after each `\cr` (tex.web:15733).
    fn push_every_cr(&mut self) {
        let tokens = self
            .ex
            .eqtb()
            .toks_par(crate::eqtb::ToksPar::EveryCr)
            .to_vec();
        if !tokens.is_empty() {
            self.ex
                .push_tokens_as(tokens, crate::expand::TokenListKind::EveryCr);
        }
    }

    /// A template, as the input tokens that will run it.
    fn spanned(&self, tokens: Vec<Token>) -> Vec<Spanned> {
        tokens
            .into_iter()
            .map(|t| (t, SourceSpan::SYNTHETIC))
            .collect()
    }

    /// `Scan the preamble and record it in the preamble list` (tex.web:15361).
    fn scan_preamble(&mut self) -> (BoxGlue, Vec<AlignRecord>, Option<usize>) {
        let leading = box_glue(self.ex.eqtb().glue_par(GluePar::TabSkip)).named(b"tabskip");
        let mut preamble: Vec<AlignRecord> = Vec::new();
        let mut loop_at: Option<usize> = None;
        let Some(mut token) = self.get_preamble_token() else {
            return (leading, preamble, loop_at);
        };
        loop {
            // The first token of each column goes through `u`; only a `\cr`
            // returned by `v` (where `align_state` was the alignment's own)
            // ends the preamble.  An empty preamble is still one column:
            // `\halign{\cr}` has a `\cr` inside the preamble, not an
            // immediate end.
            let column = preamble.len();
            let (u, _after_u) = self.scan_template_u(token, column, &mut loop_at);
            let (v, after_v) = self.scan_template_v();
            // The tabskip in force after the templates ran is the glue that
            // follows this column in the preamble list (tex.web:15382).
            let after_skip =
                box_glue(self.ex.eqtb().glue_par(GluePar::TabSkip)).named(b"tabskip");
            preamble.push(AlignRecord {
                u,
                v,
                after_skip,
                width: None,
                spans: Vec::new(),
            });
            token = after_v;
            if self.is_cr(&token) {
                break;
            }
            // A tab mark ended the `v` template: the next column starts.
            match self.get_preamble_token() {
                Some(next) => token = next,
                None => break,
            }
        }
        (leading, preamble, loop_at)
    }

    /// The `u` template: everything before `#` (tex.web:15461).
    fn scan_template_u(
        &mut self,
        first: Token,
        column: usize,
        loop_at: &mut Option<usize>,
    ) -> (Vec<Token>, Token) {
        let mut out = Vec::new();
        let mut token = first;
        loop {
            if self.is_param(&token) {
                return (out, token);
            }
            // A tab or \cr ends a template only at the alignment's own
            // brace level (`align_state=-1000000`); inside a group in the
            // preamble (tex.web:15461, 15481) it is an ordinary token.
            if (self.is_tab(&token) || self.is_cr(&token))
                && self.ex.align_state() == -1_000_000
            {
                // A tab at the very start of the first template opens the
                // periodic part of the preamble, and scanning continues
                // after it: TeX sets `cur_loop` and falls through
                // (tex.web:15466).  This is what makes `\span\preamble`
                // work when the macro body begins with `&`.
                if out.is_empty() && loop_at.is_none() && self.is_tab(&token) {
                    *loop_at = Some(column);
                    match self.get_preamble_token() {
                        Some(next) => {
                            token = next;
                            continue;
                        }
                        None => return (out, token),
                    }
                }
                // `Missing # inserted in alignment preamble`: `back_error`
                // backs the delimiter up, so the v template sees the same
                // tab mark or `\cr` and ends immediately.
                let span = self.ex.lexer().span();
                self.ex.push_back((token, span));
                self.diag_at(
                    crate::diag::DiagnosticKind::MissingSharpInPreamble,
                    span,
                );
                return (out, token);
            }
            // A space at the very start of a template is dropped.
            if !self.is_space(&token) || !out.is_empty() {
                out.push(token);
            }
            match self.get_preamble_token() {
                Some(next) => token = next,
                None => return (out, token),
            }
        }
    }

    /// The `v` template: everything after `#` up to the tab mark or `\cr`
    /// (tex.web:15481).
    fn scan_template_v(&mut self) -> (Vec<Token>, Token) {
        let mut out = Vec::new();
        loop {
            let Some(token) = self.get_preamble_token() else {
                return (out, Token::Char('}', Catcode::EndGroup));
            };
            if (self.is_tab(&token) || self.is_cr(&token))
                && self.ex.align_state() == -1_000_000
            {
                out.push(self.end_template());
                return (out, token);
            }
            if self.is_param(&token) {
                // `Only one # is allowed per tab`.
                self.diag(crate::diag::DiagnosticKind::OnlyOneSharp);
                continue;
            }
            out.push(token);
        }
    }

    /// `get_preamble_token` (tex.web:15422): `\tabskip` changes are scanned
    /// rather than copied, and `\span` is transparent.
    fn get_preamble_token(&mut self) -> Option<Token> {
        loop {
            // `get_token` hands a character back as the character, even when
            // the input had a control sequence that means one: `\@sharp` is
            // `\let\@sharp=#`, and the preamble is where it has to be a
            // `#` again (tex.web:15441 reads with `get_token`).
            let raw = self.ex.next_token()?;
            let mut token = self.char_token(raw);
            while self.is_span(&token) {
                // tex.web:15442: `get_token; if cur_cmd>max_command then
                // begin expand; get_token; end;` -- one expansion, then the
                // next token is what the preamble keeps.
                let raw = self.ex.next_token()?;
                let token_after = self.char_token(raw);
                let next = self.ex.expand_once_next(token_after)?;
                token = self.char_token(next);
            }
            if let Some(glue) = self.tabskip_assignment(&token) {
                // `if global_defs>0 then geq_define else eq_define`
                // (tex.web:15436): a positive `\globaldefs` makes the
                // preamble's `\tabskip` global, and a negative one leaves
                // it local.  The preamble scans tabskip without trapping
                // zero glue (tex.web:23000).
                let id = self.ex.scanned_glue_id();
                let global = self.ex.eqtb().int_par(IntPar::GlobalDefs) > 0;
                self.ex
                    .eqtb_mut()
                    .set_glue_par_raw(GluePar::TabSkip, glue, id, global);
                continue;
            }
            return Some(token);
        }
    }

    /// If the token assigns `\tabskip`, scan the value and return it.
    fn tabskip_assignment(&mut self, token: &Token) -> Option<crate::eqtb::Glue> {
        let Token::Cs(cs) = token else { return None };
        if !matches!(self.ex.eqtb().get(*cs), Meaning::GluePar(GluePar::TabSkip)) {
            return None;
        }
        self.ex.scan_keyword(b"=");
        Some(self.ex.scan_glue())
    }

    /// `align_peek` (tex.web:15510): after a `\cr`, decide between `\noalign`,
    /// the end of the alignment, and a new row.
    fn align_peek(&mut self) {
        loop {
            self.ex.set_align_state(1_000_000);
            let Some((token, span)) = self.ex.next_x_or_protected_nonspace() else {
                return;
            };
            if self.is_cr_cr(&token) {
                // `\crcr` directly after a `\cr` is ignored.
                continue;
            }
            if self.is_noalign(&token) {
                if !self.scan_left_brace() {
                    return;
                }
                let mode = self.aligns.last().map_or(Mode::Vertical, |a| a.mode);
                // TeX's `\noalign` opens no nest, only a save level
                // (tex.web:15514), so its material sees the alignment's
                // `\prevdepth` rather than the "ignore" a fresh level
                // starts with.
                let prev = self.ex.eqtb().dimen_par(DimenPar::Prevdepth);
                self.push_level(mode, self.ex.lexer().line() as i32);
                self.ex
                    .eqtb_mut()
                    .set_dimen_par(DimenPar::Prevdepth, prev, true);
                self.push_group(super::Group::AlignNoAlign);
                // TeX's `\noalign` does not push a nest: the current list is
                // the alignment's, whose tail is the unset node the last row
                // or column left (tex.web:15731), so `\lastnodetype` is the
                // unset node here.
                self.remember((0, crate::eqtb::Glue::default(), 0, 14));
                self.ex.begin_group();
                return;
            }
            if self.is_align_end(&token) {
                self.fin_align();
                return;
            }
            self.init_row();
            self.init_col(token, span);
            return;
        }
    }

    /// `init_row` (tex.web:15532).
    fn init_row(&mut self) {
        let Some(align) = self.aligns.last_mut() else {
            return;
        };
        align.row = Row {
            tab_skips: vec![align.leading],
            entries: Vec::new(),
            interline: None,
            depth: 0,
            hoisted: Vec::new(),
        };
        align.cur_align = 0;
        align.cur_span = 0;
        align.end = ColumnEnd::Cr;
        align.omit = false;
        let mode = if align.vertical() {
            Mode::RestrictedHorizontal
        } else {
            Mode::InternalVertical
        };
        // `init_span` (tex.web:15542): the entry gets a level of its own.
        self.push_level(mode, self.ex.lexer().line() as i32);
    }

    /// `init_col` (tex.web:15560): start the current column's `u` template.
    fn init_col(&mut self, token: Token, span: prelum_input::SourceSpan) {
        let omit = self.is_omit(&token);
        if omit {
            self.ex.set_align_state(0);
        } else {
            self.ex.push_back((token, span));
        }
        let Some(align) = self.aligns.last() else {
            return;
        };
        let u = if omit {
            Vec::new()
        } else {
            align.preamble[align.cur_align].u.clone()
        };
        let v = if omit {
            vec![self.end_template()]
        } else {
            align.preamble[align.cur_align].v.clone()
        };
        self.aligns.last_mut().expect("checked").omit = omit;
        self.ex.update_align_hook(v);
        if !omit {
            // The list has no end marker: running out is what sets
            // `align_state` to zero (tex.web:7007), so a look-ahead inside
            // the template sees the cell's first token.
            let spanned = self.spanned(u);
            self.ex.push_u_template(spanned);
        }
    }

    /// `fin_col` (tex.web:15587): package the entry and start the next column,
    /// or end the row.
    fn fin_col(&mut self) {
        let Some(align) = self.aligns.last_mut() else {
            return;
        };
        let q = align.cur_align;
        let p = q + 1;
        let end = align.end;
        let mut extra_tab = false;
        if p >= align.preamble.len() && end != ColumnEnd::Cr {
            if let Some((start, len)) = align.cur_loop {
                // `Lengthen the preamble periodically` (tex.web:15625): a
                // column past the end repeats the periodic part, one column
                // at a time.  `cur_loop` walks that part, so the second
                // extra column is the second column of the loop, not a copy
                // of the first.
                let at = start + (p - start) % len;
                let record = AlignRecord {
                    u: align.preamble[at].u.clone(),
                    v: align.preamble[at].v.clone(),
                    after_skip: align.preamble[at].after_skip,
                    width: None,
                    spans: Vec::new(),
                };
                align.preamble.push(record);
            } else {
                // `Extra alignment tab has been changed to \cr`.
                align.end = ColumnEnd::Cr;
                extra_tab = true;
            }
        }
        if extra_tab {
            self.diag(crate::diag::DiagnosticKind::ExtraAlignmentTab);
        }
        let vertical = self.aligns.last().is_some_and(|a| a.vertical());
        let end = match self.aligns.last() {
            Some(a) => a.end,
            None => return,
        };
        if end != ColumnEnd::Span {
            // `unsave; new_save_level(align_group)` (tex.web:15615): the
            // cell's group ends as the column does, and the next column gets
            // a fresh one.  TeX's save stack keeps the alignment's own group
            // below this one, so only what the cell assigned is restored --
            // not the preamble's `\tabskip` changes, which belong to the
            // alignment.  A `\span` column continues in the same group
            // (tex.web:15612), which is why this sits inside the test.
            self.pop_group();
            self.close_group();
            self.ex.begin_group();
            self.push_group(super::Group::Align);
            // A `\valign` entry is vertical material, so a character in it
            // opens a paragraph; it ends here.
            if self.mode() == Mode::Horizontal {
                self.end_graf();
            }
            // Package the entry into an unset box.
            let level = self.pop_level().expect("an entry level is open");
            let (entry_list, dims, hoisted) = if vertical {
                // `mode=-hmode`: package the entry with `adjust_tail` set
                // (tex.web:15667), moving its insertion, mark and
                // adjustment nodes to the alignment's vertical list.
                let (packed, hoisted) = HList::packed_detaching(
                    level.list,
                    Target::Natural,
                    prelum_box::Overfull::default(),
                );
                (packed.list, packed.dims, hoisted)
            } else {
                let dims = VList::natural(&level.list, 0);
                (level.list, dims, Vec::new())
            };
            let Some(align) = self.aligns.last_mut() else {
                return;
            };
            let span = align.cur_align + 1 - align.cur_span;
            align.row.hoisted.extend(hoisted);
            let entry = Entry {
                list: entry_list,
                span,
            };
            let w = align.measure(dims);
            // Record the width for the column, or for the span.
            if span == 1 {
                let slot = &mut align.preamble[align.cur_align].width;
                *slot = Some(slot.map_or(w, |old: i32| old.max(w)));
            } else {
                let record = &mut align.preamble[align.cur_span];
                let n = span - 1;
                match record.spans.iter_mut().find(|(k, _)| *k == n) {
                    Some(slot) => {
                        if w > slot.1 {
                            slot.1 = w;
                        }
                    }
                    None => {
                        record.spans.push((n, w));
                        record.spans.sort_by_key(|(k, _)| *k);
                    }
                }
            }
            align.row.entries.push(entry);
            let after = align.preamble[align.cur_align].after_skip;
            align.row.tab_skips.push(after);
            if end == ColumnEnd::Cr {
                self.fin_row();
                return;
            }
        }
        // The next column: `&` or `\span` moves to it.
        let Some(align) = self.aligns.last_mut() else {
            return;
        };
        let p = align.cur_align + 1;
        align.cur_align = p.min(align.preamble.len() - 1);
        align.cur_span = if end == ColumnEnd::Span {
            align.cur_span
        } else {
            align.cur_align
        };
        align.end = ColumnEnd::Cr;
        let mode = if align.vertical() {
            Mode::RestrictedHorizontal
        } else {
            Mode::InternalVertical
        };
        self.ex.set_align_state(1_000_000);
        // `init_span` pushes a level for the new column, but `\span` keeps
        // the one the entry is already in (tex.web:15612).
        if end != ColumnEnd::Span {
            self.push_level(mode, self.ex.lexer().line() as i32);
        }
        // `Get the next non-blank non-call token`, then start the template.
        let Some((token, span)) = self.ex.next_x_or_protected_nonspace() else {
            return;
        };
        self.init_col(token, span);
    }

    /// `fin_row` (tex.web:15719).
    fn fin_row(&mut self) {
        let Some(align) = self.aligns.last_mut() else {
            return;
        };
        let mut row = std::mem::replace(
            &mut align.row,
            Row {
                tab_skips: Vec::new(),
                entries: Vec::new(),
                interline: None,
                depth: 0,
                hoisted: Vec::new(),
            },
        );
        // TeX appends the row to the enclosing vertical list right here,
        // through `append_to_vlist` (tex.web:15723), so the interline glue
        // is measured against the `\prevdepth` the previous row and any
        // `\noalign` material left -- not against the last row's depth at
        // the end of the alignment.  plain.tex's `\overrightarrow` is the
        // case that shows: its `\noalign{\kern-\p@\nointerlineskip}`
        // makes the second row start at no distance at all, while measuring
        // at `fin_align` gives it a `\baselineskip`.
        if align.vertical() {
            let mut height = 0;
            let mut depth = 0;
            for entry in &row.entries {
                let dims = HList::natural(&entry.list);
                height = height.max(dims.height);
                depth = depth.max(dims.depth);
            }
            let prev = self.ex.eqtb().dimen_par(DimenPar::Prevdepth);
            if prev > super::IGNORE_DEPTH {
                let baseline = self.ex.eqtb().glue_par(GluePar::BaselineSkip);
                let d = baseline.width - prev - height;
                let limit = self.ex.eqtb().dimen_par(DimenPar::LineSkipLimit);
                row.interline = Some(if d < limit {
                    box_glue(self.ex.eqtb().glue_par(GluePar::LineSkip)).named(b"lineskip")
                } else {
                    let mut g = box_glue(baseline).named(b"baselineskip");
                    g.width = d;
                    g
                });
            }
            // `prev_depth:=depth(b)` (tex.web:20896): the next row, and any
            // `\noalign` material in between, sees this row's depth.
            self.ex
                .eqtb_mut()
                .set_dimen_par(DimenPar::Prevdepth, depth, true);
            row.depth = depth;
        }
        align.items.push(AlignItem::Row(row));
        self.push_every_cr();
        self.align_peek();
    }

    /// `fin_align` (tex.web:15743): compute the column widths, set every entry
    /// and append the alignment to the enclosing list.
    fn fin_align(&mut self) {
        let Some(mut align) = self.aligns.pop() else {
            return;
        };
        self.ex.pop_align_hook();
        // `pop_alignment` (tex.web:15300): the enclosing alignment gets its
        // own align_state back.  Without this a nested \halign leaves the
        // outer one's tabs and \cr unseen, as "Misplaced alignment tab".
        self.ex.set_align_state(align.saved_align_state);
        let widths = column_widths(&align.preamble);
        let preamble_list = self.prototype_list(&align, &widths);
        let prototype = if align.vertical() {
            let boxed = HList::packed(preamble_list.clone(), align.spec);
            let totals = prelum_box::hlist_totals(&preamble_list);
            let excess = i64::from(boxed.dims.width) - totals.width;
            if let Some(message) = self.pack_warning_message(
                false,
                excess,
                &totals.stretch,
                &totals.shrink,
                -align.line,
                !preamble_list.is_empty(),
            ) {
                self.report_alignment_preamble(message, boxed.dims, &preamble_list);
            }
            boxed.dims
        } else {
            VList::packed(preamble_list, align.spec, 0).dims
        };
        let vertical = align.vertical();
        let items = std::mem::take(&mut align.items);
        // `aux_save` in TeX's fin_align is the `\prevdepth` after the last
        // row, i.e. the depth of the last row; a display resumes with that
        // value (tex.web:22633).  Appending the rows resets the live
        // `\prevdepth`, so the depth travels on the row itself.
        let row_depth = items
            .iter()
            .rev()
            .find_map(|item| match item {
                AlignItem::Row(row) => Some(row.depth),
                AlignItem::Node(_) => None,
            })
            .unwrap_or_else(|| self.ex.eqtb().dimen_par(DimenPar::Prevdepth));
        // `nest[nest_ptr-1].mode_field=mmode`: an alignment inside a display
        // marks each row box as a dlist (etex.ch:1792), which show_box
        // prints as `, display`.
        let display = self.levels.len() >= 2
            && self.levels[self.levels.len() - 2]
                .math
                .as_ref()
                .is_some_and(|state| state.display);
        // The rows go back onto the alignment's own level.  A `\halign`'s
        // rows are hboxes on a vertical list, so they carry the interline
        // glue that `fin_row` measured for them (tex.web:15723); a
        // `\valign`'s columns are already stacked boxes.
        for item in items {
            match item {
                AlignItem::Node(node) => self.push_node(node),
                AlignItem::Row(row) => {
                    let node = self.set_row(&align, &row, &widths, &prototype, display);
                    if vertical {
                        // The glue was measured at `fin_row`; append it the
                        // way `append_to_vlist` does, without measuring
                        // again (tex.web:20896).
                        if let Some(glue) = row.interline {
                            let active = self.ex.eqtb().page().output_active;
                            self.push_node(Node::glue(glue));
                            if !active && self.ex.eqtb().page().output_active {
                                self.resume.push_back(node);
                                continue;
                            }
                        }
                        self.push_node(node);
                        for hoisted in row.hoisted {
                            self.push_node(hoisted);
                        }
                    } else {
                        self.push_node(node);
                    }
                }
            }
        }
        let mut level = self.pop_level().expect("the alignment level is open");
        // A rule with a running dimension extends to the boundaries of the
        // alignment (tex.web:15845).
        for node in &mut level.list {
            if let Node::Rule(r) = node {
                if is_running(r.dims.width) {
                    r.dims.width = prototype.width;
                }
                if is_running(r.dims.height) {
                    r.dims.height = prototype.height;
                }
                if is_running(r.dims.depth) {
                    r.dims.depth = prototype.depth;
                }
            }
        }
        // The finished rows (or columns, for `\valign`).  They are spliced
        // into the enclosing list rather than packed into a box of their own:
        // that is what makes a display alignment's rows sit on the page with
        // the same vertical structure as TeX's.
        let rows = level.list;
        // Two `align_group`s are open here (tex.web:15750): the one the last
        // `fin_col` opened for the cell that just ended, and the alignment's
        // own.  TeX unsaves both, and so restores what the alignment set in
        // its preamble along with the last cell's assignments.
        self.pop_group();
        self.close_group();
        self.pop_group();
        self.close_group();
        // Whether the alignment belongs to a formula is not a property of the
        // group but of the level under it: the formula keeps its own level,
        // and the packed alignment joins its mlist (tex.web:21680).
        let in_math = self.math().is_some();
        // `<Finish an alignment in a display>` (tex.web:22622): the
        // alignment is the display, so the `$$` is read here, and the
        // skips and penalties of a display go around the alignment
        // itself rather than around a formula that holds it.
        if display {
            // `\endeqnarray` puts `\global\advance...` between the
            // alignment's `\egroup` and the `$$`; `fin_align` runs those
            // assignments before it looks for the dollars (tex.web:22622).
            self.do_assignments();
            self.close_display_pair();
            self.pop_math_level();
            let pre = self.ex.eqtb().int_par(IntPar::PreDisplayPenalty);
            let post = self.ex.eqtb().int_par(IntPar::PostDisplayPenalty);
            let hold = self.levels.len() == 1 && !self.hold_page;
            if hold {
                self.hold_page = true;
            }
            self.push_node(Node::Penalty(pre));
            self.push_display_glue(GluePar::AboveDisplaySkip);
            for node in rows {
                self.push_node(node);
            }
            self.push_node(Node::Penalty(post));
            self.push_display_glue(GluePar::BelowDisplaySkip);
            self.ex
                .eqtb_mut()
                .set_dimen_par(DimenPar::Prevdepth, row_depth, true);
            if hold {
                self.hold_page = false;
            }
            self.resume_after_display();
        } else if in_math {
            // A formula cannot hold a `\halign` outside a display, but the
            // atom path still needs one box.
            let boxed = if vertical {
                Node::VList(VList::packed(rows, Target::Natural, 0))
            } else {
                Node::HList(HList::packed(rows, Target::Natural))
            };
            self.math_push(prelum_math::Item::Atom(prelum_math::Atom::new(
                prelum_math::Class::Ord,
                prelum_math::Nucleus::Node(boxed),
            )));
        } else {
            // The rows join the page or the enclosing vlist directly, so a
            // break may not fire between them (TeX links them with
            // `tail_append`).
            let hold = self.levels.len() == 1 && !self.hold_page;
            if hold {
                self.hold_page = true;
            }
            for node in rows {
                self.push_node(node);
            }
            // `aux:=aux_save` (tex.web:15992): the enclosing list's next box
            // measures its baseline glue from the last row's depth.
            if vertical {
                self.ex.eqtb_mut().set_dimen_par(
                    DimenPar::Prevdepth,
                    row_depth,
                    true,
                );
            }
            if hold {
                self.hold_page = false;
            }
        }
    }

    /// The prototype list: one empty box per column, at its final width,
    /// separated by the tabskip glue (tex.web:15814).  Packing it yields the
    /// alignment's dimensions and, for an overfull `\halign`, the warning
    /// box whose entries print as `\unsetbox`.
    fn prototype_list(&self, align: &Alignment, widths: &[i32]) -> Vec<Node> {
        let mut list = Vec::new();
        // The preamble list alternates tabskip glue and an unset box per
        // column: the leading glue, then each column followed by the glue its
        // template leaves in force (tex.web:15382, 15814).
        list.push(Node::glue(align.leading));
        for (i, w) in widths.iter().enumerate() {
            let mut b = HList::default();
            if align.vertical() {
                b.dims.width = *w;
            } else {
                b.dims.height = *w;
            }
            list.push(Node::HList(b));
            list.push(Node::glue(effective_after_skip(align, i)));
        }
        list
    }

    /// Set one row: every entry to its column's width, the tabskips as the
    /// prototype set them (tex.web:15880).
    fn set_row(
        &self,
        align: &Alignment,
        row: &Row,
        widths: &[i32],
        prototype: &Dimensions,
        display: bool,
    ) -> Node {
        let mut list: Vec<Node> = Vec::new();
        if display {
            list.push(Node::Tag(crate::show::DISPLAY_TAG));
        }
        // Where each real entry's box sits in `list`.  TeX gives every entry
        // the row's height and depth (or the column's width for \valign) when
        // it turns the unset boxes into hlists (tex.web:15937, 15958).  The
        // blank boxes of a \span are added afterwards and keep their zeros.
        let mut entries: Vec<usize> = Vec::new();
        let mut column = 0;
        for (i, entry) in row.entries.iter().enumerate() {
            list.push(Node::glue(row.tab_skips[i]));
            let span = entry.span.min(widths.len() - column);
            let first = widths[column];
            let mut target = first;
            for k in 1..span {
                target += effective_after_skip(align, column + k - 1).width
                    + widths[column + k];
            }
            if align.vertical() {
                // A `\halign` entry is an hbox as wide as its column.
                let mut b = HList::packed(entry.list.clone(), Target::To(target));
                b.dims.width = first;
                entries.push(list.len());
                list.push(Node::HList(b));
            } else {
                let mut b = VList::packed(entry.list.clone(), Target::To(target), 0);
                b.dims.height = first;
                entries.push(list.len());
                list.push(Node::VList(b));
            }
            // Blank boxes keep the columns that the entry spans in step.
            for k in 1..span {
                list.push(Node::glue(effective_after_skip(align, column + k - 1)));
                let mut b = HList::default();
                if align.vertical() {
                    b.dims.width = widths[column + k];
                } else {
                    b.dims.height = widths[column + k];
                }
                list.push(Node::HList(b));
            }
            column += span;
        }
        list.push(Node::glue(
            row.tab_skips.last().copied().unwrap_or(align.leading),
        ));
        if align.vertical() {
            // `height(r):=height(q); depth(r):=depth(q)`: every entry takes
            // the row's height and depth, not the maximum of its own content.
            // A strut in one column therefore sizes the running rules of the
            // next (tex.web:15937), which is what makes \hline's | rules
            // span the full row.
            let mut height = 0;
            let mut depth = 0;
            for &at in &entries {
                let d = list[at].dims();
                height = height.max(d.height);
                depth = depth.max(d.depth);
            }
            for &at in &entries {
                if let Node::HList(b) = &mut list[at] {
                    b.dims.height = height;
                    b.dims.depth = depth;
                }
            }
            Node::HList(HList::packed(list, Target::To(prototype.width)))
        } else {
            // \valign is the mirror image: every column takes the row's width
            // (tex.web:15958).
            let mut width = 0;
            for &at in &entries {
                width = width.max(list[at].dims().width);
            }
            for &at in &entries {
                if let Node::VList(b) = &mut list[at] {
                    b.dims.width = width;
                }
            }
            Node::VList(VList::packed(list, Target::To(prototype.height), 0))
        }
    }

    /// The end of a `\noalign` group: its material joins the alignment
    /// between two rows, and `align_peek` looks for what follows
    /// (tex.web:15514).
    pub(super) fn finish_noalign(&mut self, nodes: Vec<Node>) {
        if let Some(align) = self.aligns.last_mut() {
            for node in nodes {
                align.items.push(AlignItem::Node(node));
            }
        }
        self.align_peek();
    }

    // ------------------------------------------------------------
    // The token tests the alignment dispatch needs
    // ------------------------------------------------------------

    fn meaning(&self, token: &Token) -> Option<Primitive> {
        match token {
            Token::Cs(cs) => match self.ex.eqtb().get(*cs) {
                Meaning::Primitive(p) => Some(p),
                _ => None,
            },
            _ => None,
        }
    }

    fn is_cr(&self, token: &Token) -> bool {
        matches!(self.meaning(token), Some(Primitive::Cr | Primitive::Crcr))
    }

    fn is_cr_cr(&self, token: &Token) -> bool {
        matches!(self.meaning(token), Some(Primitive::Crcr))
    }

    fn is_tab(&self, token: &Token) -> bool {
        // A control sequence `\let` to a tab mark is a tab mark too: TeX's
        // scanner reads through the copied character, so `\ampersand@` in
        // amscd's CD cells must fire the column template at `align_state`
        // zero instead of reaching the math-mode diagnostic (tex.web:7264).
        matches!(self.meaning(token), Some(Primitive::Aligntab))
            || matches!(self.char_token(*token), Token::Char(_, Catcode::AlignTab))
    }

    fn is_param(&self, token: &Token) -> bool {
        matches!(self.meaning(token), Some(Primitive::Alignmark))
            || matches!(token, Token::Char(_, Catcode::Parameter))
    }

    fn is_space(&self, token: &Token) -> bool {
        matches!(token, Token::Char(_, Catcode::Space))
    }

    fn is_span(&self, token: &Token) -> bool {
        matches!(self.meaning(token), Some(Primitive::Span))
    }

    fn is_omit(&self, token: &Token) -> bool {
        matches!(self.meaning(token), Some(Primitive::Omit))
    }

    fn is_noalign(&self, token: &Token) -> bool {
        matches!(self.meaning(token), Some(Primitive::Noalign))
    }

    fn is_align_end(&self, token: &Token) -> bool {
        // `\egroup` and a character `\let` to `}` are right braces too:
        // TeX's `align_peek` reads with `get_next`, which turns a copied
        // character back into the character (tex.web:15510).
        matches!(self.char_token(*token), Token::Char(_, Catcode::EndGroup))
    }

    /// `\endtemplate`: the end of a `v` template (tex.web:15436).
    fn end_template(&self) -> Token {
        Token::Cs(self.end_template_cs)
    }

    /// The scanner's alignment hook: a tab mark, `\span` or `\cr` at
    /// `align_state` zero fires the `v` template (tex.web:15460).
    pub(super) fn align_intercept(&mut self, token: &Token) -> bool {
        let Some(align) = self.aligns.last() else {
            return false;
        };
        match self.meaning(token) {
            Some(Primitive::EndTemplate) => {
                // `mmode+endv` is a forbidden case (tex.web:20407): TeX
                // inserts `$` to close the formula and reads the token
                // again, which is how an alignment template that was left
                // open in math mode recovers.
                if self.math().is_some() {
                    if let Token::Cs(cs) = token {
                        self.insert_dollar_sign(Token::Cs(*cs), SourceSpan::SYNTHETIC);
                        return true;
                    }
                }
                if let Some(end) = self.ex.align_hook_end() {
                    if let Some(align) = self.aligns.last_mut() {
                        align.end = match end {
                            crate::expand::AlignScanEnd::Tab => ColumnEnd::Tab,
                            crate::expand::AlignScanEnd::Span => ColumnEnd::Span,
                            crate::expand::AlignScanEnd::Cr => ColumnEnd::Cr,
                        };
                    }
                }
                // partoken.ch: `vmode+endv, hmode+endv` emits the paragraph
                // token instead of ending the cell when partokencontext>1
                // and a paragraph is open.  The end-template token is put
                // back behind it and read again once the paragraph has ended.
                if self.mode() == Mode::Horizontal
                    && self.ex.eqtb().int_par(IntPar::PartokenContext) > 1
                {
                    let span = self.ex.lexer().span();
                    let par = Token::Cs(self.ex.partoken());
                    self.ex.push_back_all(vec![(par, span), (*token, span)]);
                    return true;
                }
                // The `endv` command that `get_x_token` made from
                // `\endtemplate`: `main_control` traces it and then runs
                // `do_endv`, which is `fin_col` here.
                self.trace_alignment_end();
                self.fin_col();
                true
            }
            Some(Primitive::Cr) if self.ex.align_state() == 0 => {
                self.fire_v(ColumnEnd::Cr);
                true
            }
            Some(Primitive::Crcr) if self.ex.align_state() == 0 => {
                self.fire_v(ColumnEnd::Cr);
                true
            }
            Some(Primitive::Span) if self.ex.align_state() == 0 => {
                self.fire_v(ColumnEnd::Span);
                true
            }
            _ if self.ex.align_state() == 0 && self.is_tab(token) => {
                self.fire_v(ColumnEnd::Tab);
                true
            }
            _ => {
                let _ = align;
                false
            }
        }
    }

    /// Insert the `v` template, or `\omit`'s empty one (tex.web:15570).
    fn fire_v(&mut self, end: ColumnEnd) {
        self.ex.set_align_state(1_000_000);
        let Some(align) = self.aligns.last_mut() else {
            return;
        };
        align.end = end;
        let tokens = if align.omit {
            vec![self.end_template()]
        } else {
            align.preamble[align.cur_align].v.clone()
        };
        let spanned = self.spanned(tokens);
        self.ex
            .push_tokens_as(spanned, crate::expand::TokenListKind::Template);
    }
}

/// The effective tabskip after column `i`: TeX zeroes the tabskip glue
/// following a column that never received an entry (`width(q)=null_flag`,
/// tex.web:15804), which is what keeps an unused periodic column's
/// trailing `\tabskip` out of the alignment width.
fn effective_after_skip(align: &Alignment, i: usize) -> BoxGlue {
    match align.preamble.get(i) {
        Some(record) if record.width.is_some() => record.after_skip,
        _ => BoxGlue::ZERO,
    }
}

/// `Compute the width of column j` (tex.web:15789): the widest entry that
/// starts at or before `j`, less the columns and tabskips in between.
fn column_widths(preamble: &[AlignRecord]) -> Vec<i32> {
    let n = preamble.len();
    let mut widths = vec![0; n];
    for j in 0..n {
        let mut best: Option<i32> = None;
        for i in 0..=j {
            let w = if i == j {
                preamble[i].width
            } else {
                preamble[i]
                    .spans
                    .iter()
                    .find(|(k, _)| i + k == j)
                    .map(|(_, w)| *w)
            };
            let Some(w) = w else { continue };
            let mut value = w;
            for k in i..j {
                let after = if preamble[k].width.is_some() {
                    preamble[k].after_skip.width
                } else {
                    0
                };
                value -= after + widths[k];
            }
            best = Some(best.map_or(value, |old: i32| old.max(value)));
        }
        widths[j] = best.unwrap_or(0);
    }
    widths
}

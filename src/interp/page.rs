//! The page builder: contributions, the breakpoints and fire_up.
//!
//! At every legal breakpoint TeX computes a cost from the badness of the page
//! and the penalty, remembers the cheapest break, and fires the page when the
//! cost is awful or the penalty ejects (tex.web:19552).  Firing packs the
//! material up to the break into a \vbox at \pagegoal and starts a new page
//! with the rest.
//!
//! A fired page goes to `\box255` and the `\output` routine runs; without an
//! `\output` it goes straight to the host-visible list `Interpreter::pages`,
//! which is what iniTeX does.
//!
//! A node reaches this module only when it is appended to the outermost
//! vertical list, which is the page.  A box inside a \vbox is packed by
//! prelum-box and never contributes on its own.

use std::collections::{BTreeMap, VecDeque};

use prelum_box::{is_running, print_scaled, Glue, Node, Target, VList, MAX_DIMEN};
use prelum_input::{SourceSpan, Spanned};

use crate::diag::DiagnosticKind;
use crate::eqtb::{DimenPar, GluePar, IntPar, PageContents, ToksPar};
use prelum_input::Token;

use super::{Group, Interpreter, Mode};

/// What happens to one insertion when the page fires.
#[derive(Clone, Copy)]
enum Taken {
    /// The whole list joins `\box<n>`.
    Whole,
    /// The list is cut at this index: the head joins `\box<n>` and the
    /// rest is held over.
    Split(usize),
    /// The page does not take the node at all.
    Held,
}

/// What the page has taken of one insertion class (tex.web:19199).
pub(super) struct PageInsert {
    /// The class, 0 to 254.
    pub class: u8,
    /// The height plus depth of the material taken so far.
    pub height: i32,
    /// `type(r) == split_up`: the class overflowed, so the material of a
    /// later insertion floats to the next page and pays
    /// `\floatingpenalty` (tex.web:19590).
    pub split: bool,
    /// `last_ins_ptr`: the index in the page list of the most recent
    /// insertion this class would at least partly take (tex.web:19183).
    pub last: Option<usize>,
    /// `best_ins_ptr`: the same fact at the cheapest break so far, so a
    /// page that breaks before a later insertion does not take it.
    pub best: Option<usize>,
    /// `broken_ins` and `broken_ptr`: the insertion that was split, and
    /// the index in its own list where the remainder starts (tex.web:19199).
    pub broken: Option<(usize, usize)>,
}

/// The cost of a break that cannot be taken (awful_bad).
const AWFUL_BAD: i32 = 1_073_741_823;
/// The largest finite badness (inf_bad).
const INF_BAD: i32 = 10_000;
/// \pagebreak's penalty (eject_penalty).
const EJECT_PENALTY: i32 = -10_000;
/// The penalty TeX reports when the break was at a glue (inf_penalty).
const INF_PENALTY: i32 = 10_000;
/// The break `its_all_over` appends when `\end` finds a page
/// (`-@'10000000000`, tex.web:20496).  It is far below `-\@MM`, so LaTeX
/// holds the page instead of shipping it.
pub(super) const END_PENALTY: i32 = -1_073_741_824;
/// The cost of a break whose badness is infinite (deplorable).
const DEPLORABLE: i32 = 100_000;

impl Interpreter {
    /// Contribute one node to the page (tex.web:19460).
    pub(super) fn contribute(&mut self, node: Node) {
        if !matches!(node, Node::Kern(_)) {
            // A tag only belongs to the kern right after it.
            if !matches!(node, Node::Glue(_) | Node::Leaders(_) | Node::Penalty(_)) {
                self.page_kern_tag = None;
            }
        }
        match node {
            // Glue and kerns at the top of a page are discarded: there is
            // nothing for them to separate (tex.web:19495).  A positive
            // \savingvdiscards keeps them for \pagediscards instead
            // (etex.ch:6301, 19479).
            Node::Glue(_) | Node::Leaders(_) | Node::Penalty(_)
                if !self.ex.eqtb().page().contents.is_box_there() =>
            {
                if self.ex.eqtb().int_par(IntPar::SavingVdiscards) > 0 {
                    if let Some(tag) = self.page_kern_tag.take() {
                        self.page_discards.push(Node::Tag(tag));
                    }
                    self.page_discards.push(node);
                } else {
                    self.page_kern_tag = None;
                }
            }
            Node::Kern(_) if !self.ex.eqtb().page().contents.is_box_there() => {
                if self.ex.eqtb().int_par(IntPar::SavingVdiscards) > 0 {
                    if let Some(tag) = self.page_kern_tag.take() {
                        self.page_discards.push(Node::Tag(tag));
                    }
                    self.page_discards.push(node);
                } else {
                    self.page_kern_tag = None;
                }
            }
            // A glue after a box is a legal breakpoint with no penalty, and
            // it is not measured until the next `build_page` shows where the
            // page would break (tex.web:19496, 20592).  Leaders are glue as
            // far as the page is concerned: their node has a glue
            // specification and `update_heights` reads it like any other
            // (tex.web:19498).
            Node::Glue(_) | Node::Leaders(_) => {
                // A glue is a breakpoint only when the node before it can
                // precede one; otherwise it merges with the break that is
                // already there (tex.web:19496).
                let breakpoint = precedes_break(self.levels[0].list.last());
                let at = self.levels[0].list.len();
                self.levels[0].list.push(node.clone());
                if breakpoint && self.defer_page {
                    // `new_graf` costs this break once the paragraph's level
                    // exists.  The glue in front of it is measured now,
                    // because build_page walks the contribution list in
                    // order: only this node's own break has to wait
                    // (tex.web:19460, 21128).
                    self.flush_page_pending();
                    self.page_pending.push(node);
                    self.deferred_break = Some(at);
                    return;
                }
                if breakpoint {
                    // A glue break is costed before this glue is measured,
                    // but after the glue that preceded it (tex.web:19460).
                    self.flush_page_pending();
                    self.page_pending.push(node);
                    self.break_at(at, 0);
                    if !self.ex.eqtb().page().output_active {
                        // `update_heights` runs after the breakpoint check
                        // (tex.web:19451, 19485).
                        self.flush_page_pending();
                    }
                } else {
                    // Not a breakpoint: `goto update_heights` measures the
                    // glue at once.
                    self.page_pending.push(node);
                    self.flush_page_pending();
                }
            }
            Node::Kern(_) => {
                if let Some(tag) = self.page_kern_tag.take() {
                    self.levels[0].list.push(Node::Tag(tag));
                }
                self.page_pending.push(node.clone());
                self.levels[0].list.push(node);
            }
            // A penalty is a breakpoint and has no size.  A penalty of at
            // least inf_penalty inhibits the break entirely: the node stays in
            // the list, but it is never costed and never fires the page
            // (tex.web:19552).
            Node::Penalty(value) => {
                let at = self.levels[0].list.len();
                self.levels[0].list.push(node);
                // `append_penalty` calls build_page (tex.web:21251), so the
                // glue contributed before the penalty is measured before the
                // break is costed: a \vskip behind a penalty makes the page
                // taller for that break.
                self.flush_page_pending();
                if value < INF_PENALTY {
                    self.break_at(at, value);
                }
            }
            Node::HList(_) | Node::VList(_) | Node::Rule(_) => {
                // The glue behind the last box is measured before this box
                // inserts its \topskip, because TeX walks the contribution
                // list in order: the glue is reached first (tex.web:19460).
                self.flush_page_pending();
                if self.start_page(&node) {
                    // The page fired at the \topskip glue, and the glue stays
                    // at the head of the contribution list: the page builder
                    // drops it, because a glue at the top of an empty page has
                    // nothing to separate, and the box behind it starts the
                    // page (tex.web:19509).  The box therefore goes directly
                    // after that glue, ahead of the older remainder.
                    debug_assert!(matches!(self.resume.front(), Some(Node::Glue(_))));
                    self.resume.insert(1, node);
                    if !self.ex.eqtb().page().output_active {
                        self.resume_page_builder();
                    }
                    return;
                }
                self.measure_box(&node);
                self.page_list().push(node);
            }
            // An insertion is measured against the goal, and its own list
            // never joins the page: it goes to \box<n> when the page fires
            // (tex.web:19601).
            Node::Ins(ins) => {
                let at = self.page_list().len();
                self.append_insertion(&ins, at);
                self.page_list().push(Node::Ins(ins));
            }
            // A mark takes no room.  Its class's first and last marks are
            // read when the page fires, walking only up to the break
            // (tex.web:19212, 19764); marks contributed after the best
            // break belong to the next page.
            Node::Mark(mark) => self.page_list().push(Node::Mark(mark)),
            other => self.page_list().push(other),
        }
    }

    /// The page's own list: level zero, the outermost vertical list.
    fn page_list(&mut self) -> &mut Vec<Node> {
        &mut self.levels[0].list
    }

    /// freeze_page_specs (tex.web:19310): the page's goal and maximum depth
    /// are read from \vsize and \maxdepth once, when the first node that
    /// counts arrives, and the totals start again from zero.
    fn freeze_page_specs(&mut self, contents: PageContents) {
        let vsize = self.ex.eqtb().dimen_par(DimenPar::VSize);
        let max_depth = self.ex.eqtb().dimen_par(DimenPar::MaxDepth);
        let page = self.ex.eqtb_mut().page_mut();
        page.contents = contents;
        page.goal = vsize;
        page.max_depth = max_depth;
        page.depth = 0;
        page.total = 0;
        page.stretch = [0; 4];
        page.shrink = 0;
        page.least_cost = AWFUL_BAD;
        page.best_break = None;
        // \tracingpages says what the page will be measured against, once
        // per page (tex.web:19326).
        if self.ex.eqtb().int_par(IntPar::TracingPages) > 0 {
            let mut line = String::from("%% goal height=");
            line.push_str(&print_scaled(vsize));
            line.push_str(", max depth=");
            line.push_str(&print_scaled(max_depth));
            self.write_line(&line);
        }
    }

    /// Start the page: freeze the goal and the maximum depth, and put the
    /// \topskip glue before the first box (tex.web:19509).
    ///
    /// Returns true when the page fired at that glue.  TeX puts the glue back
    /// on the contribution list ahead of the box, so the glue is costed as a
    /// breakpoint before it is measured: a page that already holds insertions
    /// can eject there with nothing on it but them.
    fn start_page(&mut self, node: &Node) -> bool {
        let contents = self.ex.eqtb().page().contents;
        if contents.is_box_there() {
            return false;
        }
        if contents.is_empty() {
            self.freeze_page_specs(PageContents::BoxThere);
        } else {
            // Insertions may already have opened the page; the first box
            // only moves it on from inserts_only (tex.web:19511).
            self.ex.eqtb_mut().page_mut().contents = PageContents::BoxThere;
        }
        let (height, _) = box_dims(node);
        let topskip = super::box_glue(self.ex.eqtb().glue_par(GluePar::TopSkip));
        // The glue is as tall as the distance from the top of the page to the
        // box's baseline, and never negative: a box taller than \topskip
        // needs no glue at all.  Its stretch and shrink stay as they were.
        let width = (topskip.width - height).max(0);
        let glue = Glue {
            width,
            name: Some(b"topskip"),
            ..topskip
        };
        // The glue is costed as a breakpoint before it is measured, but only
        // when something that can precede a break is already on the page: an
        // empty page is a glue head, and a glue after a glue is no breakpoint
        // (tex.web:19509).  Insertions and marks count, which is how a page
        // full of them can eject with nothing else on it.
        let breakpoint = precedes_break(self.page_list().last());
        let at = self.page_list().len();
        self.page_list().push(Node::glue(glue));
        if breakpoint && self.break_at(at, 0) {
            return true;
        }
        // The glue is measured like any other: its stretch and shrink join
        // the page's totals (tex.web:19538).
        let order = glue.stretch_order.index();
        let page = self.ex.eqtb_mut().page_mut();
        page.stretch[order] += glue.stretch;
        page.shrink += glue.shrink;
        page.total += width;
        false
    }

    /// Append an insertion to the page (tex.web:19601).
    ///
    /// The first insertion of a class on a page reads \count<n>, \dimen<n>
    /// and \skip<n> and reserves room for what \box<n> already holds; the
    /// class's total is capped by \dimen<n> and by the room left on the page.
    /// Once a class overflows, TeX splits the insertion and the remainder
    /// floats; this engine holds the whole node over instead, so a class that
    /// has overflowed contributes nothing more to the page.
    fn append_insertion(&mut self, ins: &prelum_box::Ins, at: usize) {
        if self.ex.eqtb().page().contents.is_empty() {
            self.freeze_page_specs(PageContents::InsertsOnly);
        }
        let class = ins.class;
        let n = u16::from(class);
        let at_entry = match self.page_inserts.binary_search_by_key(&class, |i| i.class) {
            Ok(i) => i,
            Err(i) => {
                // ensure_vbox (tex.web:19394): an insertion can only extend a
                // vbox, so an \hbox in the register is reported and thrown
                // away before its height is read.
                if matches!(self.ex.eqtb().box_register(n), Some(Node::HList(_))) {
                    self.diag(DiagnosticKind::InsertionNotVbox);
                    self.ex.eqtb_mut().set_box_register(n, None, true);
                }
                let existing = self.ex.eqtb().box_register(n).map_or(0, |node| {
                    let (height, depth) = box_dims(node);
                    height + depth
                });
                let count = self.ex.eqtb().count(n);
                let skip = self.ex.eqtb().skip(n);
                let h = scale(existing, count);
                let page = self.ex.eqtb_mut().page_mut();
                page.goal -= h + skip.width;
                let order = usize::from(skip.stretch_order);
                page.stretch[order] += skip.stretch;
                page.shrink += skip.shrink;
                // `shrink_order(q) <> normal` with a nonzero shrink would
                // make the page's shrink unbounded; TeX says so and goes on
                // with the shrink made finite (tex.web:19643).
                if skip.shrink_order != 0 && skip.shrink != 0 {
                    self.diag(DiagnosticKind::InfiniteGlueShrinkage { class });
                }
                self.page_inserts.insert(
                    i,
                    PageInsert {
                        class,
                        height: existing,
                        split: false,
                        last: None,
                        best: None,
                        broken: None,
                    },
                );
                i
            }
        };
        if self.page_inserts[at_entry].split {
            // A class that has already overflowed pays \floatingpenalty for
            // every later insertion, and takes none of it (tex.web:19610).
            let cost = self.ex.eqtb().int_par(IntPar::InsertPenalties);
            self.ex
                .eqtb_mut()
                .set_int_par(IntPar::InsertPenalties, cost + ins.float_cost, true);
            return;
        }
        let page = self.ex.eqtb().page().clone();
        // This much room is left if the page shrinks as far as it may.
        let delta = page.goal - page.total - page.depth + page.shrink;
        let count = self.ex.eqtb().count(n);
        let h = scale(ins.height, count);
        let dimen = self.ex.eqtb().dimen(n);
        // The node is the most recent one this class would take, whether or
        // not it fits (tex.web:19611).
        self.page_inserts[at_entry].last = Some(at);
        if (h <= 0 || h <= delta) && ins.height + self.page_inserts[at_entry].height <= dimen {
            let entry = &mut self.page_inserts[at_entry];
            entry.height = entry.height.saturating_add(ins.height);
            self.ex.eqtb_mut().page_mut().goal -= h;
        } else {
            self.split_insertion(at_entry, ins, at);
        }
    }

    /// Find the best way to split an insertion that does not fit
    /// (tex.web:19649).
    ///
    /// The room left is the page's slack, scaled back up by `\count<n>`,
    /// and no more than `\dimen<n>` leaves.  The split-off part takes the
    /// natural height the break found, the goal shrinks by that share, and
    /// the class becomes `split_up` so that later insertions float.
    fn split_insertion(&mut self, at_entry: usize, ins: &prelum_box::Ins, at: usize) {
        let class = ins.class;
        let n = u16::from(class);
        let page = self.ex.eqtb().page().clone();
        let count = self.ex.eqtb().count(n);
        let dimen = self.ex.eqtb().dimen(n);
        let mut room = if count <= 0 {
            MAX_DIMEN
        } else {
            let slack = page.goal - page.total - page.depth;
            if count == 1000 {
                slack
            } else {
                slack / count * 1000
            }
        };
        // No more than the class has left under dimen<n>.
        let cap = dimen.saturating_sub(self.page_inserts[at_entry].height);
        if room > cap {
            room = cap;
        }
        let split = prelum_box::vert_break(&ins.list, room, ins.split_depth);
        let entry = &mut self.page_inserts[at_entry];
        entry.height = entry.height.saturating_add(split.height);
        entry.split = true;
        entry.broken = Some((at, split.at));
        // The break's own penalty joins the held-over total, and a break at
        // the end of the material ejects (tex.web:19660).
        let penalty = match ins.list.get(split.at) {
            None => EJECT_PENALTY,
            Some(Node::Penalty(p)) => *p,
            Some(_) => 0,
        };
        // The trace names the room that was left and what the head took
        // (tex.web:19679).
        if self.ex.eqtb().int_par(IntPar::TracingPages) > 0 {
            let mut line = String::from("% split");
            line.push_str(&n.to_string());
            line.push_str(" to ");
            line.push_str(&print_scaled(room));
            line.push(',');
            line.push_str(&print_scaled(split.height));
            line.push_str(" p=");
            line.push_str(&penalty.to_string());
            self.write_line(&line);
        }
        let share = scale(split.height, count);
        self.ex.eqtb_mut().page_mut().goal -= share;
        // The break's own penalty joins the held-over total, and a break at
        // the end of the material ejects (tex.web:19660).
        let penalty = match ins.list.get(split.at) {
            None => EJECT_PENALTY,
            Some(Node::Penalty(p)) => *p,
            Some(_) => 0,
        };
        let held = self.ex.eqtb().int_par(IntPar::InsertPenalties);
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::InsertPenalties, held.saturating_add(penalty), true);
    }

    /// Move the insertions on the page into their boxes, and return the ones
    /// that are held over for the next page (tex.web:19750).
    ///
    /// A node is held over when its class never accepted it: either the class
    /// has no room left, or an earlier insertion overflowed and this one came
    /// after the last that fitted.
    ///
    /// With `\holdinginserts>0` TeX does none of this: the nodes stay in the
    /// page and reach the routine inside `\box255` (tex.web:19759), so
    /// nothing is split, nothing is counted and `\insertpenalties` is zero.
    fn take_insertions(&mut self, holding: bool) -> Vec<Node> {
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::InsertPenalties, 0, true);
        if holding {
            self.page_inserts.clear();
            return Vec::new();
        }
        let mut plan: Vec<(Box<prelum_box::Ins>, Taken)> = Vec::new();
        for (at, node) in self.levels[0].list.iter().enumerate() {
            let Node::Ins(ins) = node else {
                continue;
            };
            let taken = match self.page_inserts.iter().find(|e| e.class == ins.class) {
                None => Taken::Held,
                Some(entry) => match entry.best {
                    // No insertion of this class is on the page.
                    None => Taken::Held,
                    // The page breaks before this one.
                    Some(best) if at > best => Taken::Held,
                    // This is the last one the page takes, and it may be the
                    // one that was split (tex.web:19858).
                    Some(best) => match entry.broken {
                        Some((broken, at_in_list)) if broken == best => Taken::Split(at_in_list),
                        _ => Taken::Whole,
                    },
                },
            };
            plan.push((ins.clone(), taken));
        }
        let mut held = Vec::new();
        for (ins, taken) in plan {
            match taken {
                Taken::Whole => self.append_to_insertion_box(ins.class, ins.list),
                Taken::Split(at_in_list) => {
                    let mut list = ins.list;
                    let at_in_list = at_in_list.min(list.len());
                    let rest = list.split_off(at_in_list);
                    self.append_to_insertion_box(ins.class, list);
                    // The remainder is pruned and becomes a fresh insertion
                    // for the next page (tex.web:19862).
                    let rest = prelum_box::prune_page_top(rest, ins.split_top);
                    if !rest.is_empty() {
                        let dims = VList::natural(&rest, MAX_DIMEN);
                        held.push(Node::ins(prelum_box::Ins::new(
                            ins.class,
                            rest,
                            dims.height.saturating_add(dims.depth),
                            ins.split_top,
                            ins.split_depth,
                            ins.float_cost,
                        )));
                        self.count_held();
                    }
                }
                Taken::Held => {
                    self.count_held();
                    held.push(Node::Ins(ins));
                }
            }
        }
        self.page_inserts.clear();
        held
    }

    /// Raise `\insertpenalties` by one: an insertion is held over.
    fn count_held(&mut self) {
        let count = self.ex.eqtb().int_par(IntPar::InsertPenalties);
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::InsertPenalties, count.saturating_add(1), true);
    }

    /// Append material to `\box<n>`, the box an insertion of class n fills
    /// (tex.web:19840).
    ///
    /// TeX appends the vlist of each insertion to whatever the box holds and
    /// packs it naturally at the end; packing after each append gives the
    /// same dimensions.
    fn append_to_insertion_box(&mut self, class: u8, material: Vec<Node>) {
        let n = u16::from(class);
        let existing = match self.ex.eqtb().box_register(n) {
            None => Ok(Vec::new()),
            Some(Node::VList(b)) => Ok(b.list.clone()),
            Some(_) => Err(()),
        };
        let mut list = match existing {
            Ok(list) => list,
            // ensure_vbox (tex.web:19320): an insertion can only extend a
            // vbox; an hbox in the register is reported and discarded.
            Err(()) => {
                self.diag(DiagnosticKind::InsertionNotVbox);
                Vec::new()
            }
        };
        list.extend(material);
        let packed = VList::packed(list, Target::Natural, MAX_DIMEN);
        self.ex
            .eqtb_mut()
            .set_box_register(n, Some(Node::VList(packed)), true);
    }

    /// Measure the glue and kerns that were waiting for this box
    /// (tex.web:19531).  Their width is added after the previous depth, and
    /// they reset the depth to zero.
    pub(super) fn flush_page_pending(&mut self) {
        for node in std::mem::take(&mut self.page_pending) {
            match node {
                Node::Glue(g) => {
                    let order = g.stretch_order.index();
                    let page = self.ex.eqtb_mut().page_mut();
                    page.stretch[order] += g.stretch;
                    page.shrink += g.shrink;
                    page.total += page.depth + g.width;
                    page.depth = 0;
                }
                Node::Leaders(l) => {
                    let order = l.glue.stretch_order.index();
                    let page = self.ex.eqtb_mut().page_mut();
                    page.stretch[order] += l.glue.stretch;
                    page.shrink += l.glue.shrink;
                    page.total += page.depth + l.glue.width;
                    page.depth = 0;
                }
                Node::Kern(w) => {
                    let page = self.ex.eqtb_mut().page_mut();
                    page.total += page.depth + w;
                    page.depth = 0;
                }
                _ => {}
            }
        }
    }

    /// A box or rule: its height joins the total after the depth above it,
    /// and its own depth becomes the page's, clamped to \maxdepth
    /// (tex.web:19520).
    fn measure_box(&mut self, node: &Node) {
        let (height, depth) = box_dims(node);
        let page = self.ex.eqtb_mut().page_mut();
        page.total += page.depth + height;
        page.depth = depth;
        if page.depth > page.max_depth {
            page.total += page.depth - page.max_depth;
            page.depth = page.max_depth;
        }
    }

    /// A legal breakpoint: cost the break, remember it if it is the cheapest,
    /// and fire the page when it is awful or ejects (tex.web:19552).
    pub(super) fn break_at(&mut self, at: usize, penalty: i32) -> bool {
        let page = self.ex.eqtb().page().clone();
        let badness = if page.total < page.goal {
            // Any infinite stretch makes the page as good as it can be.
            if page.stretch[1] != 0 || page.stretch[2] != 0 || page.stretch[3] != 0 {
                0
            } else {
                prelum_box::badness(
                    i64::from(page.goal - page.total),
                    i64::from(page.stretch[0]),
                )
            }
        } else if page.total - page.goal > page.shrink {
            AWFUL_BAD
        } else {
            prelum_box::badness(i64::from(page.total - page.goal), i64::from(page.shrink))
        };
        let held = self.ex.eqtb().int_par(IntPar::InsertPenalties);
        let mut cost = if badness < AWFUL_BAD {
            if penalty <= EJECT_PENALTY {
                penalty
            } else if badness < INF_BAD {
                // Held-over insertions make every break on this page worse
                // (tex.web:19558).
                badness + penalty + held
            } else {
                DEPLORABLE
            }
        } else {
            badness
        };
        // Enough held-over material makes any break awful (tex.web:19561).
        if held >= INF_BAD {
            cost = AWFUL_BAD;
        }
        // The trace names the break before the best-so-far test, so a
        // trailing sharp means the break is at least as good as the one it
        // compares with (tex.web:19579).
        if self.ex.eqtb().int_par(IntPar::TracingPages) > 0 {
            let mut line = String::from("% t=");
            line.push_str(&trace_totals(&page));
            line.push_str(" g=");
            line.push_str(&print_scaled(page.goal));
            line.push_str(" b=");
            if badness == AWFUL_BAD {
                line.push('*');
            } else {
                line.push_str(&badness.to_string());
            }
            line.push_str(" p=");
            line.push_str(&penalty.to_string());
            line.push_str(" c=");
            if cost == AWFUL_BAD {
                line.push('*');
            } else {
                line.push_str(&cost.to_string());
            }
            if cost <= page.least_cost {
                line.push('#');
            }
            self.write_line(&line);
        }
        if cost <= page.least_cost {
            let page = self.ex.eqtb_mut().page_mut();
            page.best_break = Some(at);
            page.best_size = page.goal;
            page.least_cost = cost;
            // The insertions that are on the page at this break are the ones
            // this page would take (tex.web:19566).
            for entry in &mut self.page_inserts {
                entry.best = entry.last;
            }
        }
        if cost == AWFUL_BAD || penalty <= EJECT_PENALTY {
            if self.hold_page {
                return false;
            }
            return self.fire_up();
        }
        false
    }

    /// Ship the page up to the best break, and start a new page with what is
    /// left (tex.web:19630).
    ///
    /// The break's own penalty becomes `\outputpenalty`; a break at a glue
    /// has no penalty, and TeX reports `\outputpenalty=10000` for it
    /// (tex.web:19737).  Returns whether a page actually fired: a break that
    /// would fire while the previous routine still runs does not.
    fn fire_up(&mut self) -> bool {
        // A page cannot fire while the routine that handles the last one is
        // still running (tex.web:1009).
        if self.ex.eqtb().page().output_active {
            return false;
        }
        let page = self.ex.eqtb().page().clone();
        let Some(cut) = page.best_break else {
            return false;
        };
        let output_penalty = match self.levels[0].list.get(cut) {
            Some(Node::Penalty(p)) => *p,
            _ => INF_PENALTY,
        };
        // <Ensure that box 255 is empty before output> (tex.web:19772):
        // a page is about to be stored there, and TeX discards whatever was
        // left in the register instead of letting it be shipped a second
        // time.
        if self.ex.eqtb().box_register(255).is_some() {
            self.diag(DiagnosticKind::Box255NotVoid);
            self.ex.eqtb_mut().set_box_register(255, None, true);
        }
        let mut rest: VecDeque<Node> = self.levels[0].list.split_off(cut).into();
        // Every class' first and last mark before the break; e-TeX scans
        // this list in `fire_up` and updates only classes that have a mark
        // node there (tex.web:19212, 19764; etex.ch:5883).
        let page_marks = collect_page_marks(&self.levels[0].list);
        // The node that asked for the page was never linked into it, so TeX
        // leaves it at the head of the contribution list, where the page
        // builder sees it again once the routine has ended (tex.web:19738).
        // It is always the last node, because a break is costed the moment the
        // node is contributed.
        //
        // A break at a penalty rewrites it to inf_penalty (tex.web:19725), so
        // a penalty cannot fire the same page twice; the page builder then
        // drops it as a penalty at the top of an empty page, and \showlists
        // shows the rewritten value the way pdftex does.
        if let Some(Node::Penalty(p)) = rest.front_mut() {
            *p = INF_PENALTY;
        }
        // The insertions leave the page; the ones that did not fit head the
        // contribution list so that they are seen again first (tex.web:19766).
        // `\holdinginserts>0` leaves them where they are, in `\box255`.
        let holding = self.ex.eqtb().int_par(IntPar::HoldingInserts) > 0;
        self.held = self.take_insertions(holding);
        let body = std::mem::take(&mut self.levels[0].list)
            .into_iter()
            .filter(|node| holding || !matches!(node, Node::Ins(_)))
            .collect();
        let packed = VList::packed(body, Target::To(page.best_size), page.max_depth);
        // \topmark is the mark that was in force when this page began,
        // which is the \botmark the last fire left (tex.web:19730).  The
        // marks of the page become \firstmark/\botmark, per class, while
        // the routine runs; a page without a class's mark keeps the last
        // fire's (etex.ch:5859, 5867, 5878).
        self.ex.eqtb_mut().apply_fire_up_marks(&page_marks);
        self.ex.eqtb_mut().page_mut().start_new_page();
        self.page_pending.clear();
        // \prevdepth is *not* reset here.  The first box on the new page takes
        // \topskip because the page is empty, not because prevdepth is
        // ignored; the box that ended the last page still sets the baseline
        // distance for whatever follows it, which is what pdftex does with
        // `\vsize` small enough to break between two paragraphs.  Only the
        // output routine's own nest starts at ignore_depth (tex.web:19927).
        // The remainder is contributed again after the routine, ahead of
        // anything an earlier fire left waiting (tex.web:19937).  The
        // insertions that did not fit wait in `held` and go in front of it
        // once the routine has ended.
        rest.append(&mut self.resume);
        self.resume = rest;

        // The routine is handed the page in `\box255` and the penalty that
        // fired it in `\outputpenalty`, and it runs in a group: the list was
        // stored with braces around it (tex.web:1013).
        let routine = self.ex.eqtb().toks_par(ToksPar::Output).to_vec();
        if routine.is_empty() {
            // The default output routine: ship it and carry on (tex.web:19906).
            // The discards of this page are done with (etex.ch:2287).
            self.page_discards.clear();
            self.ship(Node::VList(packed));
            self.resume_page_builder();
            return true;
        }
        let cycles = self.ex.eqtb().int_par(IntPar::DeadCycles);
        let limit = self.ex.eqtb().int_par(IntPar::MaxDeadCycles);
        if cycles >= limit {
            // The routine never shipped, and TeX has run out of patience: it
            // ships `\box255` itself (tex.web:19915).
            self.diag(DiagnosticKind::OutputLoop {
                cycles: u32::try_from(cycles).unwrap_or(0),
            });
            self.page_discards.clear();
            self.ship(Node::VList(packed));
            self.ex.eqtb_mut().set_int_par(IntPar::DeadCycles, 0, true);
            self.resume_page_builder();
            return true;
        }
        self.ex
            .eqtb_mut()
            .set_box_register(255, Some(Node::VList(packed)), true);
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::OutputPenalty, output_penalty, true);
        self.ex
            .eqtb_mut()
            .set_int_par(IntPar::DeadCycles, cycles + 1, true);
        self.ex.eqtb_mut().page_mut().output_active = true;
        // The routine runs in its own nest, in internal vertical mode, with a
        // group around it: what it builds and does not ship is thrown away
        // when it ends (tex.web:19926).  Its line is negative, which is how
        // `\showlists` knows to mark it as the output routine
        // (tex.web:19927).
        self.push_level(Mode::InternalVertical, -(self.ex.lexer().line() as i32));
        self.ex.begin_group();
        // The routine starts with a paragraph shape of its own
        // (tex.web:19929).
        self.normal_paragraph();
        self.push_group(Group::Output);
        let mut tokens = routine;
        // `fire_up` reads the list's opening brace itself with
        // `scan_left_brace` (tex.web:19926): it consumes the token without
        // executing it, so no `simple_group` is opened inside the output
        // group.  The token stays in the list, which is what the context
        // display shows.  The closing brace stays in the list; `end_group`
        // sees the `output_group` under it and resumes the page builder.  The
        // synthetic token after it is a no-op guard for an unbalanced list.
        tokens.push((Token::Cs(self.end_output), SourceSpan::SYNTHETIC));
        self.ex
            .push_tokens_as(tokens, crate::expand::TokenListKind::Output);
        self.scan_left_brace();
        true
    }

    /// Contribute what the last fire left over, once the routine has ended.
    /// A contribution that fires another page stops the walk, and the rest
    /// waits for that routine (tex.web:19937).
    pub(super) fn resume_page_builder(&mut self) {
        // The insertions the fired page could not hold are seen again first
        // (tex.web:19766).
        while let Some(node) = self.held.pop() {
            self.resume.push_front(node);
        }
        while let Some(node) = self.resume.pop_front() {
            self.contribute(node);
            if self.ex.eqtb().page().output_active {
                break;
            }
        }
        if !self.ex.eqtb().page().output_active {
            self.build_page();
        }
    }

    /// `build_page` (tex.web:19416): give the page builder the nodes that
    /// were appended to the vertical list since the last call.  A page that
    /// fires stops the walk; what is left waits for the output routine.
    pub(super) fn build_page(&mut self) {
        while let Some(node) = self.pending_contrib.pop_front() {
            if let Node::Tag(tag) = node {
                if matches!(self.pending_contrib.front(), Some(Node::Kern(_))) {
                    self.page_kern_tag = Some(tag);
                    continue;
                }
            }
            self.contribute(node);
            if self.ex.eqtb().page().output_active {
                break;
            }
        }
        let mut heights = [0i32; 256];
        for entry in &self.page_inserts {
            heights[usize::from(entry.class)] = entry.height;
        }
        self.ex.set_insert_heights(heights);
    }
}


/// `prune_page_top_saving` with our `Node::Tag` metadata kept with the kern
/// it qualifies: a tag must not stay in the remainder while its kern moves
/// to the discarded list.
pub(super) fn prune_page_top_saving_tagged(
    list: Vec<Node>,
    split_top: prelum_box::Glue,
) -> (Vec<Node>, Vec<Node>) {
    let mut out: Vec<Node> = Vec::with_capacity(list.len());
    let mut removed: Vec<Node> = Vec::new();
    let mut tags: Vec<Node> = Vec::new();
    let mut rest = list.into_iter();
    for node in rest.by_ref() {
        if let Node::Tag(_) = node {
            tags.push(node);
            continue;
        }
        match node {
            Node::HList(_) | Node::VList(_) | Node::Rule(_) => {
                let height = node.dims().height;
                let width = if split_top.width > height {
                    split_top.width - height
                } else {
                    0
                };
                out.extend(tags);
                out.push(Node::glue(prelum_box::Glue {
                    width,
                    ..split_top.named(b"splittopskip")
                }));
                out.push(node);
                out.extend(rest);
                return (out, removed);
            }
            Node::Glue(_) | Node::Kern(_) | Node::Penalty(_) => {
                removed.append(&mut tags);
                removed.push(node);
            }
            other => {
                out.append(&mut tags);
                out.push(other);
            }
        }
    }
    (out, removed)
}

/// The first and last mark of each class in the page material up to the
/// break (`first_mark`/`bot_mark` in tex.web:19212; the per-class update in
/// etex.ch:5883).  An empty token list is kept as `Some(Vec::new())`: it is
/// a real mark and must stop a later mark from becoming the first one.
type PageMarkPair = (Option<Vec<Spanned>>, Option<Vec<Spanned>>);

fn collect_page_marks(list: &[Node]) -> BTreeMap<u16, PageMarkPair> {
    let mut marks = BTreeMap::new();
    for node in list {
        let Node::Mark(m) = node else {
            continue;
        };
        let spanned: Vec<Spanned> = m
            .text
            .iter()
            .map(|token| (*token, SourceSpan::SYNTHETIC))
            .collect();
        let entry = marks
            .entry(m.class)
            .or_insert((None, None));
        if entry.0.is_none() {
            entry.0 = Some(spanned.clone());
        }
        entry.1 = Some(spanned);
    }
    marks
}

/// `precedes_break` (tex.web:3109): whether a break may follow this node.
///
/// A glue, a kern and a penalty merge with the break that is already there,
/// so they cannot precede one; a box, a rule, an insertion and a mark can.
/// The page has no head node of its own, so an empty list is the glue head
/// TeX keeps, and nothing can break at its front.
fn precedes_break(node: Option<&Node>) -> bool {
    match node {
        None => false,
        Some(Node::Glue(_) | Node::Leaders(_) | Node::Kern(_) | Node::Penalty(_)) => false,
        Some(_) => true,
    }
}

/// The room an insertion of class n takes: its height weighted by
/// `\count<n>` over 1000 (tex.web:19614).  TeX lets the product overflow;
/// this clamps instead, so that a silly `\count` cannot panic the engine.
pub(super) fn scale(height: i32, count: i32) -> i32 {
    if count == 1000 {
        return height;
    }
    let scaled = i64::from(height / 1000) * i64::from(count);
    scaled.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// print_totals (tex.web:19273): the page total, each order of infinite
/// stretch that has a nonzero amount, and the shrink.
fn trace_totals(page: &crate::eqtb::PageSoFar) -> String {
    let mut out = print_scaled(page.total);
    for (order, unit) in ["", "fil", "fill", "filll"].into_iter().enumerate() {
        if page.stretch[order] != 0 {
            out.push_str(" plus ");
            out.push_str(&print_scaled(page.stretch[order]));
            out.push_str(unit);
        }
    }
    if page.shrink != 0 {
        out.push_str(" minus ");
        out.push_str(&print_scaled(page.shrink));
    }
    out
}

/// A box's height and depth, with a running dimension read as zero: the page
/// has no enclosing box to resolve it against.
fn box_dims(node: &Node) -> (i32, i32) {
    let dims = node.dims();
    let height = if is_running(dims.height) {
        0
    } else {
        dims.height
    };
    let depth = if is_running(dims.depth) {
        0
    } else {
        dims.depth
    };
    (height, depth)
}

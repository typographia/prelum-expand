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

use std::collections::VecDeque;

use prelum_box::{is_running, Glue, Node, Target, VList};
use prelum_input::SourceSpan;

use crate::diag::DiagnosticKind;
use crate::eqtb::{DimenPar, GluePar, IntPar, ToksPar};
use prelum_input::Token;

use super::Interpreter;

/// The cost of a break that cannot be taken (awful_bad).
const AWFUL_BAD: i32 = 1_073_741_823;
/// The largest finite badness (inf_bad).
const INF_BAD: i32 = 10_000;
/// \pagebreak's penalty (eject_penalty).
const EJECT_PENALTY: i32 = -10_000;
/// The penalty TeX reports when the break was at a glue (inf_penalty).
const INF_PENALTY: i32 = 10_000;
/// The cost of a break whose badness is infinite (deplorable).
const DEPLORABLE: i32 = 100_000;

impl Interpreter {
    /// Contribute one node to the page (tex.web:19460).
    pub(super) fn contribute(&mut self, node: Node) {
        match node {
            // Glue and kerns at the top of a page are discarded: there is
            // nothing for them to separate (tex.web:19495).
            Node::Glue(_) | Node::Kern(_) | Node::Penalty(_) if !self.ex.eqtb().page().contents => {
            }
            // A glue after a box is a legal breakpoint with no penalty, and
            // it is not measured until the next box shows where the page
            // would break (tex.web:19496).
            Node::Glue(_) => {
                let at = self.levels[0].list.len();
                self.levels[0].list.push(node.clone());
                self.page_pending.push(node);
                self.break_at(at, 0);
            }
            Node::Kern(_) => {
                self.page_pending.push(node.clone());
                self.levels[0].list.push(node);
            }
            // A penalty is a breakpoint and has no size.
            Node::Penalty(value) => {
                let at = self.levels[0].list.len();
                self.levels[0].list.push(node);
                self.break_at(at, value);
            }
            Node::HList(_) | Node::VList(_) | Node::Rule(_) => {
                self.start_page(&node);
                self.flush_page_pending();
                self.measure_box(&node);
                self.page_list().push(node);
            }
            other => self.page_list().push(other),
        }
    }

    /// The page's own list: level zero, the outermost vertical list.
    fn page_list(&mut self) -> &mut Vec<Node> {
        &mut self.levels[0].list
    }

    /// Start the page: freeze the goal and the maximum depth, and put the
    /// \topskip glue before the first box (tex.web:19509).
    fn start_page(&mut self, node: &Node) {
        if self.ex.eqtb().page().contents {
            return;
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
        self.page_list().push(Node::glue(glue));
        let vsize = self.ex.eqtb().dimen_par(DimenPar::VSize);
        let max_depth = self.ex.eqtb().dimen_par(DimenPar::MaxDepth);
        let page = self.ex.eqtb_mut().page_mut();
        page.contents = true;
        page.goal = vsize;
        page.max_depth = max_depth;
        page.total += width;
    }

    /// Measure the glue and kerns that were waiting for this box
    /// (tex.web:19531).  Their width is added after the previous depth, and
    /// they reset the depth to zero.
    fn flush_page_pending(&mut self) {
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
    fn break_at(&mut self, at: usize, penalty: i32) {
        let page = *self.ex.eqtb().page();
        let badness = if page.total < page.goal {
            // Any infinite stretch makes the page as good as it can be.
            if page.stretch[1] != 0 || page.stretch[2] != 0 || page.stretch[3] != 0 {
                0
            } else {
                badness(page.goal - page.total, page.stretch[0])
            }
        } else if page.total - page.goal > page.shrink {
            AWFUL_BAD
        } else {
            badness(page.total - page.goal, page.shrink)
        };
        let cost = if badness < AWFUL_BAD {
            if penalty <= EJECT_PENALTY {
                penalty
            } else if badness < INF_BAD {
                badness + penalty
            } else {
                DEPLORABLE
            }
        } else {
            badness
        };
        if cost <= page.least_cost {
            let page = self.ex.eqtb_mut().page_mut();
            page.best_break = Some(at);
            page.least_cost = cost;
        }
        if cost == AWFUL_BAD || penalty <= EJECT_PENALTY {
            self.fire_up();
        }
    }

    /// Ship the page up to the best break, and start a new page with what is
    /// left (tex.web:19630).
    ///
    /// The break's own penalty becomes `\outputpenalty`; a break at a glue
    /// has no penalty, and TeX reports `\outputpenalty=10000` for it
    /// (tex.web:19737).
    fn fire_up(&mut self) {
        // A page cannot fire while the routine that handles the last one is
        // still running (tex.web:1009).
        if self.output_active {
            return;
        }
        let page = *self.ex.eqtb().page();
        let Some(cut) = page.best_break else {
            return;
        };
        let output_penalty = match self.levels[0].list.get(cut) {
            Some(Node::Penalty(p)) => *p,
            _ => INF_PENALTY,
        };
        let mut rest: VecDeque<Node> = self.levels[0].list.split_off(cut).into();
        // The break node heads the remainder, and a penalty there cannot fire
        // the next page again (tex.web:19740).
        if let Some(Node::Penalty(p)) = rest.front_mut() {
            *p = INF_PENALTY;
        }
        let body = std::mem::take(&mut self.levels[0].list);
        let packed = VList::packed(body, Target::To(page.goal), page.max_depth);
        *self.ex.eqtb_mut().page_mut() = crate::eqtb::PageSoFar::default();
        self.page_pending.clear();
        // The remainder is contributed again after the routine, ahead of
        // anything an earlier fire left waiting (tex.web:19937).
        rest.append(&mut self.resume);
        self.resume = rest;

        // The routine is handed the page in `\box255` and the penalty that
        // fired it in `\outputpenalty`, and it runs in a group: the list was
        // stored with braces around it (tex.web:1013).
        let routine = self.ex.eqtb().toks_par(ToksPar::Output).to_vec();
        if routine.is_empty() {
            // The default output routine: ship it and carry on (tex.web:19906).
            self.pages.push(Node::VList(packed));
            self.resume_page_builder();
            return;
        }
        let cycles = self.ex.eqtb().int_par(IntPar::DeadCycles);
        let limit = self.ex.eqtb().int_par(IntPar::MaxDeadCycles);
        if cycles >= limit {
            // The routine never shipped, and TeX has run out of patience: it
            // ships `\box255` itself (tex.web:19915).
            self.diag(DiagnosticKind::OutputLoop {
                cycles: u32::try_from(cycles).unwrap_or(0),
            });
            self.pages.push(Node::VList(packed));
            self.ex.eqtb_mut().set_int_par(IntPar::DeadCycles, 0, true);
            self.resume_page_builder();
            return;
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
        self.output_active = true;
        let mut tokens = routine;
        tokens.push((Token::Cs(self.end_output), SourceSpan::SYNTHETIC));
        self.ex.push_tokens(tokens);
    }

    /// Contribute what the last fire left over, once the routine has ended.
    /// A contribution that fires another page stops the walk, and the rest
    /// waits for that routine (tex.web:19937).
    pub(super) fn resume_page_builder(&mut self) {
        while let Some(node) = self.resume.pop_front() {
            self.contribute(node);
            if self.output_active {
                break;
            }
        }
    }
}

/// badness (tex.web:2337): how bad it is to stretch or shrink by t when s is
/// available.  The cube is computed on a scaled r so that a large ratio
/// cannot overflow.
fn badness(t: i32, s: i32) -> i32 {
    if t == 0 {
        return 0;
    }
    if s <= 0 {
        return INF_BAD;
    }
    let r = if t <= 7_230_584 {
        (i64::from(t) * 297 / i64::from(s)) as i32
    } else if s >= 1_663_497 {
        t / (s / 297)
    } else {
        t
    };
    if r > 1290 {
        return INF_BAD;
    }
    let r = i64::from(r);
    ((r * r * r + 131_072) / 262_144) as i32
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

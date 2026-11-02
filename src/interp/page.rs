//! The page builder's measurements (tex.web:19460).
//!
//! Only the accumulation half is here: contributions to the page, the
//! \topskip glue before the first box, the glue that waits for the next box,
//! and the \maxdepth clamp.  Breaking the page at a legal point and running
//! \output is the next slice; until then the page grows without bound and
//! \pagegoal stays the \vsize it was frozen at.
//!
//! A node reaches this module only when it is appended to the outermost
//! vertical list, which is the page.  A box inside a \vbox is packed by
//! prelum-box and never contributes on its own.

use prelum_box::{is_running, Glue, Node};

use crate::eqtb::{DimenPar, GluePar};

use super::Interpreter;

impl Interpreter {
    /// Contribute one node to the page (tex.web:19460).
    pub(super) fn contribute(&mut self, node: Node) {
        match node {
            // Glue and kerns at the top of a page are discarded: there is
            // nothing for them to separate (tex.web:19495).
            Node::Glue(_) | Node::Kern(_) if !self.ex.eqtb().page().contents => {}
            // A glue after a box is a legal breakpoint, so TeX does not
            // measure it until the next box shows where the page would break
            // (tex.web:19496).  A penalty is a breakpoint too, and has no
            // size.
            Node::Glue(_) | Node::Kern(_) => {
                self.page_pending.push(node.clone());
                self.page_list().push(node);
            }
            Node::Penalty(_) => self.page_list().push(node),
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

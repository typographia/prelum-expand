//! e-TeX's saved discards: `\savingvdiscards`, `\pagediscards` and
//! `\splitdiscards` (etex.ch:6301).
//!
//! With `\savingvdiscards` positive, the glue, kerns and penalties the page
//! builder (or `\vsplit`) removes from the top of a vertical list are kept
//! in a list instead of being destroyed; the two unbox commands splice that
//! list into the current one and hand it over.

use prelum_box::Node;
use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// The glue widths on the current (unshipped) page.
fn glue_widths(it: &Interpreter) -> Vec<i32> {
    it.list()
        .iter()
        .filter_map(|node| match node {
            Node::Glue(g) => Some(g.width),
            _ => None,
        })
        .collect()
}

#[test]
fn rule_success_a_page_skip_saved_and_unboxed() {
    // The 20pt \vskip before the first box is discarded (nothing above it);
    // \pagediscards puts it back after the box, and a second use finds the
    // list empty.
    let it = run(r"\vsize=200pt \savingvdiscards=1 \vskip20pt \hbox{}\pagediscards \hbox{}\pagediscards");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let twenty = 20 * 65_536;
    assert_eq!(
        glue_widths(&it)
            .iter()
            .filter(|&&width| width == twenty)
            .count(),
        1,
        "the saved skip is spliced once"
    );
}

#[test]
fn rule_success_nothing_is_saved_when_the_switch_is_off() {
    let it = run(r"\vsize=200pt \vskip20pt \hbox{}\pagediscards \hbox{}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(
        !glue_widths(&it).contains(&(20 * 65_536)),
        "the discarded skip is gone"
    );
}

#[test]
fn rule_success_a_split_saves_the_remainder_top() {
    // The split leaves \vskip4pt at the top of the remainder; pruning
    // removes it and \splitdiscards puts it back on the page.
    let it = run(concat!(
        r"\vsize=200pt \savingvdiscards=1 \setbox0=\vbox{\vskip3pt\hbox{}\vskip4pt\hbox{}}",
        r" \setbox2=\vsplit0 to 10pt \box2 \splitdiscards",
    ));
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(
        glue_widths(&it).contains(&(4 * 65_536)),
        "the pruned skip is on the page: {:?}",
        glue_widths(&it)
    );
}

#[test]
fn rule_success_a_split_discards_are_replaced_by_the_next_split() {
    // Each \vsplit starts a new discard list: the first split's 4pt skip is
    // gone once the second split has run.
    let it = run(
        r"\vsize=200pt \savingvdiscards=1
          \setbox0=\vbox{\vskip3pt\hbox{}\vskip4pt\hbox{}}
          \setbox2=\vsplit0 to 10pt
          \setbox3=\vsplit2 to 0pt
          \splitdiscards",
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(
        !glue_widths(&it).contains(&(4 * 65_536)),
        "the first split's skip was dropped by the second: {:?}",
        glue_widths(&it)
    );
}

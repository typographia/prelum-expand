//! `\lastbox`: taking the last box off the current list.
//!
//! The page is not a list `\lastbox` can take from: the page builder has
//! already moved the contributions into it (tex.web:20970).

use prelum_box::Node;
use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn diagnostics(it: &Interpreter) -> Vec<String> {
    it.diagnostics()
        .iter()
        .map(|d| d.kind.to_string())
        .collect()
}

#[test]
fn rule_success_an_outer_lastbox_refuses_the_page() {
    // \hbox{} is contributed to the page, whose list the command may not
    // take from; the box stays there and the register becomes void.
    let it = run(r"\hbox{}\setbox1=\lastbox");
    assert_eq!(
        diagnostics(&it),
        ["Sorry, I usually can't take things from the current page"]
    );
    assert!(it.expander().eqtb().box_register(1).is_none());
    match it.list().last() {
        Some(Node::HList(_)) => {}
        other => panic!("the page keeps its box, got {other:?}"),
    }
}

#[test]
fn rule_success_an_inner_lastbox_takes_the_tail() {
    // Inside the \vbox the list is the box's own: the hbox leaves it and
    // lands in register 1.
    let it = run(r"\setbox0=\vbox{\hbox{}\global\setbox1=\lastbox}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    match it.expander().eqtb().box_register(1) {
        Some(Node::HList(_)) => {}
        other => panic!("register 1 should hold the hbox, got {other:?}"),
    }
    match it.expander().eqtb().box_register(0) {
        Some(Node::VList(v)) => assert!(v.list.is_empty(), "the box left the vbox"),
        other => panic!("register 0 should hold the emptied vbox, got {other:?}"),
    }
}

#[test]
fn rule_success_a_non_box_tail_leaves_the_box_void() {
    // A kern is not a box: nothing is taken and no error is reported.
    let it = run(r"\setbox0=\vbox{\hbox{}\kern1pt\global\setbox1=\lastbox}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.expander().eqtb().box_register(1).is_none());
    match it.expander().eqtb().box_register(0) {
        Some(Node::VList(v)) => {
            let visible: Vec<&Node> = v
                .list
                .iter()
                .filter(|n| !matches!(n, Node::Tag(_)))
                .collect();
            assert_eq!(visible.len(), 2, "the hbox and the kern stay");
            assert!(matches!(visible[1], Node::Kern(_)));
        }
        other => panic!("register 0 should hold the vbox, got {other:?}"),
    }
}

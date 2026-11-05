//! \mark, and the first, last and top marks the page builder keeps.
//!
//! Test names follow the obligations in spec/mark.allium.  The expected
//! transcripts are pdftex's, from the same input.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// A \showbox with the nesting depth opened.
fn shown(src: &str) -> String {
    let it = run(&format!("\\showboxdepth=3 \\showboxbreadth=9 {src}"));
    it.transcript().to_string()
}

#[test]
fn rule_success_a_mark_is_a_token_list() {
    // The mark takes no room: the vbox is empty and zero-sized.
    let line = shown(r"\setbox0=\vbox{\mark{a}}\showbox0");
    assert!(line.contains("\\vbox(0.0+0.0)x0.0"), "{line}");
    assert!(line.contains("\\mark{a}"), "{line}");
}

#[test]
fn rule_success_a_mark_in_a_paragraph_follows_its_lines() {
    // The paragraph is set first and the mark joins the vbox after it.
    let line = shown(
        r"\hsize=100pt\setbox0=\vbox{\noindent\vrule height 2pt width 3pt\mark{p}\par}\showbox0",
    );
    let hbox = line.find("\\hbox(2.0+0.0)x100.0").expect("the line box");
    let mark = line.find("\\mark{p}").expect("the mark");
    assert!(hbox < mark, "{line}");
    // The mark is at the vbox's own level, not inside the line.
    assert!(line[mark..].starts_with("\\mark{p}\n"), "{line}");
}

#[test]
fn rule_success_the_page_remembers_its_first_and_last_mark() {
    // \vsize keeps the page from being overfull.  With the initial \vsize of
    // zero the page is full at its \topskip, so the eject penalty fires the
    // page at that earlier break: only \mark{alpha} is shipped and both marks
    // belong to the page after, which pdftex shows too.
    let line = run(r"\vsize=200pt
          \mark{alpha}\hbox{A}\mark{beta}\penalty-10000\showthe\firstmark\showthe\botmark")
    .transcript()
    .to_string();
    assert!(line.contains("> alpha."), "{line}");
    assert!(line.contains("> beta."), "{line}");
}

#[test]
fn rule_success_a_page_with_no_marks_keeps_the_last_ones() {
    // The second page has no mark of its own, so both read the first page's
    // last one (tex.web:19730).
    let line = run(
        r"\mark{alpha}\hbox{A}\penalty-10000\hbox{B}\penalty-10000\showthe\firstmark\showthe\botmark",
    )
    .transcript()
    .to_string();
    assert_eq!(line.matches("> alpha.").count(), 2, "{line}");
}

#[test]
fn rule_success_the_top_mark_is_the_previous_bot_mark() {
    // Each fire reports \topmark and \botmark: the first page has no mark
    // before it, and the second sees the first page's.
    // \vsize is set so that neither page is overfull: an overfull page has
    // awful badness at every break, and TeX then keeps the break it found
    // earlier rather than the eject penalty that asked for the page.
    let line = run(r"\vsize=200pt
          \output={\showthe\topmark\showthe\botmark\shipout\box255}
          \mark{alpha}\hbox{A}\penalty-10000
          \mark{beta}\hbox{B}\penalty-10000")
    .transcript()
    .to_string();
    let values: Vec<&str> = line
        .lines()
        .filter(|l| l.starts_with("> "))
        .map(|l| l.trim_start_matches("> "))
        .collect();
    assert_eq!(values, vec![".", "alpha.", "alpha.", "beta."], "{line}");
}

#[test]
fn rule_success_a_vsplit_reports_its_own_marks() {
    // The head holds both marks; the remainder holds none, so the two
    // registers are empty after the second split.
    let line = run(
        r"\setbox0=\vbox{\mark{a}\hbox{\vrule height 6pt}\mark{b}\hbox{\vrule height 6pt}}
          \setbox1=\vsplit0 to 6pt
          \showthe\splitfirstmark\showthe\splitbotmark
          \setbox1=\vsplit0 to 6pt
          \showthe\splitfirstmark\showthe\splitbotmark",
    )
    .transcript()
    .to_string();
    assert!(line.contains("> a."), "{line}");
    assert!(line.contains("> b."), "{line}");
    assert_eq!(line.matches("> .").count(), 2, "{line}");
}

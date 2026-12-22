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
          \mark{alpha}\hbox{A}\mark{beta}\penalty-10000\message{F=[\firstmark]B=[\botmark]}")
    .transcript()
    .to_string();
    assert!(line.contains("F=[alpha]"), "{line}");
    assert!(line.contains("B=[beta]"), "{line}");
}

#[test]
fn rule_success_a_page_with_no_marks_keeps_the_last_ones() {
    // The second page has no mark of its own, so both read the first page's
    // last one (tex.web:19730).
    let line = run(
        r"\mark{alpha}\hbox{A}\penalty-10000\hbox{B}\penalty-10000\message{F=[\firstmark]B=[\botmark]}",
    )
    .transcript()
    .to_string();
    assert_eq!(line.matches("F=[alpha]B=[alpha]").count(), 1, "{line}");
}

#[test]
fn rule_success_the_top_mark_is_the_previous_bot_mark() {
    // Each fire reports \topmark and \botmark: the first page has no mark
    // before it, and the second sees the first page's.
    // \vsize is set so that neither page is overfull: an overfull page has
    // awful badness at every break, and TeX then keeps the break it found
    // earlier rather than the eject penalty that asked for the page.
    let line = run(r"\vsize=200pt
          \output={\message{T=[\topmark]B=[\botmark]}\shipout\box255}
          \mark{alpha}\hbox{A}\penalty-10000
          \mark{beta}\hbox{B}\penalty-10000")
    .transcript()
    .to_string();
    assert!(line.contains("T=[]B=[alpha]"), "{line}");
    assert!(line.contains("T=[alpha]B=[beta]"), "{line}");
}

#[test]
fn rule_success_a_vsplit_reports_its_own_marks() {
    // The head holds both marks; the remainder holds none, so the two
    // registers are empty after the second split.
    let line = run(
        r"\setbox0=\vbox{\mark{a}\hbox{\vrule height 6pt}\mark{b}\hbox{\vrule height 6pt}}
          \setbox1=\vsplit0 to 6pt
          \message{S1=[\splitfirstmark]S2=[\splitbotmark]}
          \setbox1=\vsplit0 to 6pt
          \message{S3=[\splitfirstmark]S4=[\splitbotmark]}",
    )
    .transcript()
    .to_string();
    assert!(line.contains("S1=[a]S2=[b]"), "{line}");
    assert!(line.contains("S3=[]S4=[]"), "{line}");
}

fn has(it: &Interpreter, kind: &prelum_expand::DiagnosticKind) -> bool {
    it.diagnostics().iter().any(|d| &d.kind == kind)
}

#[test]
fn rule_success_marks_are_independent_per_class() {
    // \marks<n> writes class n; class 0 is \mark/\marks0.  Each class keeps
    // its own first and last mark on the page (etex.ch:5859, 5883).
    let line = run(
        r"\vsize=200pt
          \marks0{z}\marks1{a}\marks2{b}\marks1{c}\marks32767{m}\hbox{A}\penalty-10000
          \message{F0=[\firstmark]B0=[\botmark]F00=[\firstmarks0]B00=[\botmarks0]
                   F1=[\firstmarks1]B1=[\botmarks1]F2=[\firstmarks2]B2=[\botmarks2]
                   F3=[\firstmarks3]B3=[\botmarks3]FM=[\firstmarks32767]BM=[\botmarks32767]}",
    )
    .transcript()
    .to_string();
    for expected in [
        "F0=[z]B0=[z]",
        "F00=[z]B00=[z]",
        "F1=[a]B1=[c]",
        "F2=[b]B2=[b]",
        "F3=[]B3=[]",
        "FM=[m]BM=[m]",
    ] {
        assert!(line.contains(expected), "missing {expected}: {line}");
    }
}

#[test]
fn rule_success_top_marks_are_independent_per_class() {
    // At fire_up each class's old bot_mark becomes its top_mark; a page with
    // no mark of that class copies top to first as well (etex.ch:5859, 5878).
    let line = run(
        r"\vsize=200pt
          \output={\message{P[\thepage:T0=\topmarks0|F0=\firstmarks0|B0=\botmarks0
                                     T1=\topmarks1|F1=\firstmarks1|B1=\botmarks1
                                     T2=\topmarks2|F2=\firstmarks2|B2=\botmarks2]}
                   \shipout\box255}
          \marks0{z0}\marks1{a}\marks2{x}\hbox{A}\penalty-10000
          \marks1{b}\marks2{y}\hbox{B}\penalty-10000
          \marks1{c}\hbox{C}\penalty-10000",
    )
    .transcript()
    .to_string();
    // The first page has no previous mark: its top marks are empty.
    assert!(line.contains("T0=|F0=z0|B0=z0"), "{line}");
    assert!(line.contains("T1=|F1=a|B1=a"), "{line}");
    assert!(line.contains("T2=|F2=x|B2=x"), "{line}");
    // The second page sees the first page's bot marks as its top marks.
    assert!(line.contains("T0=z0|F0=z0|B0=z0"), "{line}");
    assert!(line.contains("T1=a|F1=b|B1=b"), "{line}");
    assert!(line.contains("T2=x|F2=y|B2=y"), "{line}");
    // The third page has no class 2 mark, so all three class 2 values are y.
    assert!(line.contains("T1=b|F1=c|B1=c"), "{line}");
    assert!(line.contains("T2=y|F2=y|B2=y"), "{line}");
}

#[test]
fn rule_success_a_vsplit_reports_split_marks_per_class() {
    // \vsplit discards every class's previous split marks, then records the
    // first and last mark of each class in the head it cut off
    // (etex.ch:5840, 5849).  A class absent from the head stays empty.
    let line = run(
        r"\setbox0=\vbox{\marks1{a}\marks2{x}\hbox{\vrule height 6pt}%
                         \marks1{b}\marks2{y}\hbox{\vrule height 6pt}}
          \setbox1=\vsplit0 to 6pt
          \message{S1=[\splitfirstmarks1]S2=[\splitbotmarks1]
                   S3=[\splitfirstmarks2]S4=[\splitbotmarks2]
                   S5=[\splitfirstmark]S6=[\splitbotmark]}
          \setbox1=\vsplit0 to 6pt
          \message{T1=[\splitfirstmarks1]T2=[\splitbotmarks1]
                   T3=[\splitfirstmarks2]T4=[\splitbotmarks2]
                   T5=[\splitfirstmark]T6=[\splitbotmark]}",
    )
    .transcript()
    .to_string();
    for expected in [
        "S1=[a]S2=[b]",
        "S3=[x]S4=[y]",
        "S5=[]S6=[]",
        "T1=[]T2=[]",
        "T3=[]T4=[]",
        "T5=[]T6=[]",
    ] {
        assert!(line.contains(expected), "missing {expected}: {line}");
    }
}

#[test]
fn rule_success_an_empty_vsplit_mark_is_a_first_mark() {
    // An empty token list is still a mark: it is the first mark in the head,
    // while the later mark is the last (etex.ch:5849, 5859).
    let line = run(
        r"\setbox0=\vbox{\marks1{}\marks1{z}\hbox{\vrule height 6pt}}
          \setbox1=\vsplit0 to 6pt
          \message{A=[\splitfirstmarks1]B=[\splitbotmarks1]}",
    )
    .transcript()
    .to_string();
    assert!(line.contains("A=[]B=[z]"), "{line}");
}

#[test]
fn rule_failure_a_bad_mark_class_is_a_bad_register_code() {
    // \marks<n> and the class-taking readers use scan_register_num
    // (etex.ch:21237, 1043): out of range is reported as Bad register code
    // and becomes class 0.
    let it = run(r"\marks32768{x}\topmarks32768\message{[\firstmarks1]}");
    assert!(has(&it, &prelum_expand::DiagnosticKind::BadRegisterCode(32768)));
    assert_eq!(it.transcript(), "[]");
}

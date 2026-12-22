//! pdfTeX character protrusion: margin kerns, margin-kern queries and the
//! `\pdfprotrudechars` levels (pdftex.web:24654, pdftex.web:25908,
//! pdftex.web:25988).

use prelum_box::{is_margin_kern_tag, Node};
use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

struct Cmr10;

impl FontSource for Cmr10 {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name != b"cmr10" {
            return None;
        }
        std::fs::read(tfm_path()).ok()
    }
}

fn tfm_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm")
}

fn run(src: &str) -> Option<Interpreter> {
    if !tfm_path().exists() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    Some(it)
}

const PRELUDE: &str = r"\hsize=20pt \parindent=0pt \parfillskip=0pt plus 1fil
\baselineskip=12pt \tolerance=10000 \showboxdepth=9 \showboxbreadth=40
\font\a=cmr10 at 10pt \lpcode\a`A=100 \rpcode\a`A=100 ";

#[test]
fn protrusion_inserts_margin_kerns_and_reports_the_left_margin() {
    let src = format!(
        "{PRELUDE}\\pdfprotrudechars=2
        \\setbox0=\\vbox{{\\noindent\\a A\\par}}
        \\setbox2=\\vbox{{\\unvbox0\\global\\setbox3=\\lastbox}}
        \\showbox3
        \\message{{[lp=\\the\\lpcode\\a`A|rp=\\the\\rpcode\\a`A|lk=\\the\\dimexpr\\leftmarginkern3\\relax|rk=\\the\\dimexpr\\rightmarginkern3\\relax|wd=\\the\\wd3]}}"
    );
    let Some(it) = run(&src) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(
        it.transcript()
            .contains("[lp=100|rp=100|lk=-1.0pt|rk=0.0pt|wd=20.0pt]"),
        "{}",
        it.transcript()
    );
    assert!(
        it.transcript().contains(r"\kern-1.0 (left margin)"),
        "{}",
        it.transcript()
    );
    assert!(
        it.transcript().contains(r"\kern-1.0 (right margin)"),
        "{}",
        it.transcript()
    );
    let list = match it.expander().eqtb().box_register(3) {
        Some(Node::HList(hlist)) => &hlist.list,
        other => panic!("box 3 is not an hbox: {other:?}"),
    };
    assert!(
        list.windows(2).any(|pair| {
            matches!(pair, [Node::Tag(tag), Node::Kern(w)]
                if *tag == prelum_box::KERN_TAG_LEFT_MARGIN && *w == -65_536)
        }),
        "{list:?}"
    );
    assert!(
        list.windows(2).any(|pair| {
            matches!(pair, [Node::Tag(tag), Node::Kern(w)]
                if *tag == prelum_box::KERN_TAG_RIGHT_MARGIN && *w == -65_536)
        }),
        "{list:?}"
    );
}

#[test]
fn protrusion_level_zero_leaves_the_paragraph_untouched() {
    let src = format!(
        "{PRELUDE}\\pdfprotrudechars=0
        \\setbox0=\\vbox{{\\noindent\\a A\\par}}
        \\setbox2=\\vbox{{\\unvbox0\\global\\setbox3=\\lastbox}}
        \\message{{[lk=\\the\\dimexpr\\leftmarginkern3\\relax|rk=\\the\\dimexpr\\rightmarginkern3\\relax|wd=\\the\\wd3]}}"
    );
    let Some(it) = run(&src) else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(
        it.transcript().contains("[lk=0.0pt|rk=0.0pt|wd=20.0pt]"),
        "{}",
        it.transcript()
    );
    let list = match it.expander().eqtb().box_register(3) {
        Some(Node::HList(hlist)) => &hlist.list,
        other => panic!("box 3 is not an hbox: {other:?}"),
    };
    assert!(
        !list.iter().any(|node| matches!(node, Node::Tag(tag) if is_margin_kern_tag(*tag))),
        "{list:?}"
    );
}

#[test]
fn protrusion_level_one_inserts_kerns_without_changing_breaks() {
    let src = format!(
        "{PRELUDE}\\pdfprotrudechars=1
        \\setbox0=\\vbox{{\\noindent\\a A\\par}}
        \\setbox2=\\vbox{{\\unvbox0\\global\\setbox3=\\lastbox}}
        \\message{{[lk=\\the\\dimexpr\\leftmarginkern3\\relax|wd=\\the\\wd3]}}"
    );
    let Some(it) = run(&src) else {
        return;
    };
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(
        it.transcript().contains("[lk=-1.0pt|wd=20.0pt]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn unboxing_removes_top_level_margin_kerns_like_pdftex() {
    let src = format!(
        "{PRELUDE}\\pdfprotrudechars=2
        \\setbox0=\\vbox{{\\noindent\\a A\\par}}
        \\setbox2=\\vbox{{\\unvbox0\\global\\setbox3=\\lastbox}}
        \\setbox4=\\hbox{{\\unhbox3}}
        \\message{{[lk=\\the\\dimexpr\\leftmarginkern4\\relax]}}"
    );
    let Some(it) = run(&src) else {
        return;
    };
    assert!(
        it.transcript().contains("[lk=0.0pt]"),
        "{}",
        it.transcript()
    );
    let list = match it.expander().eqtb().box_register(4) {
        Some(Node::HList(hlist)) => &hlist.list,
        other => panic!("box 4 is not an hbox: {other:?}"),
    };
    assert!(
        !list.iter().any(|node| matches!(node, Node::Tag(tag) if is_margin_kern_tag(*tag))),
        "{list:?}"
    );
}

fn line_glyph_counts(it: &Interpreter, box_register: u16) -> Vec<usize> {
    let list = match it.expander().eqtb().box_register(box_register) {
        Some(Node::VList(vlist)) => &vlist.list,
        other => panic!("box {box_register} is not a vbox: {other:?}"),
    };
    list.iter()
        .filter_map(|node| match node {
            Node::HList(hlist) => Some(
                hlist
                    .list
                    .iter()
                    .filter(|node| matches!(node, Node::Glyph(_)))
                    .count(),
            ),
            _ => None,
        })
        .collect()
}

#[test]
fn protrusion_level_two_changes_line_breaking_and_level_one_does_not() {
    let source = |level: i32| {
        format!(
            "\\hsize=16pt \\parindent=0pt \\parfillskip=0pt plus 1fil \\tolerance=10000
            \\pretolerance=10000 \\emergencystretch=0pt \\font\\a=cmr10 at 10pt
            \\lpcode\\a`A=100 \\rpcode\\a`A=100 \\pdfprotrudechars={level}
            \\setbox0=\\vbox{{\\noindent\\a A A A A\\par}}"
        )
    };
    let (Some(one), Some(two)) = (run(&source(1)), run(&source(2))) else {
        return;
    };
    assert!(one.diagnostics().is_empty(), "{:?}", one.diagnostics());
    assert!(two.diagnostics().is_empty(), "{:?}", two.diagnostics());
    assert_eq!(
        (line_glyph_counts(&one, 0), line_glyph_counts(&two, 0)),
        (vec![1, 1, 1, 1], vec![1, 2, 1])
    );
}

#[test]
fn a_non_last_line_reports_its_right_margin_kern() {
    let src = format!(
        "{PRELUDE}\\pdfprotrudechars=2
        \\setbox0=\\vbox{{\\noindent\\a A A A A\\par}}
        \\setbox2=\\vbox{{\\unvbox0 \\global\\setbox3=\\lastbox \\unskip \\unpenalty \\global\\setbox4=\\lastbox}}
        \\message{{[first:lk=\\the\\dimexpr\\leftmarginkern4\\relax|rk=\\the\\dimexpr\\rightmarginkern4\\relax|wd=\\the\\wd4]}}
        \\message{{[last:lk=\\the\\dimexpr\\leftmarginkern3\\relax|rk=\\the\\dimexpr\\rightmarginkern3\\relax|wd=\\the\\wd3]}}"
    );
    let Some(it) = run(&src) else {
        return;
    };
    assert!(
        it.transcript().contains("[first:lk=-1.0pt|rk=-1.0pt|wd=20.0pt]"),
        "{}",
        it.transcript()
    );
    assert!(
        it.transcript().contains("[last:lk=-1.0pt|rk=0.0pt|wd=20.0pt]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn char_codes_clamp_like_pdftex() {
    let src = format!(
        "{PRELUDE}\\lpcode\\a`A=5000 \\rpcode\\a`B=-5000 \\efcode\\a`A=-7
        \\message{{[lp=\\the\\lpcode\\a`A|rp=\\the\\rpcode\\a`B|ef=\\the\\efcode\\a`A]}}"
    );
    let Some(it) = run(&src) else {
        return;
    };
    assert!(
        it.transcript().contains("[lp=1000|rp=-1000|ef=0]"),
        "{}",
        it.transcript()
    );
}

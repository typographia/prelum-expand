//! `\pdfsavepos`: the position a page records when it ships.
//!
//! Test names follow the obligations in spec/savepos.allium.
//!
//! The numbers are checked against the dimensions the same run prints, not
//! against constants: the point is the walk, and a font metric that changes
//! in the reference tree must not make the test wrong.

use std::path::PathBuf;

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

fn tfm_path() -> PathBuf {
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

/// The numbers between `[` and `]` in a message, in order.
fn numbers(it: &Interpreter) -> Vec<i64> {
    it.transcript()
        .split(['[', ']'])
        .filter_map(|part| part.trim().parse::<i64>().ok())
        .collect()
}

const INCH: i64 = 4_736_286;

#[test]
fn rule_success_a_save_position_is_a_whatsit() {
    // The listing names it, the way pdfTeX prints the whatsit.
    let Some(it) = run("\\showboxdepth=3 \\showboxbreadth=10\
         \\font\\a=cmr10 \\setbox0=\\hbox{\\a A\\pdfsavepos}\\showbox0")
    else {
        return;
    };
    assert!(
        it.transcript().contains("\\pdfsavepos"),
        "the listing shows the whatsit: {}",
        it.transcript()
    );
    // It takes no room: a box with one is as wide as the same box without.
    let Some(it) = run("\\font\\a=cmr10\
         \\setbox0=\\hbox{\\a A\\pdfsavepos}\\setbox1=\\hbox{\\a A}\
         \\message{[\\number\\wd0][\\number\\wd1]}")
    else {
        return;
    };
    assert_eq!(numbers(&it), vec![i64::from(491_521), i64::from(491_521)]);
}

#[test]
fn rule_success_the_position_is_read_when_the_page_ships() {
    // At the very start of the page the position is the DVI origin, one
    // inch in from the corner.
    let Some(it) =
        run("\\setbox0=\\hbox{\\pdfsavepos}\\shipout\\box0 \\message{[\\the\\pdflastxpos]}")
    else {
        return;
    };
    assert_eq!(numbers(&it), vec![INCH]);
}

#[test]
fn rule_success_the_position_is_measured_from_the_page_corner() {
    // x is one inch plus what was set before the marker; y is measured up
    // from the bottom of a page whose height is \pdfpageheight.
    let Some(it) = run("\\font\\a=cmr10\
         \\setbox1=\\hbox{\\a A}\
         \\pdfpageheight=100pt\
         \\setbox0=\\vbox{\\hbox{\\a A\\pdfsavepos}}\
         \\shipout\\box0 \
         \\message{[\\the\\pdflastxpos][\\the\\pdflastypos][\\number\\wd1][\\number\\ht1]}")
    else {
        return;
    };
    let n = numbers(&it);
    assert_eq!(n.len(), 4, "four numbers: {n:?}");
    let (x, y, width, height) = (n[0], n[1], n[2], n[3]);
    assert_eq!(x, INCH + width, "x counts from the left edge");
    assert_eq!(
        y,
        100 * 65_536 - height - INCH,
        "y counts up from the bottom of \\pdfpageheight"
    );
}

#[test]
fn rule_success_a_deferred_write_reads_the_position_before_it_in_the_page() {
    // The page walk updates \pdflastxpos at each \pdfsavepos in node order,
    // so a deferred \write expanded later in the same page sees it.
    let Some(it) = run(
        "\\font\\a=cmr10 \\pdfpageheight=100pt\
         \\setbox0=\\vbox{\
           \\hbox{\\a A\\pdfsavepos\\write16{[a=\\the\\pdflastxpos]}}\
           \\hbox{\\a AA\\write16{[b=\\the\\pdflastxpos]}\\pdfsavepos\
             \\write16{[c=\\the\\pdflastxpos]}}}\
         \\shipout\\box0",
    ) else {
        return;
    };
    let text = it.transcript();
    assert!(text.contains(&format!("[a={}]", INCH + 491_521)), "{text}");
    assert!(text.contains(&format!("[b={}]", INCH + 491_521)), "{text}");
    assert!(
        text.contains(&format!("[c={}]", INCH + 2 * 491_521)),
        "{text}"
    );
}

#[test]
fn rule_failure_the_position_is_measured_from_the_page_corner_1() {
    // Nothing has shipped, so there is no position to measure.
    let Some(it) =
        run("\\setbox0=\\hbox{\\pdfsavepos}\\message{[\\the\\pdflastxpos][\\the\\pdflastypos]}")
    else {
        return;
    };
    assert_eq!(numbers(&it), vec![0, 0]);
}

#[test]
fn rule_success_a_position_that_never_ships_changes_nothing() {
    // The second box holds a marker at a different place, but it is never
    // shipped, so the values still describe the first page.
    let Some(it) = run("\\font\\a=cmr10\
         \\setbox0=\\hbox{\\a A\\pdfsavepos}\\shipout\\box0 \
         \\setbox1=\\hbox{\\a AA\\pdfsavepos}\
         \\message{[\\the\\pdflastxpos]}")
    else {
        return;
    };
    assert_eq!(numbers(&it), vec![INCH + 491_521]);
}

#[test]
fn rule_failure_a_position_that_never_ships_changes_nothing_1() {
    // Shipping it is what moves the value.
    let Some(it) = run("\\font\\a=cmr10\
         \\setbox0=\\hbox{\\a A\\pdfsavepos}\\shipout\\box0 \
         \\setbox1=\\hbox{\\a AA\\pdfsavepos}\\shipout\\box1 \
         \\message{[\\the\\pdflastxpos]}")
    else {
        return;
    };
    assert_eq!(numbers(&it), vec![INCH + 2 * 491_521]);
}

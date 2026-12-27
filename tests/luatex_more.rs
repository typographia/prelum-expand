//! LuaTeX's position and math-style primitives.

use std::path::PathBuf;

use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality};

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

fn run_font(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.set_font_source(Box::new(Cmr10));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn numbers(it: &Interpreter) -> Vec<i64> {
    let text = it.transcript();
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() || (bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if let Ok(v) = std::str::from_utf8(&bytes[start..i]).unwrap_or("").parse::<i64>() {
                out.push(v);
            }
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn lua_savepos_and_last_positions_match_the_pdf_names() {
    let it = run(r"\setbox0=\hbox{\savepos}\shipout\box0 \message{[\the\lastxpos][\the\lastypos]}");
    assert_eq!(numbers(&it), vec![4_736_286, 4_736_286], "{}", it.transcript());
}

#[test]
fn lua_mathstyle_tracks_display_text_script_and_groups() {
    let it = run(r"\message{out[\mathstyle]}$$\message{disp[\mathstyle]}$$$\message{in[\mathstyle]}\scriptstyle\message{scr[\mathstyle]}{\textstyle\message{grp[\mathstyle]}}\message{after[\mathstyle]}$\message{end[\mathstyle]}");
    let text = it.transcript();
    for want in [
        "out[-1]",
        "disp[0]",
        "in[2]",
        "scr[4]",
        "grp[2]",
        "after[4]",
        "end[-1]",
    ] {
        assert!(text.contains(want), "missing {want} in {text}");
    }
}

#[test]
fn lua_cramped_styles_report_their_codes() {
    let it = run(r"$\crampeddisplaystyle\message{cd[\mathstyle]}\crampedtextstyle\message{ct[\mathstyle]}\crampedscriptstyle\message{cs[\mathstyle]}\crampedscriptscriptstyle\message{css[\mathstyle]}$");
    let text = it.transcript();
    for want in ["cd[1]", "ct[3]", "cs[5]", "css[7]"] {
        assert!(text.contains(want), "missing {want} in {text}");
    }
}

#[test]
fn lua_cramped_style_outside_math_opens_a_formula() {
    let it = run(r"\crampedtextstyle\message{[\mathstyle]}x$");
    assert!(it.transcript().contains("[3]"), "{}", it.transcript());
}

#[test]
fn lua_clearmarks_wipes_the_class_marks() {
    let it = run(r"\vsize=200pt\marks1{a}\hbox{A}\penalty-10000\message{B[\topmarks1|\firstmarks1|\botmarks1]}\clearmarks1\message{C[\topmarks1|\firstmarks1|\botmarks1]}");
    let text = it.transcript();
    assert!(text.contains("B[|a|a]"), "{text}");
    assert!(text.contains("C[||]"), "{text}");
}

#[test]
fn lua_clearmarks_clears_class_zero_too() {
    let it = run(r"\vsize=200pt\mark{z}\hbox{A}\penalty-10000\message{B[\firstmark|\botmark]}\clearmarks0\message{C[\firstmark|\botmark]}");
    let text = it.transcript();
    assert!(text.contains("B[z|z]"), "{text}");
    assert!(text.contains("C[|]"), "{text}");
}

#[test]
fn lua_fontid_reads_and_setfontid_selects_a_font() {
    let it = run_font(r"\font\a=cmr10 \message{A[\fontid\a]}\setfontid\fontid\a \message{B[\fontid\font]}\setfontid999999\message{C[\fontid\font]}");
    let n = numbers(&it);
    assert_eq!(n.len(), 3, "{}", it.transcript());
    assert!(n[0] > 0 && n[0] == n[1], "font ids agree: {n:?} transcript={} diags={:?}", it.transcript(), it.diagnostics());
    assert_eq!(n[1], n[2], "an invalid id leaves the current font: {n:?}");
}

#[test]
fn lua_ignoreligaturesinfont_sets_and_reads_the_font_flag() {
    let it = run_font(r"\font\a=cmr10 \message{\ifnum\ignoreligaturesinfont\a=0 B\else N\fi}\ignoreligaturesinfont\a \message{\ifnum\ignoreligaturesinfont\a=1 A\else N\fi}");
    assert_eq!(it.transcript().split_whitespace().collect::<String>(), "BA");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_aligntab_and_alignmark_build_the_same_alignment_as_amp_and_sharp() {
    let it = run_font(r"\font\a=cmr10 \a \setbox0=\vbox{\halign{\hfil#\hfil&\hfil#\hfil\cr A\aligntab B\cr}}\setbox1=\vbox{\halign{\hfil\alignmark\hfil&\hfil\alignmark\hfil\cr A&B\cr}}\message{[\number\wd0][\number\wd1]}");
    let n = numbers(&it);
    assert_eq!(n.len(), 2, "{} {:?}", it.transcript(), it.diagnostics());
    assert!(n[0] > 0 && n[0] == n[1], "{n:?} {:?}", it.diagnostics());
}

#[test]
fn lua_copyfont_copies_the_font_metrics_under_a_new_id() {
    let it = run_font(r"\font\a=cmr10 \copyfont\b=\a \setbox0=\hbox{\a A}\setbox1=\hbox{\b A}\message{[\fontid\a][\fontid\b][\number\wd0][\number\wd1]}");
    let n = numbers(&it);
    assert_eq!(n.len(), 4, "{} {:?}", it.transcript(), it.diagnostics());
    assert!(n[0] > 0 && n[1] > n[0], "{n:?}");
    assert_eq!(n[2], n[3], "{n:?}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_expandglyphsinfont_records_font_expansion() {
    let it = run(r"\expandglyphsinfont\nullfont 105 23 10 autoexpand \message{[ok]}");
    assert!(it.transcript().contains("[ok]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    let expand = pdf.font_expansion.get(&0).expect("font expansion");
    assert_eq!((expand.stretch, expand.shrink, expand.step), (100, 20, 10));
}

#[test]
fn lua_insertht_reports_the_class_height_on_the_page() {
    let it = run(r"\vsize=200pt\message{A[\insertht10]}\insert10{\vbox{\hrule height 10pt width 1pt}}\message{B[\insertht10]}");
    let text = it.transcript();
    assert!(text.contains("A[0pt]"), "{text}");
    assert!(text.contains("B[10.0pt]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

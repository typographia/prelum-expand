//! e-Trip parity work (LATEX-07): kern subtypes, display direction markers,
//! line numbers in `\write`, conditional and assignment traces, group
//! tracing/`\showgroups`, math-mode `\lastnodetype`, protected macros, and
//! deferred openout/closeout whatsits.

use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable};

struct Reference;

impl FontSource for Reference {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let path = match name {
            b"cmr10" => "refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm",
            b"cmsy10" => "refs/engines/texlive-source/texk/dvipsk/testdata/cmsy10.tfm",
            b"cmex10" => "refs/engines/texlive-source/texk/dvipsk/testdata/cmex10.tfm",
            _ => return None,
        };
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        std::fs::read(root.join(path)).ok()
    }
}

fn refs_are_checked_out() -> bool {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs/engines/texlive-source/texk/dvipdfm-x/tests/cmr10.tfm")
        .exists()
}

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn run_with_reference(src: &str) -> Option<Interpreter> {
    if !refs_are_checked_out() {
        return None;
    }
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.set_font_source(Box::new(Reference));
    let full = format!(
        concat!(
            r"\font\tenrm=cmr10 \font\tensy=cmsy10 \font\tenex=cmex10 ",
            r"\textfont0=\tenrm \textfont1=\tenrm \textfont2=\tensy ",
            r"\textfont3=\tenex \scriptfont0=\tenrm \scriptfont1=\tenrm ",
            r"\scriptfont2=\tensy \scriptfont3=\tenex ",
            r"\scriptscriptfont0=\tenrm \scriptscriptfont1=\tenrm ",
            r"\scriptscriptfont2=\tensy \scriptscriptfont3=\tenex ",
            r"\tenrm \hsize=100pt \showboxdepth=9999 \showboxbreadth=9999 ",
            "{}"
        ),
        src
    );
    it.push_source(Box::new(BytesSource::new("test", full.into_bytes())));
    it.run();
    Some(it)
}

#[test]
fn kern_subtype_spelling_normal_explicit_and_accent() {
    // Font kerning is a normal kern (`\kern` with no space), `\kern` is
    // explicit (a space), and the two kerns `\accent` inserts are accent
    // kerns (` (for accent)`), as `show_box` prints them (tex.web:3813).
    let Some(it) = run_with_reference(
        r"\font\a=cmr10 \a \setbox0=\hbox{AV}\showbox0 \
          \setbox1=\hbox{\kern2pt}\showbox1 \setbox2=\hbox{\accent19 A}\showbox2",
    ) else {
        return;
    };
    let text = it.transcript();
    assert!(text.contains(r".\kern-1.11113"), "{text}");
    assert!(text.contains(r".\kern 2.0"), "{text}");
    assert!(text.contains(r".\kern 1.25 (for accent)"), "{text}");
    assert!(text.contains(r".\kern -6.25002 (for accent)"), "{text}");
}

#[test]
fn display_carries_the_display_marker_and_direction_wrappers() {
    // A display interrupted after an RTL run is a unit between `\beginM` and
    // `\endM` with kerns filling the rest of the measure (etex.ch:4475), and
    // its hlist is marked `display` for `show_box`.
    let Some(it) = run_with_reference(
        r"\TeXXeTstate=1 \showboxdepth=9999 \showboxbreadth=9999 \setbox0=\vbox{\noindent\beginR x $$y$$}\showbox0 \message{[\the\predisplaydirection]}",
    ) else {
        return;
    };
    let text = it.transcript();
    assert!(text.contains(r"\beginM"), "{text}");
    assert!(text.contains(", display"), "{text}");
    assert!(text.contains(r"\endM"), "{text}");
    assert!(text.contains(r"\kern"), "{text}");
    assert!(text.contains("[-1]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn inputlineno_inside_write_expansion_is_the_writing_line() {
    // `\write` scans its text without a line of its own, so `\inputlineno`
    // inside the expansion is the line of the `\write` (e-Trip line 289).
    let it = run("\\immediate\\write16{x\\the\\inputlineno}\n");
    assert_eq!(it.transcript(), "x1\n");
}

#[test]
fn tracingifs_prints_entry_and_delimiter_levels() {
    let it = run(concat!(
        "\\tracingifs=1\n",
        "\\iftrue\\iffalse\\else\\fi\\fi"
    ));
    let text = it.transcript();
    assert!(text.contains(r"\iftrue: (level 1) entered on line 2"), "{text}");
    assert!(text.contains(r"\iffalse: (level 2) entered on line 2"), "{text}");
    assert!(text.contains(r"\else: \iffalse (level 2) entered on line 2"), "{text}");
    assert!(text.contains(r"\fi: \iffalse (level 2) entered on line 2"), "{text}");
}

#[test]
fn tracingassigns_reassigning_does_not_save_and_tracingrestores_stops_at_zero() {
    // e-TeX's `eq_word_define` returns at `reassigning` without saving
    // (etex.ch:6017), so the group has nothing to restore for `\count0`.
    let it = run("\\tracingassigns=1\\count0=1\n");
    assert_eq!(
        it.transcript(),
        "{into \\tracingassigns=1}\n{reassigning \\count0=1}\n"
    );
    // Restoring `\tracingrestores` to zero prints nothing more: the trace
    // test reads the restored value (etex.ch:6072).
    let it = run("{\\tracingrestores=1\\count0=5}\n");
    assert_eq!(it.transcript(), "{restoring \\count0=1}\n");
}

#[test]
fn group_tracing_reports_the_box_kinds_and_showgroups_annotations() {
    let it = run("\\tracinggroups=1 \\setbox0=\\vbox{\\hbox{\\message{[\\the\\currentgrouptype]}\\showgroups}}\n");
    let text = it.transcript();
    assert!(text.contains("{entering vbox group (level 1) at line 1}"), "{text}");
    assert!(text.contains("{entering adjusted hbox group (level 2) at line 1}"), "{text}");
    assert!(text.contains("[3]"), "{text}");
    assert!(text.contains("### adjusted hbox group (level 2) entered at line 1 (\\hbox{)"), "{text}");
    assert!(text.contains("### vbox group (level 1) entered at line 1 (\\setbox0=\\vbox{)"), "{text}");
    assert!(text.contains("{leaving adjusted hbox group (level 2) entered at line 1}"), "{text}");
    assert!(text.contains("{leaving vbox group (level 1) entered at line 1}"), "{text}");
}

#[test]
fn lastnodetype_in_a_math_list_counts_noads_as_math_mode_nodes() {
    // Inside a formula the tail is an mlist item: empty is -1 and a noad is
    // 15 (`unset_node+2`, etex.ch:1276).
    let Some(it) = run_with_reference(
        r"$\message{[\the\lastnodetype]}\mathchar`A\message{[\the\lastnodetype]}$",
    ) else {
        return;
    };
    assert!(it.transcript().contains("[-1] [15]"), "{}", it.transcript());
}

#[test]
fn protected_macro_via_unexpanded_bgroup_keeps_its_body() {
    // `\protected\unexpanded\bgroup...` reaches `\def` through `\bgroup`
    // and the protected prefix (e-Trip line 406).
    let it = run(concat!(
        "\\let\\bgroup={ \\let\\egroup=}\n",
        "\\protected\\def\\2{} \\let\\3=\\2\n",
        "\\protected\\unexpanded\\bgroup\\2\\protected\\3\\protected\\def\\1{\\2}} \\show\\1\n"
    ));
    let text = it.transcript();
    assert!(text.contains("> \\1=\\protected macro:"), "{text}");
    assert!(text.contains("->\\2."), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn tracingmacros_reaches_the_transcript_with_tracingonline_on() {
    let it = run("\\tracingmacros=1 \\tracingonline=1 \\def\\a{x}\\message{\\a}");
    let text = it.transcript();
    assert!(text.contains("\\a ->x"), "{text}");
    assert!(text.ends_with('x'), "{text}");
}

#[test]
fn deferred_openout_write_and_closeout_are_whatsits() {
    let it = run(
        "\\showboxdepth=99 \\showboxbreadth=99 \\setbox0=\\vbox{\\openout1=foo \\write1{x}\\closeout1}\\showbox0",
    );
    let text = it.transcript();
    assert!(text.contains(".\\openout1=foo"), "{text}");
    assert!(text.contains(".\\write1{x}"), "{text}");
    assert!(text.contains(".\\closeout1"), "{text}");
}

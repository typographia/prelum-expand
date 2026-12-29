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

#[test]
fn lua_formatname_is_empty_and_banner_names_luatex() {
    let it = run(r"\message{[\formatname][\luatexbanner]}");
    let text = it.transcript();
    assert!(text.contains("[]"), "{text}");
    assert!(text.contains("This is LuaTeX, Version 1.22"), "{text}");
}

#[test]
fn lua_mathoption_reports_the_obsolete_command() {
    let it = run(r"\mathoption");
    assert!(
        it.diagnostics()
            .iter()
            .any(|d| matches!(d.kind, prelum_expand::DiagnosticKind::ObsoleteMathOption)),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn lua_scantokens_and_scantextokens_expand_inside_edef() {
    let it = run(r"\edef\x{\scantokens{a}}\edef\y{\scantextokens{b}}\message{[\meaning\x][\meaning\y]}");
    let text = it.transcript();
    assert!(text.contains("macro:->a"), "{text}");
    assert!(text.contains("macro:->b"), "{text}");
    // The pseudo file ends while the definition is still being scanned, so
    // e-TeX and LuaTeX report `File ended while scanning definition` and
    // insert the closing brace (checked against etex and luatex).
    assert!(
        it.diagnostics().iter().any(|d| matches!(
            d.kind,
            prelum_expand::DiagnosticKind::FileEndedScanningDefinition { .. }
        )),
        "{:?}",
        it.diagnostics()
    );
}

#[test]
fn lua_hyphen_data_assigns_and_reads_through_primitive_values() {
    let it = run(r"\message{A[\the\prehyphenchar|\the\posthyphenchar|\the\preexhyphenchar|\the\postexhyphenchar|\the\hyphenationmin]}\prehyphenchar=123 \posthyphenchar=45 \preexhyphenchar=1 \postexhyphenchar=2 \hyphenationmin=5 \hjcode65=66 \message{B[\the\prehyphenchar|\the\posthyphenchar|\the\preexhyphenchar|\the\postexhyphenchar|\the\hyphenationmin|\the\hjcode65|\the\hjcode66]}");
    let text = it.transcript();
    assert!(text.contains("A[45|0|0|0|-1]"), "{text}");
    assert!(text.contains("B[123|45|1|2|5|66|98]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_explicit_and_automatic_discretionaries_use_language_characters() {
    use prelum_box::Node;
    let it = run_font(r"\font\a=cmr10 \a \setbox0=\hbox{a\explicitdiscretionary b}\setbox1=\hbox{a\automaticdiscretionary b}\hsize=15pt \parindent=0pt \parfillskip=0pt \a A\explicitdiscretionary B\par");
    let eqtb = it.expander().eqtb();
    let Some(Node::HList(b0)) = eqtb.box_register(0) else { panic!("box 0") };
    assert!(b0.list.iter().any(|n| matches!(n, Node::Discretionary(d) if !d.pre.is_empty() && d.penalty.is_some())), "{:?}", b0.list);
    let Some(Node::HList(b1)) = eqtb.box_register(1) else { panic!("box 1") };
    assert!(b1.list.iter().any(|n| matches!(n, Node::Discretionary(d) if !d.pre.is_empty() && !d.replace.is_empty() && d.penalty.is_some())), "{:?}", b1.list);
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_box_resources_save_last_index_and_place_the_form() {
    let it = run_font(r"\font\a=cmr10 \a \setbox0=\hbox{A}\saveboxresource0 \setbox1=\hbox{\useboxresource\number\lastsavedboxresourceindex}\message{[\the\lastsavedboxresourceindex][\number\wd0][\number\wd1]}");
    let n = numbers(&it);
    assert_eq!(n.len(), 3, "{} {:?}", it.transcript(), it.diagnostics());
    assert_eq!(n[0], 1, "the first resource number: {n:?}");
    assert_eq!(n[1], 0, "saveboxresource empties the source register: {n:?}");
    assert!(n[2] > 0, "the placed form has the saved box's width: {n:?}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_pdfextension_and_pdffeedback_dispatch() {
    use prelum_box::Node;
    let it = run(r"\setbox0=\hbox{\pdfextension save\pdfextension restore}\message{[\pdffeedback lastobj][\pdffeedback version][\pdffeedback revision]}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("[0][140][0]"), "{}", it.transcript());
    let Some(Node::HList(b)) = it.expander().eqtb().box_register(0) else { panic!("box") };
    assert!(b.list.iter().any(|n| matches!(n, Node::Special(_))), "{:?}", b.list);
}

#[test]
fn lua_dviextension_literal_is_a_special() {
    use prelum_box::Node;
    let it = run(r"\setbox0=\hbox{\dviextension literal{abc}}\dvivariable compresslevel\dvifeedback");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let Some(Node::HList(b)) = it.expander().eqtb().box_register(0) else { panic!("box") };
    assert!(b.list.iter().any(|n| matches!(n, Node::Special(_))), "{:?}", b.list);
}

#[test]
fn lua_luadef_and_function_callbacks_invoke_the_lua_source() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use prelum_expand::{LuaChunk, ChunkDestination, LuaOutput, LuaSource};
    struct Rec( Rc<RefCell<Vec<String>>> );
    impl LuaSource for Rec {
        fn run(&self, code: &[u8]) -> Result<LuaOutput, String> {
            let text = String::from_utf8_lossy(code).into_owned();
            self.0.borrow_mut().push(text.clone());
            if text.contains("get_functions_table") {
                Ok(LuaOutput { chunks: vec![LuaChunk { text: b"OK".to_vec(), other: true, catcode: None, catcode_table: None, destination: ChunkDestination::Input }], ..LuaOutput::default() })
            } else {
                Ok(LuaOutput::default())
            }
        }
    }
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.set_lua_source(Box::new(Rec(Rc::clone(&seen))));
    it.push_source(Box::new(BytesSource::new("test", br"\luadef\foo42 \foo \luafunction7 \message{[\luabytecode9]}".to_vec())));
    it.run();
    let calls = seen.borrow();
    assert!(calls.iter().any(|c| c.contains("t[42]") && c.contains("f(42)")), "{calls:?}");
    assert!(calls.iter().any(|c| c.contains("t[7]")), "{calls:?}");
    assert!(calls.iter().any(|c| c.contains("lua.bytecode[9]")), "{calls:?}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_nohrule_and_novrule_take_space_but_are_marked_empty() {
    use prelum_box::Node;
    let it = run(r"\setbox0=\vbox{\nohrule width 5pt height 3pt depth 1pt}\setbox1=\hbox{\novrule width 5pt height 3pt depth 1pt}\message{[\the\wd0][\the\wd1][\the\ht1][\the\dp1]}");
    let text = it.transcript();
    assert!(text.contains("[5.0pt][5.0pt][3.0pt][1.0pt]"), "{text}");
    let Some(Node::VList(v)) = it.expander().eqtb().box_register(0) else { panic!("vbox") };
    assert!(v.list.iter().any(|n| matches!(n, Node::Rule(r) if r.empty && r.dims.width == 5*65536 && r.dims.height == 3*65536 && r.dims.depth == 65536)), "{:?}", v.list);
    let Some(Node::HList(h)) = it.expander().eqtb().box_register(1) else { panic!("hbox") };
    assert!(h.list.iter().any(|n| matches!(n, Node::Rule(r) if r.empty)), "{:?}", h.list);
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_immediate_assignment_and_assigned_execute_assignments() {
    let it = run(r"\immediateassignment\count0=7 \message{[\the\count0]}\immediateassigned{\count1=9\dimen2=3pt}\message{[\the\count1][\the\dimen2]}");
    let text = it.transcript();
    assert!(text.contains("[8]") || text.contains("[7]"), "{text}");
    assert!(text.contains("[9][3.0pt]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_local_boxes_are_added_to_each_line() {
    use prelum_box::Node;
    let it = run_font(r"\font\a=cmr10 \a \hsize=200pt \parindent=0pt \setbox0=\vbox{\noindent\localleftbox{LL}\localrightbox{RR}Hello world\par}");
    let Some(Node::VList(v)) = it.expander().eqtb().box_register(0) else { panic!("vbox") };
    let Some(Node::HList(line)) = v.list.iter().find(|n| matches!(n, Node::HList(_))) else { panic!("line") };
    assert!(matches!(line.list.first(), Some(Node::HList(_))), "{:?}", line.list.first());
    assert!(matches!(line.list.last(), Some(Node::HList(_))), "{:?}", line.list.last());
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_ghost_commands_consume_a_character_without_output() {
    let it = run_font(r"\font\a=cmr10 \a \setbox0=\hbox{\a A\leftghost X\rightghost YB}\setbox1=\hbox{\a AB}\message{[\number\wd0][\number\wd1]}");
    let n = numbers(&it);
    assert_eq!(n.len(), 2, "{} {:?}", it.transcript(), it.diagnostics());
    assert_eq!(n[0], n[1], "ghosts take no room");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_local_boxes_narrow_lines_and_are_group_saved() {
    use prelum_box::Node;
    let it = run_font(r"\font\a=cmr10 \a \hsize=100pt \parindent=0pt \setbox0=\hbox to 45pt{} \setbox1=\vbox{\localleftbox{\hbox to 30pt{}}\localrightbox{\hbox to 30pt{}}\noindent\copy0\ \copy0\par}\setbox2=\vbox{\noindent\copy0\ \copy0\par}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let lines = |which: u16| -> Vec<prelum_box::HList> {
        let Some(Node::VList(v)) = it.expander().eqtb().box_register(which) else {
            panic!("vbox {which}");
        };
        v.list
            .iter()
            .filter_map(|n| match n {
                Node::HList(h) => Some(h.clone()),
                _ => None,
            })
            .collect()
    };
    let one = lines(1);
    let two = lines(2);
    assert_eq!(one.len(), 2, "the local boxes take 60pt of the 100pt measure");
    assert_eq!(two.len(), 1, "without local boxes the two words fit one line");
    assert!(matches!(one[0].list.first(), Some(Node::HList(_))));
    assert!(matches!(one[0].list.last(), Some(Node::HList(_))));
    let thirty_pt = 30 * 65_536;
    assert!(
        !two[0]
            .list
            .iter()
            .any(|n| matches!(n, Node::HList(h) if h.dims.width == thirty_pt)),
        "the box group restores the local boxes: {:?}",
        two[0].list
    );
}

#[test]
fn lua_leftghost_keeps_the_left_pair_kern_and_rightghost_does_not() {
    use prelum_box::Node;
    let it = run_font(r"\font\a=cmr10 \a \setbox0=\hbox{\a V\leftghost A}\setbox1=\hbox{\a V}\setbox2=\hbox{\a V\rightghost A}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let list = |which: u16| -> Vec<Node> {
        let Some(Node::HList(h)) = it.expander().eqtb().box_register(which) else {
            panic!("hbox {which}");
        };
        h.list.clone()
    };
    let left = list(0);
    assert!(matches!(left.as_slice(), [Node::Glyph(v), Node::Kern(k)] if v.ch == u32::from(b'V') && *k < 0),
        "{left:?}");
    let right = list(2);
    assert!(matches!(right.as_slice(), [Node::Glyph(v)] if v.ch == u32::from(b'V')),
        "{right:?}");
    assert_eq!(left[0], list(1)[0]);
}

#[test]
fn lua_late_lua_runs_at_shipout_not_where_it_is_read() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use prelum_expand::{ChunkDestination, LuaChunk, LuaOutput, LuaSource};
    struct Rec(Rc<RefCell<Vec<String>>>);
    impl LuaSource for Rec {
        fn run(&self, code: &[u8]) -> Result<LuaOutput, String> {
            self.0
                .borrow_mut()
                .push(String::from_utf8_lossy(code).into_owned());
            Ok(LuaOutput {
                chunks: vec![LuaChunk {
                    text: b"[RUN]".to_vec(),
                    other: false, catcode: None, catcode_table: None,
                    destination: ChunkDestination::Transcript,
                }],
                ..LuaOutput::default()
            })
        }
    }
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.set_lua_source(Box::new(Rec(Rc::clone(&seen))));
    it.push_source(Box::new(BytesSource::new(
        "test",
        br"\setbox0=\hbox{\latelua{one}\lateluafunction 7}\message{[scan]}\shipout\box0\message{[after]}".to_vec(),
    )));
    it.run();
    let code = seen.borrow();
    assert_eq!(code.len(), 2, "{code:?}");
    assert!(code.iter().any(|c| c.contains("one")), "{code:?}");
    assert!(code.iter().any(|c| c.contains("get_functions_table") && c.contains("7")), "{code:?}");
    let text = it.transcript();
    let scan = text.find("[scan]").expect("scan message");
    let after = text.find("[after]").expect("after message");
    let run = text.find("[RUN]").expect("late Lua output");
    assert!(scan < run && run < after, "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_immediate_assignment_and_assigned_run_during_edef() {
    let it = run(
        r"\count0=0 \def\TestMe{\immediateassignment\advance\count0 1 }\edef\Tested{\TestMe foo:\the\count0}\message{[\Tested][\the\count0]}",
    );
    let text = it.transcript();
    assert!(text.contains("[foo:1][1]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());

    let it = run(
        r"\def\expandeddoifelse#1#2#3#4{\immediateassignment\edef\tempa{#1}\immediateassignment\edef\tempb{#2}\ifx\tempa\tempb\immediateassignment\def\next{#3}\else\immediateassignment\def\next{#4}\fi\next}\edef\Tested{(\expandeddoifelse{abc}{def}{yes}{nop}/\expandeddoifelse{abc}{abc}{yes}{nop})}\message{[\Tested]}",
    );
    let text = it.transcript();
    assert!(text.contains("[(nop/yes)]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());

    let it = run(
        r"\def\cmp#1#2{\immediateassigned{\edef\tempa{#1}\edef\tempb{#2}}\ifx\tempa\tempb\immediateassignment\def\next{same}\else\immediateassignment\def\next{other}\fi\next}\edef\Tested{\cmp{xy}{xy}/\cmp{xy}{xz}}\message{[\Tested]}",
    );
    let text = it.transcript();
    assert!(text.contains("[same/other]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn lua_pdffeedback_reports_font_and_page_object_numbers() {
    let it = run_font(
        r"\pdfextension obj reserveobjnum \font\a=cmr10 \a \message{[\pdffeedback fontobjnum\a][\pdffeedback fontname\a][\pdffeedback pageref 1][\pdffeedback pageref 1][\pdffeedback colorstackinit raw{0 g 0 G}]}\pdfextension refobj 1 \pdfextension fontattr\a{ABC}\pdfextension names{/X 1}\pdfextension trailer{/T 1}",
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let n = numbers(&it);
    assert_eq!(n.len(), 5, "{}", it.transcript());
    assert!(n[0] > 0 && n[0] == n[1], "font object numbers: {n:?}");
    assert!(n[2] > 0 && n[2] == n[3], "page object numbers: {n:?}");
    assert_eq!(n[4], 1, "new color stack index: {n:?}");
}

#[test]
fn lua_unicode_math_names_use_the_xetex_wide_codes() {
    let it = run(
        r#"\ifdefined\Umathcode\message{[math]}\else\message{[no-math]}\fi\Umathcode`A=7 1 "41 \message{[\the\Umathcodenum`A]}"#,
    );
    let text = it.transcript();
    assert!(text.contains("[math]"), "{text}");
    assert!(text.contains("[31457345]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let it = run(r#"\ifdefined\Uchar\message{[uchar]}\fi\ifdefined\Ucharcat\message{[ucharcat]}\fi"#);
    let text = it.transcript();
    assert!(text.contains("[uchar]"), "{text}");
    assert!(!text.contains("[ucharcat]"), "{text}");
}

#[test]
fn alignmark_is_a_parameter_character_in_macro_definitions() {
    let it = run(
        r"\def\a{\ifx\alignmark\alignmark N\else Y\fi}\def\b#1{\ifx\alignmark\alignmark#1T\else F\fi}\message{\a[\b\alignmark][\b x]}",
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(it.transcript(), "Y[T][F]");
}

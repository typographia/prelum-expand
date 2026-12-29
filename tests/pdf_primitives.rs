//! PDF-output primitives: parsing, state, and expansion.

use prelum_expand::eqtb::{DimenPar, IntPar};
use prelum_expand::{DiagnosticKind, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::PdfTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn colorstackinit_numbers_stacks_and_records_their_modes() {
    let it = run(
        "\\edef\\a{\\pdfcolorstackinit{0 g 0 G}}\
         \\edef\\b{\\pdfcolorstackinit page direct {1 0 0 rg 0 0 1 RG}}\
         \\message{[\\a][\\b]}",
    );
    assert!(it.transcript().contains("[1][2]"), "{}", it.transcript());
    let eqtb = it.expander().eqtb();
    let stacks = &eqtb.pdf().color_stacks;
    assert_eq!(stacks.len(), 3, "the default stack plus two");
    assert_eq!(stacks[1].init, b"0 g 0 G");
    assert_eq!(stacks[1].literal_mode, 0);
    assert!(!stacks[1].page_start);
    assert_eq!(stacks[2].init, b"1 0 0 rg 0 0 1 RG");
    assert_eq!(stacks[2].literal_mode, 2);
    assert!(stacks[2].page_start);
}

#[test]
fn pdf_font_size_expands_to_printed_points() {
    let it = run("\\message{[\\pdffontsize\\nullfont]}");
    assert!(it.transcript().contains("[0.0pt]"), "{}", it.transcript());
}

#[test]
fn pdf_object_reservation_and_last_item_values() {
    let it = run(
        "\\pdfobj reserveobjnum \
         \\edef\\a{\\the\\pdflastobj}\
         \\pdfobj useobjnum \\a {<< /Test 1 >>}\
         \\message{[\\a][\\the\\pdfretval][\\number\\pdflastobj]}",
    );
    assert!(it.transcript().contains("[1][0][1]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    let data = pdf.objects.get(&1).expect("object 1 is recorded");
    assert!(
        String::from_utf8_lossy(data).contains("Test"),
        "object body: {:?}",
        String::from_utf8_lossy(data)
    );
}

#[test]
fn pdf_object_use_of_missing_object_sets_retval() {
    let it = run("\\pdfobj useobjnum 99 {<<>>}\\message{[\\the\\pdfretval]}");
    assert!(it.transcript().contains("[-1]"), "{}", it.transcript());
    assert!(it.diagnostics().iter().any(|d| matches!(
        &d.kind,
        DiagnosticKind::PdfBackend { primitive: "pdfobj", .. }
    )));
}

#[test]
fn pdf_ximage_records_geometry_and_dimensions() {
    let it = run(
        "\\pdfximage width 10pt height 20pt depth 5pt {image.pdf}\
         \\message{[\\the\\pdflastximage][\\the\\pdflastximagepages][\\the\\pdflastximagecolordepth]}",
    );
    assert!(
        it.transcript().contains("[1][1][8]"),
        "{}",
        it.transcript()
    );
    let pdf = it.expander().eqtb().pdf();
    let ximage = pdf.ximages.get(&1).expect("image 1 is recorded");
    assert_eq!(ximage.name, b"image.pdf");
    assert_eq!(ximage.width, 10 * 65_536);
    assert_eq!(ximage.height, 20 * 65_536);
    assert_eq!(ximage.depth, 5 * 65_536);
    assert_eq!(ximage.page, 1);
}

#[test]
fn pdf_margin_dimensions_are_masked_pdf_parameters() {
    let it = run("\\pdflinkmargin=2pt \\pdfdestmargin=3pt");
    let eqtb = it.expander().eqtb();
    assert_eq!(eqtb.dimen_par(DimenPar::PdfLinkMargin), 2 * 65_536);
    assert_eq!(eqtb.dimen_par(DimenPar::PdfDestMargin), 3 * 65_536);
}

#[test]
fn pdf_font_expansion_and_no_ligatures_are_recorded() {
    let it = run(
        "\\pdffontexpand\\nullfont 105 23 10 autoexpand \
         \\pdfnoligatures\\nullfont \
         \\message{[ok]}",
    );
    assert!(it.transcript().contains("[ok]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    let expand = pdf.font_expansion.get(&0).expect("font 0 expansion");
    assert_eq!(expand.stretch, 100);
    assert_eq!(expand.shrink, 20);
    assert_eq!(expand.step, 10);
    assert!(expand.auto);
    assert_eq!(pdf.no_ligatures.get(&0), Some(&true));
}

#[test]
fn pdf_font_expansion_rejects_zero_step() {
    let it = run("\\pdffontexpand\\nullfont 100 50 0");
    assert!(it.diagnostics().iter().any(|d| matches!(
        &d.kind,
        DiagnosticKind::PdfBackend {
            primitive: "pdffontexpand",
            ..
        }
    )));
    assert!(it.expander().eqtb().pdf().font_expansion.is_empty());
}

#[test]
fn pdf_catalog_and_info_accumulate_expanded_tokens() {
    let it = run(
        "\\def\\v{42}\
         \\pdfcatalog{/PageMode /UseNone}\
         \\pdfinfo{/Title (T) /Trapped /False}\
         \\message{[ok]}",
    );
    assert!(it.transcript().contains("[ok]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    assert!(
        String::from_utf8_lossy(&pdf.catalog).contains("UseNone"),
        "catalog: {:?}",
        String::from_utf8_lossy(&pdf.catalog)
    );
    assert!(
        String::from_utf8_lossy(&pdf.info).contains("Trapped"),
        "info: {:?}",
        String::from_utf8_lossy(&pdf.info)
    );
}

#[test]
fn pdf_save_restore_matrix_literal_and_colorstack_build_whatsits() {
    let it = run(
        "\\setbox0=\\hbox{\
           \\pdfsave\\pdfsetmatrix{2 0 0 2}\
           \\pdfliteral{1 0 0 rg}\
           \\pdfcolorstack 0 push {0 1 0 rg}\
           \\pdfcolorstack 0 pop\
           \\pdfrestore\
         }\
         \\showboxdepth=5 \\showboxbreadth=99 \\showbox0\
         \\message{[\\the\\wd0]}",
    );
    assert!(it.transcript().contains("[0.0pt]"), "{}", it.transcript());
    assert!(
        !it.transcript().contains("pdfTeX error"),
        "{}",
        it.transcript()
    );
    for expected in [
        r"\pdfsave",
        r"\pdfsetmatrix{2 0 0 2}",
        r"\pdfliteral{1 0 0 rg}",
        r"\pdfcolorstack 0 push {0 1 0 rg}",
        r"\pdfcolorstack 0 pop",
        r"\pdfrestore",
    ] {
        assert!(
            it.transcript().contains(expected),
            "missing {expected:?}: {}",
            it.transcript()
        );
    }
}

use std::collections::HashMap;

use prelum_box::Node;
use prelum_expand::FileSource;

struct Files(HashMap<String, Vec<u8>>);

impl FileSource for Files {
    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).cloned()
    }
}

fn run_with_files(src: &str, files: &[(&str, Vec<u8>)]) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::PdfTeX, CatcodeTable::plain());
    it.set_file_source(Box::new(Files(
        files
            .iter()
            .map(|(name, bytes)| ((*name).to_string(), bytes.clone()))
            .collect(),
    )));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

fn find_specials(nodes: &[Node], out: &mut Vec<Vec<u8>>) {
    for node in nodes {
        match node {
            Node::Special(special) => out.push(special.text.clone()),
            Node::HList(block) => find_specials(&block.list, out),
            Node::VList(block) => find_specials(&block.list, out),
            Node::Ins(ins) => find_specials(&ins.list, out),
            Node::Adjust(list) => find_specials(list, out),
            Node::Discretionary(disc) => {
                find_specials(&disc.pre, out);
                find_specials(&disc.post, out);
                find_specials(&disc.replace, out);
            }
            _ => {}
        }
    }
}

fn png_2x3() -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.extend_from_slice(&[0, 0, 0, 13]);
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&[0, 0, 0, 2, 0, 0, 0, 3, 8, 2, 0, 0, 0]);
    data.extend_from_slice(&[0, 0, 0, 0]);
    data
}

#[test]
fn pdfobj_file_and_stream_keep_newline_rules_and_binary_data() {
    let binary: Vec<u8> = (0..=255u8).cycle().take(512).collect();
    let it = run_with_files(
        "\\pdfobj file{empty.bin}\
         \\pdfobj file{noeol.bin}\
         \\pdfobj file{eol.bin}\
         \\pdfobj stream file{data.bin}\
         \\message{[\\the\\pdflastobj]}",
        &[
            ("empty.bin", Vec::new()),
            ("noeol.bin", b"NOEOL-MARKER".to_vec()),
            ("eol.bin", b"WITHEOL-MARKER\n".to_vec()),
            ("data.bin", binary.clone()),
        ],
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("[4]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    assert_eq!(pdf.objects.get(&1).map(Vec::as_slice), Some(&b""[..]));
    assert_eq!(
        pdf.objects.get(&2).map(Vec::as_slice),
        Some(&b"NOEOL-MARKER\n"[..])
    );
    assert_eq!(
        pdf.objects.get(&3).map(Vec::as_slice),
        Some(&b"WITHEOL-MARKER\n"[..])
    );
    assert_eq!(pdf.objects.get(&4).map(Vec::as_slice), Some(binary.as_slice()));
    assert!(pdf.stream_objects.contains_key(&4));
}

#[test]
fn pdfximage_reads_the_file_scales_and_emits_a_placed_special_box() {
    let png = png_2x3();
    let it = run_with_files(
        "\\pdfximage width 10pt height 20pt depth 5pt {tiny.png}\
         \\shipout\\hbox{\\pdfrefximage\\pdflastximage}",
        &[("tiny.png", png.clone())],
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let pdf = it.expander().eqtb().pdf();
    let ximage = pdf.ximages.get(&1).expect("the image was recorded");
    assert_eq!(ximage.data, png);
    assert_eq!(ximage.mime, "image/png");
    assert_eq!(ximage.width, 10 * 65_536);
    assert_eq!(ximage.height, 20 * 65_536);
    assert_eq!(ximage.depth, 5 * 65_536);
    assert_eq!(ximage.page, 1);
    assert_eq!(ximage.colordepth, 8);
    let mut specials = Vec::new();
    for page in it.pages() {
        find_specials(std::slice::from_ref(page), &mut specials);
    }
    assert_eq!(specials.len(), 1);
    assert!(specials[0].starts_with(b"\0prelum-image\0"));
    assert!(specials[0].windows(png.len()).any(|window| window == png));
}

#[test]
fn pdfximage_reads_the_pdf_page_number_and_media_box() {
    let pdf_bytes = b"%PDF-1.4\n2 0 obj\n<< /Type /Pages /Count 3 >>\nendobj\n\
                      3 0 obj\n<< /Type /Page /MediaBox [0 0 100 50] >>\nendobj\n"
        .to_vec();
    let it = run_with_files(
        "\\pdfximage page 2 {doc.pdf}\
         \\message{[\\the\\pdflastximagepages][\\the\\pdflastximagecolordepth]}",
        &[("doc.pdf", pdf_bytes)],
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("[3][0]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    let ximage = pdf.ximages.get(&1).expect("the image was recorded");
    assert_eq!(ximage.page, 2);
    assert_eq!(ximage.pages, 3);
    assert_eq!(ximage.mime, "application/pdf");
    let expected = (100.0_f64 * 65_536.0 * 7227.0 / 7200.0).round() as i32;
    assert_eq!(ximage.width, expected);
}

#[test]
fn pdf_backend_date_and_trailer_values_are_stored() {
    let it = run(
        "\\pdfinfoomitdate=1 \\pdfsuppressptexinfo=-1 \\pdftrailerid{tag}\
         \\message{[\\the\\pdfinfoomitdate]}",
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert!(it.transcript().contains("[1]"), "{}", it.transcript());
    let eqtb = it.expander().eqtb();
    assert_eq!(
        eqtb.int_par(IntPar::PdfInfoOmitDate),
        1
    );
    assert_eq!(eqtb.int_par(IntPar::PdfSuppressPtexInfo), -1);
    assert_eq!(eqtb.pdf().trailer_id, b"tag");
}


#[test]
fn pdf_map_commands_record_file_and_line_entries() {
    let it = run_with_files(
        "\\pdfoutput=1 \\pdfmapfile{fonts.map}\
         \\pdfmapline{+ecrm1000 SFRM1000 <8r.enc <sfrm1000.pfb} \\message{[ok]}",
        &[("fonts.map", b"cmr10 CMR10 <cmr10.pfb\n% comment\n".to_vec())],
    );
    assert!(it.transcript().contains("[ok]"), "{}", it.transcript());
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    let lines = it.pdf_map_lines();
    assert!(
        lines.iter().any(|line| line.contains("cmr10 CMR10")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("ecrm1000 SFRM1000")),
        "{lines:?}"
    );
}

#[test]
fn pdf_escape_converters_match_pdftex() {
    let it = run(
        "\\edef\\a{\\pdfescapestring{a(b)c}}\
         \\edef\\b{\\pdfescapename{a b/}}\
         \\edef\\c{\\pdfescapehex{AB}}\
         \\edef\\e{\\pdfescapehex{\\pdfunescapehex{41 42zzf}}}\
         \\edef\\f{\\pdfescapestring{\\pdfunescapehex{0109}}}\
         \\message{[\\a][\\b][\\c][\\e][\\f]}",
    );
    assert!(
        it.transcript()
            .contains("[a\\(b\\)c][a#20b#2F][4142][4142F0][\\001\\011]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn pdf_extension_directives_record_names_trailer_and_glyph_maps() {
    let it = run(
        "\\pdfnames{/A 1 /B 2}\
         \\pdftrailer{/ID [<00><00>]}\
         \\pdfglyphtounicode{0003}{0020}\
         \\pdfspacefont{/SpaceFont}\
         \\message{[ok]}",
    );
    assert!(it.transcript().contains("[ok]"), "{}", it.transcript());
    let pdf = it.expander().eqtb().pdf();
    assert_eq!(pdf.names, b"/A 1 /B 2");
    assert_eq!(pdf.trailer, b"/ID [<00><00>]");
    assert_eq!(
        pdf.glyph_to_unicode,
        vec![(b"0003".to_vec(), b"0020".to_vec())]
    );
    assert_eq!(pdf.space_font_name, b"/SpaceFont");
}

#[test]
fn pdf_extension_markers_build_whatsits_and_show_them() {
    let it = run(
        "\\setbox0=\\hbox{\\pdfinterwordspaceon\\pdfinterwordspaceoff\
         \\pdffakespace\\pdfrunninglinkoff\\pdfrunninglinkon\
         \\pdfsnaprefpoint\\pdfsnapycomp 1200\\pdfendthread}\
         \\showboxdepth=5 \\showboxbreadth=99 \\showbox0\\message{END}",
    );
    let shown = it.transcript();
    for name in [
        "pdfinterwordspaceon",
        "pdfinterwordspaceoff",
        "pdffakespace",
        "pdfrunninglinkoff",
        "pdfrunninglinkon",
        "pdfsnaprefpoint",
        "pdfsnapycomp 1000",
        "pdfendthread",
    ] {
        assert!(shown.contains(name), "{name} missing in {shown}");
    }
}

#[test]
fn pdf_insertht_reports_the_insertion_class_height() {
    let it = run(
        "\\vsize=200pt\\message{A[\\pdfinsertht10]}\
         \\insert10{\\vbox{\\hrule height 10pt width 1pt}}\
         \\message{B[\\pdfinsertht10]}",
    );
    let text = it.transcript();
    assert!(text.contains("A[0pt]"), "{text}");
    assert!(text.contains("B[10.0pt]"), "{text}");
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

//! PDF-output primitives: parsing, state, and expansion.

use prelum_expand::eqtb::DimenPar;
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
           \\pdfrestore\
         }\
         \\message{[\\the\\wd0]}",
    );
    assert!(it.transcript().contains("[0.0pt]"), "{}", it.transcript());
    assert!(
        !it.transcript().contains("pdfTeX error"),
        "{}",
        it.transcript()
    );
}

//! pdfTeX's configuration parameters and TeX's `true` units.

use prelum_expand::eqtb::{DimenPar, IntPar};
use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable, Personality};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::PdfTeX, CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn pdftexconfig_dimensions_use_true_units() {
    let it = run("\\pdfpagewidth=210 true mm \\pdfpageheight=297 true mm \\message{[\\the\\pdfpagewidth][\\the\\pdfpageheight]}");
    assert!(it.transcript().contains("[597.50787pt][845.04684pt]"), "{}", it.transcript());
}

#[test]
fn pdftex_configuration_defaults_match_pdftex() {
    let it = Interpreter::with_personality(Personality::PdfTeX, CatcodeTable::initex());
    let eqtb = it.expander().eqtb();
    assert_eq!(eqtb.int_par(IntPar::PdfCompressLevel), 9);
    assert_eq!(eqtb.int_par(IntPar::PdfObjCompressLevel), 0);
    assert_eq!(eqtb.int_par(IntPar::PdfDecimalDigits), 3);
    assert_eq!(eqtb.int_par(IntPar::PdfImageResolution), 72);
    assert_eq!(eqtb.int_par(IntPar::PdfPkResolution), 0);
    assert_eq!(eqtb.int_par(IntPar::PdfMajorVersion), 1);
    assert_eq!(eqtb.int_par(IntPar::PdfMinorVersion), 4);
    assert_eq!(eqtb.dimen_par(DimenPar::PdfHOrigin), 4_736_286);
    assert_eq!(eqtb.dimen_par(DimenPar::PdfVOrigin), 4_736_286);
}

#[test]
fn pdftex_configuration_parameters_assign_and_restore() {
    let it = run("{\\pdfminorversion=7 \\pdfcompresslevel=0 \\pdfobjcompresslevel=2 \\pdfpkresolution=600 \\pdfhorigin=1truein} \\message{[\\the\\pdfminorversion][\\the\\pdfcompresslevel][\\the\\pdfobjcompresslevel][\\the\\pdfpkresolution][\\the\\pdfhorigin]}");
    assert_eq!(it.expander().eqtb().int_par(IntPar::PdfMinorVersion), 4);
    assert!(it.transcript().contains("[4][9][0][0][72.26999pt]"), "{}", it.transcript());
}

#[test]
fn true_units_compensate_for_magnification() {
    let it = run("\\mag=2000 \\dimen0=1truein \\dimen1=0.5in \\ifdim\\dimen0=\\dimen1 \\message{EQUAL}\\else \\message{UNEQUAL}\\fi");
    assert!(it.transcript().contains("EQUAL"), "{}", it.transcript());
    assert_eq!(it.expander().eqtb().dimen(0), 2_368_143);
}

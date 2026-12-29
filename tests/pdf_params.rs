//! pdfTeX's configuration parameters and TeX's `true` units.

use prelum_expand::eqtb::{DimenPar, IntPar, ToksPar};
use prelum_expand::{DiagnosticKind, Interpreter};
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
fn pdf_backend_parameter_defaults_match_pdftex() {
    let it = Interpreter::with_personality(Personality::PdfTeX, CatcodeTable::initex());
    let eqtb = it.expander().eqtb();
    for (par, want) in [
        (IntPar::PdfGamma, 1000),
        (IntPar::PdfImageGamma, 2200),
        (IntPar::PdfImageHicolor, 1),
        (IntPar::PdfImageApplyGamma, 0),
        (IntPar::PdfDraftMode, 0),
        (IntPar::PdfMoveChars, 0),
        (IntPar::PdfUniqueResName, 0),
        (IntPar::PdfOptionAlwaysUsePdfPageBox, 0),
        (IntPar::PdfForcePageBox, 0),
        (IntPar::PdfPageBox, 0),
        (IntPar::PdfInclusionErrorLevel, 0),
        (IntPar::PdfOmitCharSet, 0),
        (IntPar::PdfOmitInfoDict, 0),
        (IntPar::PdfOmitProcSet, 0),
        (IntPar::PdfGenToUnicode, 0),
        (IntPar::PdfInclusionCopyFont, 0),
        (IntPar::PdfPtexUseUnderscore, 0),
    ] {
        assert_eq!(eqtb.int_par(par), want, "{:?}", par.name());
    }
    assert_eq!(eqtb.dimen_par(DimenPar::PdfPxDim), 65_782);
    assert_eq!(eqtb.dimen_par(DimenPar::PdfThreadMargin), 0);
    for par in [
        DimenPar::PdfIgnoredDimen,
        DimenPar::PdfFirstLineHeight,
        DimenPar::PdfLastLineDepth,
        DimenPar::PdfEachLineHeight,
        DimenPar::PdfEachLineDepth,
    ] {
        assert_eq!(eqtb.dimen_par(par), -65_536_000, "{:?}", par.name());
    }
}

#[test]
fn pdf_backend_options_assign_restore_and_alias_pdfoptionpdfminorversion() {
    let it = run(
        "{\\pdfdraftmode=1 \\pdfoptionpdfminorversion=7 \\pdfpagebox=1 \
         \\pdfgamma=1200 \\pdfsuppresswarningdupdest=1 \
         \\pdfpxdimen=2pt \\pdfpkmode={ljfour}} \
         \\message{[\\the\\pdfdraftmode][\\the\\pdfoptionpdfminorversion]\
         [\\the\\pdfpagebox][\\the\\pdfgamma][\\the\\pdfsuppresswarningdupdest]\
         [\\the\\pdfpxdimen]}",
    );
    let eqtb = it.expander().eqtb();
    assert_eq!(eqtb.int_par(IntPar::PdfDraftMode), 0);
    assert_eq!(eqtb.int_par(IntPar::PdfMinorVersion), 4);
    assert_eq!(eqtb.int_par(IntPar::PdfPageBox), 0);
    assert_eq!(eqtb.int_par(IntPar::PdfGamma), 1000);
    assert_eq!(eqtb.int_par(IntPar::PdfSuppressWarningDupDest), 0);
    assert_eq!(eqtb.dimen_par(DimenPar::PdfPxDim), 65_782);
    assert!(eqtb.toks_par(ToksPar::PdfPkMode).is_empty());
    assert!(
        it.transcript()
            .contains("[0][4][0][1000][0][1.00375pt]"),
        "{}",
        it.transcript()
    );
}

#[test]
fn true_units_compensate_for_magnification() {
    let it = run("\\mag=2000 \\dimen0=1truein \\dimen1=0.5in \\ifdim\\dimen0=\\dimen1 \\message{EQUAL}\\else \\message{UNEQUAL}\\fi");
    assert!(it.transcript().contains("EQUAL"), "{}", it.transcript());
    assert_eq!(it.expander().eqtb().dimen(0), 2_368_143);
}

#[test]
fn prepare_mag_freezes_and_reverts_later_changes() {
    let it = run(
        "\\mag=2000 \\dimen0=1truein \\mag=1999 \\dimen1=1truein \
         \\message{[\\the\\mag][\\the\\dimen0][\\the\\dimen1]}",
    );
    assert!(
        it.transcript()
            .contains("[2000][36.135pt][36.135pt]"),
        "{}",
        it.transcript()
    );
    assert!(
        it.diagnostics().iter().any(|d| matches!(
            d.kind,
            DiagnosticKind::IncompatibleMagnification {
                value: 1999,
                retained: 2000
            }
        )),
        "{:?}",
        it.diagnostics()
    );

    let it = run("\\mag=0 \\dimen0=1truein \\message{[\\the\\mag]}");
    assert!(it.transcript().contains("[1000]"), "{}", it.transcript());
    assert!(it
        .diagnostics()
        .iter()
        .any(|d| matches!(d.kind, DiagnosticKind::IllegalMagnification)));
}

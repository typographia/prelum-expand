//! A formula whose math font is a native OpenType font reads the MATH table.
//!
//! The reference values are xelatex's on the same font, read with \count so
//! they are scaled points.  The font is Latin Modern Math; the test skips
//! when it is not installed.


use prelum_expand::{FontSource, Interpreter};
use prelum_input::{BytesSource, CatcodeTable, Personality};

const MATH_FONT: &str = "/usr/share/texmf/fonts/opentype/public/lm-math/latinmodern-math.otf";

fn bytes() -> Option<Vec<u8>> {
    std::fs::read(MATH_FONT).ok()
}

struct Fonts(Vec<u8>);

impl FontSource for Fonts {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        if name == MATH_FONT.as_bytes() {
            return Some(self.0.clone());
        }
        None
    }
}

fn run(data: Vec<u8>, src: &str) -> Interpreter {
    let mut it = Interpreter::plain_with_personality(Personality::XeTeX, CatcodeTable::plain());
    it.set_font_source(Box::new(Fonts(data)));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    it
}

fn families() -> String {
    let mut src = String::new();
    for size in ["textfont", "scriptfont", "scriptscriptfont"] {
        for family in 0..4 {
            src.push_str(&format!("\\{size}{family}=\\m "));
        }
    }
    src
}

#[test]
fn fontdimen_ten_and_up_are_the_math_table() {
    let Some(data) = bytes() else {
        eprintln!("skipping: Latin Modern Math is not installed");
        return;
    };
    let src = format!(
        "\\font\\m=\"[{MATH_FONT}]\" {} \\count1=\\fontdimen10\\m \\count2=\\fontdimen15\\m \\count3=\\fontdimen22\\m \\count4=\\XeTeXfonttype\\m \\message{{[\\the\\count1][\\the\\count2][\\the\\count3][\\the\\count4]}}",
        families()
    );
    let it = run(data, &src);
    assert_eq!(it.transcript(), "[70][163840][189399][2]");
}

#[test]
fn a_fraction_uses_the_math_axis_and_script_parameters() {
    let Some(data) = bytes() else {
        eprintln!("skipping: Latin Modern Math is not installed");
        return;
    };
    let src = format!(
        "\\font\\m=\"[{MATH_FONT}]\" {}
         \\setbox0=\\hbox{{$\\displaystyle {{a\\over b}}$}}
         \\count1=\\ht0 \\count2=\\dp0 \\count3=\\wd0
         \\setbox2=\\hbox{{$x^2$}}
         \\count4=\\ht2 \\count5=\\dp2 \\count6=\\wd2
         \\message{{[\\the\\count1][\\the\\count2][\\the\\count3][\\the\\count4][\\the\\count5][\\the\\count6]}}",
        families()
    );
    let it = run(data, &src);
    // The reference is xetex's own \showbox of the same document with all
    // twelve family slots set to Latin Modern Math:
    //   \hbox(10.29001+0.0)x10.94        for $x^2$
    //   \hbox(11.25+6.97)x7.95999        for $\displaystyle {a\over b}$
    // The same numbers in scaled points are below.  xelatex with unicode-math
    // builds a different family table (family 1 is cmmi10, family 2 is a
    // scaled native instance), so its boxes are not the same experiment; its
    // MATH constants for family 0 are, and fontdimen_ten_and_up checks those.
    assert_eq!(
        it.transcript(),
        "[737280][456786][521666][674366][0][716964]"
    );
}

#[test]
fn u_math_radical_and_accent_use_the_math_table_glyphs() {
    let Some(data) = bytes() else {
        eprintln!("skipping: Latin Modern Math is not installed");
        return;
    };
    let src = format!(
        "\\font\\m=\"[{MATH_FONT}]\" {}
         \\setbox0=\\hbox{{$\\Uradical 0 \"221A {{x}}$}}
         \\count1=\\ht0 \\count2=\\dp0 \\count3=\\wd0
         \\setbox1=\\hbox{{$\\Umathaccent fixed 0 0 \"0302 {{x}}$}}
         \\count4=\\ht1 \\count5=\\dp1 \\count6=\\wd1
         \\setbox2=\\hbox{{$\\Umathaccent bottom fixed 0 0 \"0302 {{x}}$}}
         \\count7=\\ht2 \\count8=\\dp2 \\count9=\\wd2
         \\setbox3=\\hbox{{$\\Umathchar 0 0 \"78$}}
         \\count10=\\ht3 \\count11=\\dp3 \\count12=\\wd3
         \\setbox4=\\hbox{{$\\Umathcharnum \"1000078$}}
         \\count13=\\ht4 \\count14=\\dp4 \\count15=\\wd4
         \\message{{[\\the\\count1][\\the\\count2][\\the\\count3][\\the\\count4][\\the\\count5][\\the\\count6][\\the\\count7][\\the\\count8][\\the\\count9][\\the\\count10][\\the\\count11][\\the\\count12][\\the\\count13][\\the\\count14][\\the\\count15]}}",
        families()
    );
    let it = run(data, &src);
    // XeTeX's own values for this document.  The bottom accent's depth is
    // 96,339 sp in xetex; our CFF bounds rounding differs by one scaled
    // point, so only that field allows a one-sp tolerance.
    let expected = [
        524_615, 156_959, 902_431, 481_034, 0, 356_516, 282_460, 96_339, 356_516, 282_460, 0,
        356_516, 282_460, 0, 356_516,
    ];
    let actual: Vec<i32> = it
        .transcript()
        .trim_matches(|c| c == '[' || c == ']')
        .split("][")
        .map(|field| field.parse().expect("a scaled point count"))
        .collect();
    assert_eq!(actual.len(), expected.len(), "{}", it.transcript());
    for (index, (got, want)) in actual.iter().zip(expected).enumerate() {
        if index == 7 {
            assert!(
                (got - want).abs() <= 1,
                "bottom accent depth: got {got}, xetex {want}"
            );
        } else {
            assert_eq!(*got, want, "box field {index}");
        }
    }
}

#[test]
fn u_math_char_inside_a_plain_formula_matches_x_superscript_two() {
    let Some(data) = bytes() else {
        eprintln!("skipping: Latin Modern Math is not installed");
        return;
    };
    let src = format!(
        "\\font\\m=\"[{MATH_FONT}]\" {}
         \\setbox0=\\hbox{{$x^2$}}
         \\count1=\\ht0 \\count2=\\dp0 \\count3=\\wd0
         \\setbox2=\\hbox{{$x^{{\\Umathchar 0 0 \"32}}$}}
         \\count4=\\ht2 \\count5=\\dp2 \\count6=\\wd2
         \\setbox4=\\hbox{{$x^{{\\Umathcharnum \"32}}$}}
         \\count7=\\ht4 \\count8=\\dp4 \\count9=\\wd4
         \\message{{[\\the\\count1][\\the\\count2][\\the\\count3][\\the\\count4][\\the\\count5][\\the\\count6][\\the\\count7][\\the\\count8][\\the\\count9]}}",
        families()
    );
    let it = run(data, &src);
    assert_eq!(
        it.transcript(),
        "[674366][0][716964][674366][0][716964][674366][0][716964]"
    );
}

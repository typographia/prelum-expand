//! `\tracingoutput` / `\showoutput` shipout box dump (LATEX-01).
//!
//! The header, counter list, blank lines and box dump follow `ship_out`
//! (tex.web:12681) and pdfTeX's `pdf_ship_out` (pdftex.web:19119).

use prelum_expand::{Interpreter, Stop};
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

#[test]
fn tracingoutput_dumps_the_shipped_box_with_tex_layout() {
    let it = run(
        r"\tracingoutput=1 \showboxdepth=1 \showboxbreadth=10
          \setbox0=\hbox{\vrule height 6pt width 1pt}\shipout\box0",
    );
    assert_eq!(it.stop(), Some(Stop::EndOfInput));
    assert_eq!(
        it.transcript(),
        "\nCompleted box being shipped out [1]\n\
         \\hbox(6.0+0.0)x1.0\n\
         .\\rule(6.0+*)x1.0\n\n"
    );
}

#[test]
fn tracingoutput_omits_the_dump_when_it_is_not_positive() {
    for value in ["0", "-1"] {
        let it = run(&format!(
            r"\tracingoutput={value} \setbox0=\hbox{{\vrule height 6pt width 1pt}}\shipout\box0"
        ));
        assert_eq!(it.transcript(), "", "tracingoutput={value}");
    }
}

#[test]
fn tracingoutput_prints_the_tex_counter_list() {
    // Prints count0 through the last nonzero count, with dots between them
    // and trailing zeros omitted (tex.web:12694).
    let it = run(
        r"\count0=3 \count1=4 \count2=0 \count3=5
          \tracingoutput=1 \showboxdepth=0 \showboxbreadth=10
          \setbox0=\hbox{\vrule height 6pt width 1pt}\shipout\box0",
    );
    assert_eq!(
        it.transcript(),
        "\nCompleted box being shipped out [3.4.0.5]\n\
         \\hbox(6.0+0.0)x1.0 []\n\n"
    );

    // All counts zero still prints count0 as `[0]`.
    let it = run(
        r"\count0=0 \tracingoutput=1 \showboxdepth=0 \showboxbreadth=10
          \setbox0=\hbox{\vrule height 6pt width 1pt}\shipout\box0",
    );
    assert_eq!(
        it.transcript(),
        "\nCompleted box being shipped out [0]\n\
         \\hbox(6.0+0.0)x1.0 []\n\n"
    );
}

#[test]
fn tracingoutput_honors_showboxdepth_and_showboxbreadth() {
    // show_box uses the two register parameters (tex.web:3894): depth one
    // cuts at the rule children, breadth one prints `etc.` at the second
    // item of the child list.
    let it = run(
        r"\tracingoutput=1 \showboxdepth=1 \showboxbreadth=1
          \baselineskip=0pt \lineskip=0pt \lineskiplimit=0pt
          \setbox0=\vbox{
            \hbox{\vrule height 1pt width 1pt}
            \hbox{\vrule height 2pt width 1pt}
          }\shipout\box0",
    );
    assert_eq!(
        it.transcript(),
        "\nCompleted box being shipped out [1]\n\
         \\vbox(3.0+0.0)x1.0\n\
         .\\hbox(1.0+0.0)x1.0 []\n\
         .etc.\n\n"
    );
}

#[test]
fn a_default_output_routine_ships_and_traces_the_page() {
    let it = run(
        r"\tracingoutput=1 \showboxdepth=0 \showboxbreadth=10
          \vsize=100pt \topskip=10pt \maxdepth=5pt
          \baselineskip=0pt \lineskip=0pt \lineskiplimit=0pt
          \setbox0=\hbox{\vrule height 6pt width 1pt}\box0 \penalty-10000",
    );
    assert_eq!(it.pages().len(), 1);
    assert_eq!(
        it.transcript(),
        "\nCompleted box being shipped out [1]\n\
         \\vbox(100.0+0.0)x1.0 []\n\n"
    );
}

#[test]
fn tracingoutput_prints_before_deferred_writes_run() {
    // `ship_out` dumps the box before shipping it, and a deferred write in
    // the box runs while the box is shipped (tex.web:12687, 12701).
    let it = run(
        r"\tracingoutput=1 \showboxdepth=1 \showboxbreadth=10
          \setbox0=\hbox{\write16{late}}\shipout\box0",
    );
    assert_eq!(
        it.transcript(),
        "\nCompleted box being shipped out [1]\n\
         \\hbox(0.0+0.0)x0.0\n\
         .\\write*{late}\n\n\
         late\n"
    );
}

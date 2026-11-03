//! \special: a whatsit for the output driver.
//!
//! Test names follow the obligations in spec/special.allium.  Where the bytes
//! land in the DVI is tested in crates/prelum-dvi/tests.

use prelum_expand::Interpreter;
use prelum_input::{BytesSource, CatcodeTable};

fn run(src: &str) -> Interpreter {
    let mut it = Interpreter::plain(CatcodeTable::plain());
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    it
}

/// A \showbox with the nesting depth opened.
fn shown(src: &str) -> String {
    let it = run(&format!("\\showboxdepth=3 \\showboxbreadth=9 {src}"));
    it.transcript().to_string()
}

#[test]
fn rule_success_a_special_is_a_whatsit() {
    // It takes no room, and the box prints the bytes it carries.
    let line = shown(r"\setbox0=\hbox{\special{hello}}\showbox0");
    assert!(line.contains("\\hbox(0.0+0.0)x0.0"), "{line}");
    assert!(line.contains("\\special{hello}"), "{line}");
}

#[test]
fn rule_success_a_special_joins_its_line() {
    // The whatsit is inside the paragraph's line box, not beside it.
    let line = shown(
        r"\hsize=100pt\setbox0=\vbox{\noindent\vrule height 2pt width 3pt\special{hi}\par}\showbox0",
    );
    let hbox = line.find("\\hbox(2.0+0.0)x100.0").expect("the line box");
    let special = line.find("\\special{hi}").expect("the whatsit");
    assert!(hbox < special, "{line}");
    assert!(line[special..].starts_with("\\special{hi}\n"), "{line}");
}

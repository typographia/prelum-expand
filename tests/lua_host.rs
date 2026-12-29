//! LuaTeX attributes and the host seam around `\directlua`.

use std::cell::RefCell;
use std::rc::Rc;

use prelum_expand::eqtb::{ATTRIBUTE_BASE, UNUSED_ATTRIBUTE};
use prelum_expand::{
    Interpreter, LuaHostChanges, LuaHostSnapshot, LuaMacroBody, LuaOutput, LuaSource, Meaning,
};
use prelum_input::{BytesSource, CatcodeTable, Personality};

#[derive(Default)]
struct Seen {
    snapshot: Option<LuaHostSnapshot>,
    changes: LuaHostChanges,
}

struct HostStub {
    seen: Rc<RefCell<Seen>>,
}

impl LuaSource for HostStub {
    fn prime_host(&self, snapshot: LuaHostSnapshot) {
        self.seen.borrow_mut().snapshot = Some(snapshot);
    }

    fn take_host_changes(&self) -> LuaHostChanges {
        std::mem::take(&mut self.seen.borrow_mut().changes)
    }

    fn run(&self, _code: &[u8]) -> Result<LuaOutput, String> {
        Ok(LuaOutput::default())
    }
}

fn run_host(src: &str, changes: LuaHostChanges) -> (Interpreter, Rc<RefCell<Seen>>) {
    let seen = Rc::new(RefCell::new(Seen {
        snapshot: None,
        changes,
    }));
    let mut it = Interpreter::plain_with_personality(Personality::LuaTeX, CatcodeTable::plain());
    it.set_lua_source(Box::new(HostStub {
        seen: Rc::clone(&seen),
    }));
    it.push_source(Box::new(BytesSource::new("test", src.as_bytes().to_vec())));
    it.run();
    (it, seen)
}

#[test]
fn attribute_primitives_assign_and_print() {
    let (it, _seen) = run_host(
        "\\attributedef\\attributezero=0 \\attributezero=5 \\advance\\attributezero by 2 \\message{[\\the\\attributezero]}",
        LuaHostChanges::default(),
    );
    assert_eq!(it.expander().eqtb().count(ATTRIBUTE_BASE), 7);
    assert!(it.transcript().contains("[7]"), "{}", it.transcript());
}

#[test]
fn attributes_start_unset() {
    let it = Interpreter::with_personality(Personality::LuaTeX, CatcodeTable::initex());
    assert_eq!(
        it.expander().eqtb().count(ATTRIBUTE_BASE),
        UNUSED_ATTRIBUTE
    );
}

#[test]
fn directlua_host_snapshot_carries_registers_and_names() {
    let (_it, seen) = run_host(
        "\\count5=42 \\attributedef\\attributezero=0 \\attributezero=5 \\def\\foo{bar}\\directlua{x}",
        LuaHostChanges::default(),
    );
    let snapshot = seen.borrow().snapshot.clone().expect("prime_host ran");
    assert!(snapshot.counts.contains(&(5, 42)));
    assert!(snapshot.attributes.contains(&(0, 5)));
    let foo = snapshot
        .tokens
        .iter()
        .find(|(name, _)| name.as_ref() == b"foo")
        .expect("defined macro is in the snapshot");
    assert!(matches!(foo.1, Meaning::Macro(_)));
    assert!(snapshot
        .tokens
        .iter()
        .any(|(name, _)| name.as_ref() == b"foo"));
}

#[test]
fn directlua_host_changes_are_applied_after_the_chunk() {
    let changes = LuaHostChanges {
        counts: vec![(5, 99, true)],
        attributes: vec![(1, -3, true)],
        dimens: vec![(2, 1234, true)],
        tokens: vec![("luaalias".to_string(), Meaning::Char('Z'), true)],
        ..LuaHostChanges::default()
    };
    let (it, _seen) = run_host("\\directlua{x}\\message{\\the\\count5}", changes);
    assert_eq!(it.expander().eqtb().count(5), 99);
    assert_eq!(
        it.expander().eqtb().count(ATTRIBUTE_BASE + 1),
        -3
    );
    assert_eq!(it.expander().eqtb().dimen(2), 1234);
    let cs = it
        .interner()
        .names()
        .find(|(_, name, _)| *name == b"luaalias")
        .map(|(cs, _, _)| cs)
        .expect("luaalias was interned");
    assert_eq!(it.expander().eqtb().get(cs), Meaning::Char('Z'));
    assert!(it.transcript().contains("99"), "{}", it.transcript());
}

#[test]
fn lastnamedcs_is_set_by_ifcsname() {
    let (it, _seen) = run_host(
        "\\def\\known{x}\\ifcsname known\\endcsname\\message{\\expandafter\\ifx\\lastnamedcs\\known T\\else F\\fi}\\fi",
        LuaHostChanges::default(),
    );
    assert!(it.transcript().contains("T"), "{}", it.transcript());
}

#[test]
fn pdfvariable_expands_a_backend_name() {
    let (it, _seen) = run_host(
        "\\edef\\x{\\pdfvariable gentounicode}\\message{\\meaning\\x}",
        LuaHostChanges::default(),
    );
    assert!(it.transcript().contains('0'), "{}", it.transcript());
}

#[test]
fn glet_is_a_global_let() {
    let (it, _seen) = run_host(
        "\\def\\a{A}\\def\\b{B}{\\let\\a\\relax \\glet\\b\\relax}\\message{\\ifx\\a\\relax L\\else NL\\fi\\ifx\\b\\relax G\\else NG\\fi}",
        LuaHostChanges::default(),
    );
    assert!(it.transcript().contains("NLG"), "{}", it.transcript());
}

#[test]
fn luatex_image_primitives_alias_pdftex_names() {
    let (it, _seen) = run_host(
        "\\let\\pdfximage\\saveimageresource \\let\\pdfrefximage\\useimageresource \\let\\pdflastximage\\lastsavedimageresourceindex \\pdfximage width 10pt height 10pt {x.png} \\hbox{\\pdfrefximage\\pdflastximage}\\message{[\\the\\pdflastximage]}",
        LuaHostChanges::default(),
    );
    assert!(it.transcript().contains("[1]"), "{}", it.transcript());
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn pdfvariable_reads_and_assigns_compresslevel_and_minorversion() {
    let (it, _seen) = run_host(
        "\\edef\\pc{\\pdfvariable compresslevel}\\edef\\pv{\\pdfvariable minorversion}\\message{[\\the\\pc][\\the\\pv]}\\pc=0 \\pv=7 \\message{[\\the\\pc][\\the\\pv]}",
        LuaHostChanges::default(),
    );
    assert!(it.transcript().contains("[9][4]"), "{}", it.transcript());
    assert!(it.transcript().contains("[0][7]"), "{}", it.transcript());
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
}

#[test]
fn pdfvariable_handles_majorversion_objcompresslevel_and_linkmargin() {
    let (it, _seen) = run_host(
        "\\edef\\a{\\pdfvariable majorversion}\\edef\\o{\\pdfvariable objcompresslevel}\\edef\\l{\\pdfvariable linkmargin}\\message{[\\the\\a][\\the\\l]}\\pdfvariable objcompresslevel=2\\l=1pt\\message{[\\the\\o][\\the\\l]}\\edef\\pa{\\pdfvariable pageattr}\\pa{/Rotate 0}\\message{[\\the\\pa]}",
        LuaHostChanges::default(),
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(it.transcript(), "[1][0.0pt] [2][1.0pt] [/Rotate 0]");
}

#[test]
fn pdfextension_glyphtounicode_consumes_its_two_token_lists() {
    let (it, _seen) = run_host(
        "\\setbox0=\\hbox{\\pdfextension glyphtounicode{A}{0041}}\\message{[\\the\\wd0]}",
        LuaHostChanges::default(),
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(it.transcript(), "[0.0pt]");
}

#[test]
fn directlua_host_macro_bodies_use_the_named_catcode_table() {
    let changes = LuaHostChanges {
        macros: vec![LuaMacroBody {
            table: Some(1),
            name: "luafoo".to_string(),
            text: "%".to_string(),
            global: true,
        }],
        ..LuaHostChanges::default()
    };
    let (it, _seen) = run_host(
        "\\initcatcodetable1 \\catcodetable1 \\catcode`\\%=12 \\catcodetable0 \\directlua{x}\\message{[\\luafoo]}",
        changes,
    );
    assert!(it.diagnostics().is_empty(), "{:?}", it.diagnostics());
    assert_eq!(it.transcript(), "[%]");
}

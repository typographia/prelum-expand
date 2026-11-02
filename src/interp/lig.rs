//! The ligature and kern program (main_lig_loop, tex.web:20230).
//!
//! A word is set as a whole: the first character of a run holds the cursor, and
//! every following character is tested against the font's lig/kern program
//! before anything is appended.  That is why the loop reads tokens itself --
//! the characters that make up "fi" are never three separate nodes.
//!
//! What is not modelled: the ligature node's component list, which TeX keeps
//! for hyphenating a ligature later, the discretionary TeX inserts after a
//! word ending in an explicit hyphen, and the pass-over bit of the op byte.
//! A ligature is appended as one glyph, and an instruction with a>0 is run as
//! the same instruction with a=0 (see spec/ligature.allium, P5).

use prelum_box::{Dimensions, Node};
use prelum_font_tfm::{LigKern, Tfm};
use prelum_input::{Catcode, Cs, SourceSpan, Token};

use crate::eqtb::{Meaning, Primitive};

use super::Interpreter;

/// How many steps one word may take.  A program that rewrites a character to
/// itself would loop forever; TeX checks for an interrupt instead.
const BUDGET: u32 = 10_000;

/// What one instruction does to the characters at the cursor.
enum Step {
    /// No instruction matches: the left character is finished.
    Stop,
    /// A kern of this width between the two characters.
    Kern(i32),
    /// The left character becomes this one and the right one is consumed.
    Left(u32),
    /// The left character becomes this one and the right one is tested again.
    LeftKeep(u32),
    /// The right character becomes this one and the left one is tested again.
    Right(u32),
}

impl Interpreter {
    /// Append one character and the run of characters that ligate or kern with
    /// it (tex.web:20230).
    pub(super) fn ligature(&mut self, first: u8) {
        let font = self.ex.eqtb().cur_font();
        let Some(tfm) = self.ex.eqtb().font(font).metrics.clone() else {
            // No metrics: the character cannot be set at all.
            self.missing_character(first);
            return;
        };
        let boundary = tfm.boundary().map(|(_, ch)| ch);
        let cancel = std::mem::take(&mut self.cancel_boundary);

        // A word starts either with its first character, or with the left
        // boundary when the font has a program for it (tex.web:20138).
        let start_at_boundary = boundary.is_some() && !cancel;
        let mut cur_l: Option<u32> = if start_at_boundary {
            None
        } else {
            Some(u32::from(first))
        };
        let mut bchar = boundary;
        let (mut cur_r, mut at_end) = if start_at_boundary {
            (Some(u32::from(first)), false)
        } else {
            self.next_lig_char(&mut bchar)
        };

        let mut steps = 0u32;
        loop {
            steps += 1;
            if steps > BUDGET {
                break;
            }
            let start = match cur_l {
                None => tfm.boundary().map(|(i, _)| i),
                Some(ch) => tfm.lig_kern_start(u16::try_from(ch).unwrap_or(u16::MAX)),
            };
            let step = match (start, cur_r) {
                // The boundary label is already a program address; a
                // character's remainder is an instruction that may itself be a
                // restart marker.
                (Some(k), Some(r)) => search(&tfm, k, r, cur_l.is_some()),
                _ => Step::Stop,
            };
            match step {
                Step::Stop => {
                    self.emit(cur_l, font);
                    if at_end || cur_r.is_none() {
                        break;
                    }
                    cur_l = cur_r;
                    (cur_r, at_end) = self.next_lig_char(&mut bchar);
                }
                Step::Kern(width) => {
                    self.emit(cur_l, font);
                    self.push_node(Node::kern(width));
                    if at_end || cur_r.is_none() {
                        break;
                    }
                    cur_l = cur_r;
                    (cur_r, at_end) = self.next_lig_char(&mut bchar);
                }
                Step::Left(ch) => {
                    cur_l = Some(ch);
                    if at_end {
                        // The right boundary was consumed too: the ligature is
                        // the last character of the word (tex.web:20301).
                        self.emit(cur_l, font);
                        break;
                    }
                    (cur_r, at_end) = self.next_lig_char(&mut bchar);
                }
                Step::LeftKeep(ch) => cur_l = Some(ch),
                Step::Right(ch) => cur_r = Some(ch),
            }
        }
    }

    /// The next character of the current word, or the boundary.
    ///
    /// This is TeX's lookahead (tex.web:20203): a token that is already a
    /// letter, an other character or a character constant is taken as it is;
    /// anything else is expanded first, so a macro that expands to a letter
    /// continues the word.  If expansion does not produce a character, the
    /// token is put back and the word ends.
    fn next_lig_char(&mut self, bchar: &mut Option<u32>) -> (Option<u32>, bool) {
        let Some(token) = self.ex.next_token() else {
            return (*bchar, true);
        };
        let token = match token {
            Token::Char(c, Catcode::Letter | Catcode::Other) => return (Some(u32::from(c)), false),
            Token::Cs(cs) if self.is_character(cs) => token,
            other => {
                self.ex.push_back((other, SourceSpan::SYNTHETIC));
                match self.ex.next_expanded() {
                    Some(token) => token,
                    None => return (*bchar, true),
                }
            }
        };
        match token {
            Token::Char(c, Catcode::Letter | Catcode::Other) => (Some(u32::from(c)), false),
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Char(c) => (Some(u32::from(c)), false),
                Meaning::Primitive(Primitive::Char) => {
                    let n = self.ex.scan_int();
                    (Some(u32::from(self.ex.char_code(n))), false)
                }
                Meaning::Primitive(Primitive::Noboundary) => {
                    // A noboundary in the lookahead cancels the right
                    // boundary and ends the word (tex.web:20238).
                    *bchar = None;
                    (None, true)
                }
                _ => {
                    self.ex.push_back((Token::Cs(cs), SourceSpan::SYNTHETIC));
                    (*bchar, true)
                }
            },
            other => {
                self.ex.push_back((other, SourceSpan::SYNTHETIC));
                (*bchar, true)
            }
        }
    }

    /// Whether a control sequence is a character constant, which the
    /// lookahead accepts without expanding (tex.web:20205).
    fn is_character(&self, cs: Cs) -> bool {
        matches!(
            self.ex.eqtb().get(cs),
            Meaning::Char(_) | Meaning::Primitive(Primitive::Char)
        )
    }

    /// One character as a glyph, with the metrics of the current font.
    fn emit(&mut self, ch: Option<u32>, font: u16) {
        let Some(ch) = ch else {
            return;
        };
        let dims = self
            .ex
            .eqtb()
            .font(font)
            .metrics
            .as_ref()
            .and_then(|tfm| tfm.char_info(u16::try_from(ch).ok()?))
            .map(|info| Dimensions::new(info.width, info.height, info.depth));
        match dims {
            Some(dims) => self.push_node(Node::glyph(font, ch, dims)),
            None => self.missing_character(ch as u8),
        }
    }
}

/// The first instruction to test, following the indirection a boundary entry
/// introduces (tex.web:20257).
fn first(tfm: &Tfm, k: usize) -> Option<usize> {
    let inst = tfm.lig_kern().get(k)?;
    if inst.0[0] > 128 {
        // A restart instruction: the high byte of the offset is the op byte
        // (lig_kern_restart, tex.web:10873).
        Some(256 * usize::from(inst.0[2]) + usize::from(inst.0[3]))
    } else {
        Some(k)
    }
}

/// Walk the program from k until an instruction matches cur_r
/// (tex.web:20266).
fn search(tfm: &Tfm, k: usize, cur_r: u32, restart: bool) -> Step {
    let program = tfm.lig_kern();
    let mut k = match if restart { first(tfm, k) } else { Some(k) } {
        Some(k) => k,
        None => return Step::Stop,
    };
    loop {
        let Some(inst) = program.get(k) else {
            return Step::Stop;
        };
        let raw = inst.0[0];
        if u32::from(inst.next()) == cur_r && raw <= 128 {
            return action(tfm, inst);
        }
        if raw == 0 {
            k += 1;
        } else if raw >= 128 {
            return Step::Stop;
        } else {
            k += usize::from(raw) + 1;
        }
    }
}

/// What the matching instruction asks for (tex.web:20285).
fn action(tfm: &Tfm, inst: &LigKern) -> Step {
    let c = inst.0[2];
    if c >= 128 {
        return tfm
            .kern(usize::from(inst.remainder()))
            .map_or(Step::Stop, Step::Kern);
    }
    let ch = u32::from(inst.0[3]);
    // The op byte is 4a+2b+c: c says whether the right character survives, b
    // whether the left one does, and a how many characters are passed over.
    // Prelum sets a ligature as one glyph and keeps no component list, so the
    // pass-over bit is not modelled: an instruction with a>0 acts as the same
    // instruction with a=0.
    match c & 0x7f {
        1 | 7 => Step::LeftKeep(ch),
        2 | 3 | 6 => Step::Right(ch),
        _ => Step::Left(ch),
    }
}

//! The ligature and kern program (main_lig_loop, tex.web:20230).
//!
//! A word is set as a whole: the first character of a run holds the cursor, and
//! every following character is tested against the font's lig/kern program
//! before anything is appended.  That is why the loop reads tokens itself --
//! the characters that make up "fi" are never three separate nodes.
//!
//! A ligature keeps the characters it replaced (tex.web:3003): "ffi" is one
//! node whose component list is f, f, i, which is what `\showbox` prints and
//! what hyphenation will read when it looks for a break inside a word.
//!
//! What is not modelled: the pass-over bit of the op byte, so an instruction
//! with a>0 is run as the same instruction with a=0, and the discretionary TeX
//! inserts after a word ending in an explicit hyphen (spec/ligature.allium,
//! P5 and P6).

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
        // The characters the left and right cursors stand for.  A boundary is
        // not one of them, so its list is empty.
        let mut l_comp: Vec<u8> = if start_at_boundary {
            Vec::new()
        } else {
            vec![first]
        };
        let mut r_comp: Vec<u8>;
        // Whether the left and right boundaries took part in the ligature
        // (tex.web:3013).
        let mut lft_hit = start_at_boundary;
        let mut rt_hit = false;
        let mut bchar = boundary;
        let (mut cur_r, mut at_end) = if start_at_boundary {
            (Some(u32::from(first)), false)
        } else {
            self.next_lig_char(&mut bchar)
        };
        r_comp = if at_end {
            Vec::new()
        } else {
            cur_r.map(|ch| vec![ch as u8]).unwrap_or_default()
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
                    self.emit(cur_l, font, &l_comp, boundaries(lft_hit, rt_hit));
                    if at_end || cur_r.is_none() {
                        break;
                    }
                    cur_l = cur_r;
                    l_comp = std::mem::take(&mut r_comp);
                    lft_hit = false;
                    (cur_r, at_end) = self.next_lig_char(&mut bchar);
                    r_comp = if at_end {
                        Vec::new()
                    } else {
                        cur_r.map(|ch| vec![ch as u8]).unwrap_or_default()
                    };
                }
                Step::Kern(width) => {
                    self.emit(cur_l, font, &l_comp, boundaries(lft_hit, rt_hit));
                    self.push_node(Node::kern(width));
                    if at_end || cur_r.is_none() {
                        break;
                    }
                    cur_l = cur_r;
                    l_comp = std::mem::take(&mut r_comp);
                    lft_hit = false;
                    (cur_r, at_end) = self.next_lig_char(&mut bchar);
                    r_comp = if at_end {
                        Vec::new()
                    } else {
                        cur_r.map(|ch| vec![ch as u8]).unwrap_or_default()
                    };
                }
                Step::Left(ch) => {
                    // The right character becomes part of the ligature.
                    if at_end {
                        rt_hit = true;
                    } else {
                        l_comp.append(&mut r_comp);
                    }
                    cur_l = Some(ch);
                    if at_end {
                        // The right boundary was consumed too: the ligature is
                        // the last character of the word (tex.web:20301).
                        self.emit(cur_l, font, &l_comp, boundaries(lft_hit, rt_hit));
                        break;
                    }
                    (cur_r, at_end) = self.next_lig_char(&mut bchar);
                    r_comp = if at_end {
                        Vec::new()
                    } else {
                        cur_r.map(|ch| vec![ch as u8]).unwrap_or_default()
                    };
                }
                Step::LeftKeep(ch) => cur_l = Some(ch),
                Step::Right(ch) => {
                    // The right character is replaced, so its components are
                    // the replacement alone.
                    cur_r = Some(ch);
                    r_comp = vec![ch as u8];
                }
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
    ///
    /// A character that replaced several is a ligature node carrying the
    /// characters it replaced (tex.web:3003).
    fn emit(&mut self, ch: Option<u32>, font: u16, components: &[u8], boundaries: u8) {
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
            Some(dims) if components.len() > 1 => {
                let node = Node::ligature(font, ch, dims, components.to_vec(), boundaries);
                self.push_node(node);
            }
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

/// The subtype bits of a ligature node (tex.web:3013).
fn boundaries(left: bool, right: bool) -> u8 {
    u8::from(left) * 2 + u8::from(right)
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
    // Prelum keeps the component list, so b and c are exact; the pass-over bit
    // is not modelled, and an instruction with a>0 acts as the same
    // instruction with a=0.
    match c & 0x7f {
        2 | 3 | 6 => Step::Right(ch),
        7 | 11 => Step::LeftKeep(ch),
        _ => Step::Left(ch),
    }
}

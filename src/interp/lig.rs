//! The ligature and kern program (main_lig_loop, tex.web:20230).
//!
//! A word is set as a whole: the first character of a run holds the cursor,
//! and every following character is tested against the font's lig/kern
//! program before anything is appended.  That is why the loop reads tokens
//! itself -- the characters that make up "fi" are never three separate nodes.
//!
//! The program itself lives in `prelum-font-tfm` (`set_word`), because the
//! hyphenation pass needs it too: a break inside a ligature re-sets the word
//! around the hyphen (tex.web:17622).  This file is the token side: it reads
//! the characters, expands what has to be expanded, and hands them over.

use prelum_box::{Dimensions, Node};
use prelum_font_tfm::Piece;
use prelum_input::{Catcode, Cs, SourceSpan, Token};

use crate::eqtb::{Meaning, Primitive};

use super::Interpreter;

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

        // Collect the word: the first character, then the lookahead, which
        // expands macros and puts back the token that ends the word.
        let mut chars = vec![u32::from(first)];
        let mut bchar = boundary;
        loop {
            let (ch, at_end) = self.next_lig_char(&mut bchar);
            if at_end {
                break;
            }
            match ch {
                Some(c) => chars.push(c),
                None => break,
            }
        }

        // `adjust_space_factor` runs once per character read, before the
        // ligature program looks at it (tex.web:20133, 20239).  Applying it
        // in order leaves the factor of the last character of the run.
        for &ch in &chars {
            self.adjust_space_factor(ch as u8);
        }

        for piece in prelum_font_tfm::set_word(&tfm, &chars, start_at_boundary) {
            match piece {
                Piece::Glyph { ch, info } => {
                    let dims = Dimensions::new(info.width, info.height, info.depth);
                    self.push_node(Node::glyph(font, ch, dims));
                }
                Piece::Ligature {
                    ch,
                    info,
                    components,
                    boundaries,
                } => {
                    let dims = Dimensions::new(info.width, info.height, info.depth);
                    self.push_node(Node::ligature(font, ch, dims, components, boundaries));
                }
                Piece::Kern(width) => self.push_node(Node::kern(width)),
                Piece::Missing(ch) => self.missing_character(ch as u8),
            }
        }
    }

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
}

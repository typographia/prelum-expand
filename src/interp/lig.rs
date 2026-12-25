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
use prelum_input::{Catcode, Cs, Personality, Token};

use crate::eqtb::{FontMetrics, Meaning, Primitive};

use super::{Interpreter, Mode};

impl Interpreter {
    /// Append one character and the run of characters that ligate or kern with
    /// it (tex.web:20230).
    pub(super) fn ligature(&mut self, first: char) {
        let font = self.ex.eqtb().cur_font();
        let Some(metrics) = self.ex.eqtb().font(font).metrics.clone() else {
            // No metrics: the character cannot be set at all.
            self.missing_character(first);
            return;
        };
        // An OpenType font under `xetex` sets its own glyphs: there is no
        // ligature program to run, and before a shaper exists one character is
        // one glyph (docs/12 6.1).
        if let FontMetrics::OpenType(otf) = &metrics {
            if self.personality() == Personality::XeTeX {
                let otf = otf.clone();
                self.set_native_word(first, font, &otf);
                return;
            }
        }
        let FontMetrics::Tfm(tfm) = metrics else {
            // Only `xetex` loads a native font, so this is unreachable in a
            // `pdftex` run; a character with no TFM still has no metrics.
            self.missing_character(first);
            return;
        };
        // `main_loop_move+2` (tex.web:20191): a character the font does not
        // have is warned about and left out before the lookahead runs, so
        // the characters after it are read as commands of their own.
        if u16::try_from(u32::from(first))
            .ok()
            .map_or(true, |code| !tfm.char_exists(code))
        {
            self.missing_character(first);
            return;
        }
        let boundary = tfm.boundary_char();
        let cancel = std::mem::take(&mut self.cancel_boundary);

        // A word starts either with its first character, or with the left
        // boundary when the font has a program for it (tex.web:20138).
        // The boundary character alone is the right lookahead; only
        // `boundary_label` starts a left-boundary program.
        let start_at_boundary = tfm.boundary_label().is_some() && !cancel;

        // Collect the word: the first character, then the lookahead, which
        // expands macros and puts back the token that ends the word.
        let mut chars = vec![first as u32];
        let mut bchar = boundary;
        loop {
            let (ch, at_end) = self.next_lig_char(&mut bchar);
            if at_end {
                break;
            }
            match ch {
                Some(c) => {
                    if u16::try_from(c)
                        .ok()
                        .map_or(true, |code| !tfm.char_exists(code))
                    {
                        self.missing_character(char::from_u32(c).unwrap_or('\0'));
                        break;
                    }
                    chars.push(c);
                }
                None => break,
            }
        }

        // `adjust_space_factor` runs once per character read, before the
        // ligature program looks at it (tex.web:20133, 20239).  Applying it
        // in order leaves the factor of the last character of the run.
        for &ch in &chars {
            self.adjust_space_factor(char::from_u32(ch).unwrap_or('\0'));
        }

        // A word in a different `\language` from the previous character
        // gets a language node before its glyphs (`fix_language`,
        // tex.web:24945); the hyphenator reads it per word.
        self.fix_language();
        // `wrapup`'s `ins_disc` (tex.web:20182): a hyphen character -- or a
        // ligature whose last component is the hyphen character -- is a
        // legal breakpoint in a paragraph, and only there -- `\-` inside an
        // `\hbox` stays a plain character (tex.web:20164).  The node is an
        // empty discretionary, so the breaker charges `\exhyphenpenalty`
        // for it and keeps the hyphen at the end of the line.
        let hyphen = {
            let ch = self.ex.eqtb().font(font).hyphen_char;
            (0..=255).contains(&ch).then_some(ch as u32)
        };
        for piece in prelum_font_tfm::set_word(&tfm, &chars, start_at_boundary) {
            match piece {
                Piece::Glyph { ch, info } => {
                    let dims = Dimensions::new(info.width, info.height, info.depth);
                    self.push_node(Node::glyph(font, ch, dims));
                    if Some(ch) == hyphen && self.mode() == Mode::Horizontal {
                        self.push_node(Node::disc(Vec::new(), Vec::new(), Vec::new()));
                    }
                }
                Piece::Ligature {
                    ch,
                    info,
                    components,
                    boundaries,
                } => {
                    let dims = Dimensions::new(info.width, info.height, info.depth);
                    let ends_hyphen = components
                        .last()
                        .is_some_and(|&c| Some(u32::from(c)) == hyphen);
                    self.push_node(Node::ligature(font, ch, dims, components, boundaries));
                    if ends_hyphen && self.mode() == Mode::Horizontal {
                        self.push_node(Node::disc(Vec::new(), Vec::new(), Vec::new()));
                    }
                }
                Piece::Kern(width) => self.push_node(Node::kern(width)),
                Piece::Missing(ch) => {
                    self.missing_character(char::from_u32(ch).unwrap_or('\0'))
                }
            }
        }
    }

    /// Set a word in an OpenType font as one shaped run (docs/12 6.1).
    ///
    /// The characters are read exactly as the TFM path reads them, so the
    /// token stream sees no difference; the shaper turns the whole run into
    /// glyphs once, with the ligatures, kerns and mark placements the font's
    /// GSUB/GPOS tables give it.
    fn set_native_word(&mut self, first: char, font: u16, otf: &prelum_font_otf::OtfFont) {
        // A native font has no boundary program, so the run ends where the
        // lookahead first fails.
        let mut chars = vec![first as u32];
        let mut bchar = None;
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
        // `adjust_space_factor` runs once per character read (tex.web:20133).
        for &code in &chars {
            self.adjust_space_factor(char::from_u32(code).unwrap_or('\0'));
        }
        // A character the cmap does not map is TeX's `char_warning`; it stays
        // in the run and is set to `.notdef`, as XeTeX does
        // (xetex.web:16634).
        for &code in &chars {
            match char::from_u32(code) {
                Some(character) if otf.glyph(character).is_some() => {}
                Some(character) => self.missing_character(character),
                None => self.missing_character('\u{FFFD}'),
            }
        }
        // A native word in a different language from the previous character
        // gets its `\setlanguage` node before the glyphs, like the TFM path
        // (xetex.web:16677 and `fix_language`).
        self.fix_language();
        self.push_node(native_word(font, otf, &chars));
    }

    fn next_lig_char(&mut self, bchar: &mut Option<u32>) -> (Option<u32>, bool) {
        let Some((raw, raw_span)) = self.ex.next_spanned() else {
            return (*bchar, true);
        };
        let (token, span) = match raw {
            Token::Char(c, Catcode::Letter | Catcode::Other) => {
                return (Some(c as u32), false)
            }
            Token::Cs(cs) if self.is_character(cs) => (raw, raw_span),
            _ => match self.ex.expand_held_spanned(raw, raw_span) {
                Some(pair) => pair,
                None => return (*bchar, true),
            },
        };
        match token {
            Token::Char(c, Catcode::Letter | Catcode::Other) => (Some(c as u32), false),
            Token::Cs(cs) => match self.ex.eqtb().get(cs) {
                Meaning::Char(c) => (Some(c as u32), false),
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
                    // The word ended at a token that is not a character:
                    // `main_control` goes to `reswitch` with it as the
                    // current token (tex.web:20222), so it stays pending
                    // instead of being backed up.
                    self.pending_token = Some((Token::Cs(cs), span));
                    (*bchar, true)
                }
            },
            other => {
                self.pending_token = Some((other, span));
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

/// Set a run of characters in a native font as one shaped word (docs/12 6.2).
///
/// The width is the sum of the shaped advances, so kerning is part of it.  The
/// height and depth are the ink's extent, taking the shaper's vertical offsets
/// into account, which is how XeTeX measures a native word.
pub(super) fn native_word(
    font: u16,
    otf: &prelum_font_otf::OtfFont,
    chars: &[u32],
) -> Node {
    let shaped = prelum_shape::shape(otf, chars);
    Node::word(
        font,
        chars.to_vec(),
        shaped.glyphs,
        shaped.dims,
        shaped.right_to_left,
    )
}

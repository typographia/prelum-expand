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

use crate::eqtb::{FontMetrics, IntPar, Meaning, Primitive};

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
        // An OpenType font (XeTeX native names, and LuaTeX TU names handled
        // by the built-in loader) sets its own glyphs: there is no ligature
        // program to run, and the shaper turns the word into glyphs.
        if let FontMetrics::OpenType(otf) = &metrics {
            if matches!(
                self.personality(),
                Personality::XeTeX | Personality::LuaTeX
            ) {
                let otf = otf.clone();
                self.set_native_word(first, font, &otf);
                return;
            }
        }
        let FontMetrics::Tfm(tfm) = metrics else {
            // A character with no TFM still has no metrics; this is the
            // pdfTeX name path, where only metric files load.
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
                    if self.personality() != Personality::LuaTeX
                        && Some(ch) == hyphen
                        && self.mode() == Mode::Horizontal
                    {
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
                    if self.personality() != Personality::LuaTeX
                        && ends_hyphen
                        && self.mode() == Mode::Horizontal
                    {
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
        // LuaTeX's `+tlig` and XeTeX's `mapping=tex-text` turn the plain
        // TeX input conventions into the mapped Unicode characters before
        // shaping.
        let chars = if otf.has_tex_ligatures() {
            apply_tex_ligatures(otf, &chars)
        } else {
            chars
        };
        // HarfBuzz normalizes canonical singletons (U+2126 -> U+03A9, etc.)
        // before shaping even when the original character also has a glyph;
        // rustybuzz short-circuits that path.  Normalize them in the LuaTeX
        // shaper so its glyph nodes carry the same nominal characters.
        let chars = if self.personality() == Personality::LuaTeX {
            let chars = normalize_canonical_singletons(chars);
            expand_szss(otf, chars)
        } else {
            chars
        };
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
        if self.personality() == Personality::LuaTeX {
            let shaped = shape_native(otf, &chars);
            self.push_lua_glyphs(font, otf, &chars, &shaped);
            return;
        }
        // XeTeX breaks a native word after its hyphen character and, when
        // `\XeTeXdashbreakstate` is positive, after an en or em dash
        // (`collected`, xetex.web:24490).
        let hyphen_char = self.ex.eqtb().font(font).hyphen_char;
        let dash_break = self.ex.eqtb().int_par(IntPar::XeTeXdashBreakState) > 0;
        let mut start = 0;
        for (index, &code) in chars.iter().enumerate() {
            let breaks = i32::try_from(code).ok() == Some(hyphen_char)
                || (dash_break && (code == 0x2014 || code == 0x2013));
            if breaks {
                self.push_xetex_word(font, otf, chars[start..=index].to_vec());
                self.push_node(Node::disc(Vec::new(), Vec::new(), Vec::new()));
                start = index + 1;
            }
        }
        if start < chars.len() {
            self.push_xetex_word(font, otf, chars[start..].to_vec());
        }
    }

    /// Append a XeTeX native word, extending a preceding word in the same
    /// font as `main_control`'s native collector does (`collected`,
    /// xetex.web:24480).
    fn push_xetex_word(
        &mut self,
        font: u16,
        otf: &prelum_font_otf::OtfFont,
        chars: Vec<u32>,
    ) {
        if let Some(level) = self.levels.last_mut() {
            if let Some(Node::Word(prev)) = level.list.last_mut() {
                if prev.font == font {
                    let mut combined = prev.chars.clone();
                    combined.extend_from_slice(&chars);
                    let shaped = shape_native(otf, &combined);
                    *prev = prelum_box::Word::new(
                        font,
                        combined,
                        shaped.glyphs,
                        shaped.dims,
                        shaped.right_to_left,
                    );
                    return;
                }
            }
        }
        let shaped = shape_native(otf, &chars);
        self.push_node(Node::word(
            font,
            chars,
            shaped.glyphs,
            shaped.dims,
            shaped.right_to_left,
        ));
    }

    /// LuaTeX keeps a shaped word as individual glyph and kern nodes, the
    /// node list luaotfload's HarfBuzz plug produces: every glyph gets its
    /// own node, and an advance the glyph itself does not carry becomes a
    /// `font_kern` node after it.
    fn push_lua_glyphs(
        &mut self,
        font: u16,
        otf: &prelum_font_otf::OtfFont,
        chars: &[u32],
        shaped: &prelum_shape::Shaped,
    ) {
        for (index, glyph) in shaped.glyphs.iter().enumerate() {
            let start = (glyph.cluster as usize).min(chars.len());
            let end = shaped.glyphs[index + 1..]
                .iter()
                .map(|next| (next.cluster as usize).min(chars.len()))
                .find(|&cluster| cluster > start)
                .unwrap_or(chars.len())
                .max(start);
            let span = &chars[start..end.max(start)];
            let source = span.first().copied();
            let source_glyph = span.iter().copied().find_map(|code| {
                let character = char::from_u32(code)?;
                (otf.glyph(character) == Some(glyph.glyph)).then_some(code)
            });
            if glyph.glyph == 0 {
                // A missing character keeps its original Unicode node and
                // gains the .notdef glyph, which luaotfload maps to the
                // first private-use slot 0xF0000.  Several shaped glyphs can
                // share a cluster (a combining mark with its base), so take
                // only the span characters the font has no glyph for.
                let mut codes: Vec<u32> = span
                    .iter()
                    .copied()
                    .filter(|&code| {
                        !char::from_u32(code).is_some_and(|c| otf.glyph(c).is_some())
                    })
                    .collect();
                if codes.is_empty() {
                    if let Some(source) = source {
                        codes.push(source);
                    }
                }
                for code in codes {
                    self.push_node(Node::glyph(font, code, Dimensions::new(0, 0, 0)));
                    let dims = otf
                        .glyph_info(0)
                        .map_or(Dimensions::new(0, 0, 0), |info| {
                            Dimensions::new(info.width, info.height, info.depth)
                        });
                    self.push_node(Node::glyph(font, 0xF0000, dims));
                }
                continue;
            }
            let ch = otf
                .nominal_char(glyph.glyph)
                .map(u32::from)
                .or(source_glyph)
                .or(source)
                .unwrap_or(0xF0000 + u32::from(glyph.glyph));
            let info = otf.glyph_info(glyph.glyph);
            let (width, height, depth) = match info {
                Some(info) => (
                    info.width,
                    (info.height + glyph.y_offset).max(0),
                    (info.depth - glyph.y_offset).max(0),
                ),
                None => (glyph.advance, 0, 0),
            };
            self.push_node(Node::glyph(
                font,
                ch,
                Dimensions::new(width, height, depth),
            ));
            if let Some(info) = info {
                // luaotfload inserts the kern as `(x_advance - width) * scale`
                // in font units and stores the rounded scaled result, not the
                // difference of two separately rounded scaled widths.
                let upem = f64::from(otf.font().units_per_em());
                let size = f64::from(otf.size_scaled());
                let advance_units = if size > 0.0 && otf.is_lua_scaling() {
                    (f64::from(glyph.advance) * upem / size).round() as i32
                } else {
                    glyph.advance
                };
                let width_units = otf
                    .font()
                    .advance(glyph.glyph)
                    .unwrap_or(advance_units);
                let kern = if otf.is_lua_scaling() {
                    otf.scale_units(advance_units - width_units)
                } else {
                    glyph.advance - info.width
                };
                if advance_units != width_units || (!otf.is_lua_scaling() && kern != 0) {
                    self.push_kern_node(kern, Some(crate::show::KERN_TAG_FONT));
                }
            }
        }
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
    let shaped = shape_native(otf, chars);
    Node::word(
        font,
        chars.to_vec(),
        shaped.glyphs,
        shaped.dims,
        shaped.right_to_left,
    )
}

/// Map TeX's ASCII ligature conventions the way luaotfload's tlig feature
/// and XeTeX's tex-text mapping do.  Only characters the font actually has
/// are replaced.
fn apply_tex_ligatures(otf: &prelum_font_otf::OtfFont, chars: &[u32]) -> Vec<u32> {
    fn present(otf: &prelum_font_otf::OtfFont, code: u32) -> bool {
        char::from_u32(code).is_some_and(|c| otf.glyph(c).is_some())
    }
    let mut out = Vec::with_capacity(chars.len());
    let mut index = 0;
    while index < chars.len() {
        let rest = &chars[index..];
        let pair = rest.get(0..2);
        let mapped = match rest.get(0..3) {
            Some(&[0x002D, 0x002D, 0x002D]) => Some((0x2014, 3)),
            _ => match pair {
                Some(&[0x002D, 0x002D]) => Some((0x2013, 2)),
                Some(&[0x0060, 0x0060]) => Some((0x201C, 2)),
                Some(&[0x0027, 0x0027]) => Some((0x201D, 2)),
                Some(&[0x002C, 0x002C]) => Some((0x201E, 2)),
                Some(&[0x003C, 0x003C]) => Some((0x00AB, 2)),
                Some(&[0x003E, 0x003E]) => Some((0x00BB, 2)),
                Some(&[0x0021, 0x0060]) => Some((0x00A1, 2)),
                Some(&[0x003F, 0x0060]) => Some((0x00BF, 2)),
                _ => rest.first().and_then(|&code| {
                    let mapped = match code {
                        0x0022 => 0x201D,
                        0x0027 => 0x2019,
                        0x0060 => 0x2018,
                        _ => return None,
                    };
                    Some((mapped, 1))
                }),
            },
        };
        match mapped {
            Some((code, width)) if present(otf, code) => {
                out.push(code);
                index += width;
            }
            _ => {
                out.push(chars[index]);
                index += 1;
            }
        }
    }
    out
}

/// luaotfload's `szss` feature, enabled by default: a font without a
/// capital sharp S sets U+1E9E as two `S` glyphs.
fn expand_szss(otf: &prelum_font_otf::OtfFont, chars: Vec<u32>) -> Vec<u32> {
    if otf
        .glyph(char::from_u32(0x1E9E).expect("capital sharp S is a scalar"))
        .is_some()
    {
        return chars;
    }
    let mut out = Vec::with_capacity(chars.len());
    for code in chars {
        if code == 0x1E9E {
            out.push(u32::from(b'S'));
            out.push(u32::from(b'S'));
        } else {
            out.push(code);
        }
    }
    out
}

/// Shape with the OpenType features the font name selected (`+tlig`, ...).
/// LuaTeX's luaotfload HarfBuzz setup writes the OHM SIGN as GREEK CAPITAL
/// LETTER OMEGA in a glyph node; the other engines keep U+2126.
fn normalize_canonical_singletons(chars: Vec<u32>) -> Vec<u32> {
    chars
        .into_iter()
        .map(|code| if code == 0x2126 { 0x03A9 } else { code })
        .collect()
}

pub(super) fn shape_native(
    otf: &prelum_font_otf::OtfFont,
    chars: &[u32],
) -> prelum_shape::Shaped {
    let features: Vec<prelum_shape::FeatureSetting> = otf
        .feature_settings()
        .iter()
        .map(|&(tag, value)| prelum_shape::FeatureSetting { tag, value })
        .collect();
    if features.is_empty() {
        prelum_shape::shape(otf, chars)
    } else {
        prelum_shape::shape_with(
            otf,
            chars,
            &prelum_shape::ShapeOptions {
                features,
                ..prelum_shape::ShapeOptions::default()
            },
        )
    }
}

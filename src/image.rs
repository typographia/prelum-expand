//! Image-header facts and the private image whatsit shared by the engine
//! and the scene walker.
//!
//! `\pdfximage` and XeTeX's `\XeTeXpicfile`/`\XeTeXpdffile` read a file when
//! the primitive runs and place a box whose contents are the image.  The box
//! model has one zero-size special whatsit, so the image travels under a
//! private NUL-prefixed payload that `prelum-scene` decodes into an
//! `Op::Image`; the DVI writer recognises the same prefix and turns an XDV
//! placement into the driver's `pdf:image` special.

pub(crate) const SPECIAL_PREFIX: &[u8] = b"\0prelum-image\0";

pub(crate) const KIND_PNG: u8 = 0;
pub(crate) const KIND_JPEG: u8 = 1;
pub(crate) const KIND_PDF: u8 = 2;

/// Scaled points per big point, the unit image boxes are measured in.
const SP_PER_BP: f64 = 65_536.0 * 7227.0 / 7200.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Kind(u8);

impl Kind {
    pub(crate) const PNG: Kind = Kind(KIND_PNG);
    pub(crate) const JPEG: Kind = Kind(KIND_JPEG);
    pub(crate) const PDF: Kind = Kind(KIND_PDF);

    pub(crate) const fn code(self) -> u8 {
        self.0
    }

    pub(crate) const fn mime(self) -> &'static str {
        match self.0 {
            KIND_PNG => "image/png",
            KIND_JPEG => "image/jpeg",
            _ => "application/pdf",
        }
    }
}

/// The facts an image primitive records: its natural size in scaled
/// points, its page count, and its colour depth.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Info {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) pages: i32,
    pub(crate) colordepth: i32,
    /// The PDF page box in scaled points, zero for bitmap images.
    pub(crate) bbox: [i32; 4],
}

/// Encode the private whatsit payload for one placed image.
pub(crate) fn encode(
    kind: Kind,
    width: i32,
    height: i32,
    depth: i32,
    page: i32,
    path: &[u8],
    data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        SPECIAL_PREFIX.len() + 1 + 16 + 8 + path.len() + data.len(),
    );
    out.extend_from_slice(SPECIAL_PREFIX);
    out.push(kind.code());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&depth.to_le_bytes());
    out.extend_from_slice(&page.to_le_bytes());
    out.extend_from_slice(&(path.len() as u32).to_le_bytes());
    out.extend_from_slice(path);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// Detect the image kind from its header, falling back to the extension
/// only when the bytes could not be read (a missing-file library test).
pub(crate) fn detect(name: &str, data: &[u8]) -> Option<Kind> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Kind::PNG);
    }
    if data.len() >= 2 && data[0] == 0xff && data[1] == 0xd8 {
        return Some(Kind::JPEG);
    }
    let window = &data[..data.len().min(1024)];
    if window.windows(5).any(|bytes| bytes == b"%PDF-") {
        return Some(Kind::PDF);
    }
    if !data.is_empty() {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".png") {
        Some(Kind::PNG)
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        Some(Kind::JPEG)
    } else if lower.ends_with(".pdf") {
        Some(Kind::PDF)
    } else {
        None
    }
}

/// Natural size (scaled points), page count and colour depth.
pub(crate) fn info(kind: Kind, data: &[u8]) -> Option<Info> {
    match kind {
        Kind::PNG => png_info(data),
        Kind::JPEG => jpeg_info(data),
        _ => pdf_info(data),
    }
}

fn bp_to_sp(value: f64) -> i32 {
    let scaled = (value * SP_PER_BP).round();
    if !scaled.is_finite() {
        0
    } else {
        scaled.clamp(0.0, f64::from(i32::MAX)) as i32
    }
}

fn bp_to_sp_signed(value: f64) -> i32 {
    let scaled = (value * SP_PER_BP).round();
    if !scaled.is_finite() {
        0
    } else {
        scaled.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }
}

fn pixels_to_sp(pixels: f64) -> i32 {
    bp_to_sp(pixels)
}

fn png_info(data: &[u8]) -> Option<Info> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.len() < 29 {
        return None;
    }
    let length = u32::from_be_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if &data[12..16] != b"IHDR" || length < 13 || data.len() < 16 + length {
        return None;
    }
    let body = &data[16..16 + length];
    let width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
    let height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
    if width == 0 || height == 0 {
        return None;
    }
    let depth = i32::from(body[8] & 0x1f);
    Some(Info {
        width: pixels_to_sp(f64::from(width)),
        height: pixels_to_sp(f64::from(height)),
        pages: 1,
        colordepth: if depth == 0 { 8 } else { depth },
        bbox: [0; 4],
    })
}

fn jpeg_info(data: &[u8]) -> Option<Info> {
    if data.len() < 4 || data[0] != 0xff || data[1] != 0xd8 {
        return None;
    }
    let mut at = 2;
    let mut found = None;
    while at < data.len() {
        if data[at] != 0xff {
            return None;
        }
        while at < data.len() && data[at] == 0xff {
            at += 1;
        }
        if at >= data.len() {
            break;
        }
        let marker = data[at];
        at += 1;
        if marker == 0xd9 {
            break;
        }
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if at + 2 > data.len() {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
        if length < 2 || at + length > data.len() {
            return None;
        }
        let body = &data[at + 2..at + length];
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            if body.len() < 6 {
                return None;
            }
            let precision = i32::from(body[0]);
            let height = u16::from_be_bytes([body[1], body[2]]);
            let width = u16::from_be_bytes([body[3], body[4]]);
            let components = body[5];
            if width == 0 || height == 0 || !matches!(components, 1 | 3 | 4) {
                return None;
            }
            found = Some((width, height, precision));
            break;
        }
        if marker == 0xda {
            break;
        }
        at += length;
    }
    let (width, height, depth) = found?;
    Some(Info {
        width: pixels_to_sp(f64::from(width)),
        height: pixels_to_sp(f64::from(height)),
        pages: 1,
        colordepth: if depth == 0 { 8 } else { depth },
        bbox: [0; 4],
    })
}

fn pdf_info(data: &[u8]) -> Option<Info> {
    let window = &data[..data.len().min(1024)];
    if !window.windows(5).any(|bytes| bytes == b"%PDF-") {
        return None;
    }
    let decompressed = pdf_object_streams(data);
    let media = media_box(data)
        .or_else(|| decompressed.iter().find_map(|stream| media_box(stream)))
        .unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let width = (media[2] - media[0]).abs();
    let height = (media[3] - media[1]).abs();
    let width = if width > 0.0 { bp_to_sp(width) } else { bp_to_sp(612.0) };
    let height = if height > 0.0 { bp_to_sp(height) } else { bp_to_sp(792.0) };
    let mut pages = 0i32;
    let mut count = 0i32;
    for source in std::iter::once(data).chain(decompressed.iter().map(Vec::as_slice)) {
        let mut at = 0;
        while at + 5 < source.len() {
            let rest = &source[at..];
            if rest.starts_with(b"/Count") {
                let mut cursor = at + 6;
                skip_pdf_space(source, &mut cursor);
                if let Some((value, end)) = parse_pdf_int(source, cursor) {
                    if value > 0 && value <= 1_000_000 {
                        count = count.max(value as i32);
                    }
                    cursor = end;
                }
                at = cursor.max(at + 6);
            } else if rest.starts_with(b"/Type") {
                let mut cursor = at + 5;
                skip_pdf_space(source, &mut cursor);
                if source.get(cursor) == Some(&b'/') {
                    cursor += 1;
                    if source[cursor..].starts_with(b"Page")
                        && source
                            .get(cursor + 4)
                            .map_or(true, |byte| !byte.is_ascii_alphanumeric())
                    {
                        pages = pages.saturating_add(1);
                    }
                    at = cursor + 4;
                } else {
                    at += 5;
                }
            } else {
                at += 1;
            }
        }
    }
    Some(Info {
        width,
        height,
        pages: pages.max(count).max(1),
        colordepth: 0,
        bbox: [
            bp_to_sp_signed(media[0]),
            bp_to_sp_signed(media[1]),
            bp_to_sp_signed(media[2]),
            bp_to_sp_signed(media[3]),
        ],
    })
}

/// Decompress PDF 1.5 object streams (`/Type /ObjStm`): page dictionaries
/// and their `/MediaBox` live inside these Flate streams.
fn pdf_object_streams(data: &[u8]) -> Vec<Vec<u8>> {
    use std::io::Read;

    let mut streams = Vec::new();
    let mut search = 0usize;
    while let Some(offset) = data[search..].windows(6).position(|window| window == b"stream") {
        let at = search + offset;
        if at > 0 && data[at - 1].is_ascii_alphabetic() {
            search = at + 6;
            continue;
        }
        let dictionary = &data[at.saturating_sub(1024)..at];
        let body = if data[at + 6..].starts_with(b"\r\n") {
            at + 8
        } else if matches!(data.get(at + 6), Some(b'\r' | b'\n')) {
            at + 7
        } else {
            at + 6
        };
        let Some(end_offset) =
            data[body..].windows(9).position(|window| window == b"endstream")
        else {
            break;
        };
        let end = body + end_offset;
        if dictionary.windows(6).any(|window| window == b"ObjStm") {
            let mut out = Vec::new();
            let decoder = flate2::read::ZlibDecoder::new(&data[body..end]);
            let mut limited = decoder.take(8 * 1024 * 1024);
            if limited.read_to_end(&mut out).is_ok() && !out.is_empty() {
                streams.push(out);
            }
        }
        search = end.saturating_add(9);
    }
    streams
}

fn skip_pdf_space(data: &[u8], at: &mut usize) {
    while let Some(&byte) = data.get(*at) {
        if byte.is_ascii_whitespace() {
            *at += 1;
        } else {
            break;
        }
    }
}

fn parse_pdf_int(data: &[u8], mut at: usize) -> Option<(i64, usize)> {
    let start = at;
    if data.get(at) == Some(&b'-') || data.get(at) == Some(&b'+') {
        at += 1;
    }
    let digits = at;
    while data.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
    }
    if at == digits {
        return None;
    }
    let text = std::str::from_utf8(&data[start..at]).ok()?;
    Some((text.parse().ok()?, at))
}

fn media_box(data: &[u8]) -> Option<[f64; 4]> {
    for key in [&b"/MediaBox"[..], &b"/CropBox"[..]] {
        let mut search = 0;
        while let Some(offset) = data[search..]
            .windows(key.len())
            .position(|window| window == key)
        {
            let mut at = search + offset + key.len();
            skip_pdf_space(data, &mut at);
            if data.get(at) == Some(&b'[') {
                at += 1;
            }
            let mut values = [0.0f64; 4];
            let mut count = 0;
            while count < 4 {
                skip_pdf_space(data, &mut at);
                if data.get(at) == Some(&b',') {
                    at += 1;
                    continue;
                }
                let Some((value, end)) = parse_pdf_number(data, at) else {
                    break;
                };
                values[count] = value;
                count += 1;
                at = end;
            }
            if count == 4
                && values.iter().all(|value| value.is_finite())
                && (values[2] - values[0]).abs() > 0.0
                && (values[3] - values[1]).abs() > 0.0
            {
                return Some(values);
            }
            search = search + offset + key.len();
        }
    }
    None
}

fn parse_pdf_number(data: &[u8], mut at: usize) -> Option<(f64, usize)> {
    let start = at;
    if matches!(data.get(at), Some(b'+' | b'-')) {
        at += 1;
    }
    let mut digit = false;
    while data.get(at).is_some_and(u8::is_ascii_digit) {
        digit = true;
        at += 1;
    }
    if data.get(at) == Some(&b'.') {
        at += 1;
        while data.get(at).is_some_and(u8::is_ascii_digit) {
            digit = true;
            at += 1;
        }
    }
    if !digit {
        return None;
    }
    let text = std::str::from_utf8(&data[start..at]).ok()?;
    Some((text.parse().ok()?, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_jpeg_headers_give_natural_sizes() {
        let png = [
            b"\x89PNG\r\n\x1a\n".as_slice(),
            &[0, 0, 0, 13],
            b"IHDR",
            &[0, 0, 0, 10, 0, 0, 0, 20, 8, 2, 0, 0, 0],
        ]
        .concat();
        let png_info = info(Kind::PNG, &png).expect("a PNG");
        assert_eq!(png_info.width, bp_to_sp(10.0));
        assert_eq!(png_info.height, bp_to_sp(20.0));
        assert_eq!(png_info.pages, 1);
        let jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x14, 0x00, 0x0a, 0x03, 0x01, 0x11,
            0x00, 0xff, 0xd9,
        ];
        let jpeg_info = info(Kind::JPEG, &jpeg).expect("a JPEG");
        assert_eq!(jpeg_info.width, bp_to_sp(10.0));
        assert_eq!(jpeg_info.height, bp_to_sp(20.0));
        assert_eq!(jpeg_info.colordepth, 8);
    }

    #[test]
    fn pdf_media_box_and_count_are_read() {
        let pdf = b"%PDF-1.4\n2 0 obj\n<< /Type /Pages /Count 3 >>\nendobj\n\
                    3 0 obj\n<< /Type/Page /MediaBox [0 0 100 50] >>\nendobj\n";
        let pdf_info = info(Kind::PDF, pdf).expect("a PDF");
        assert_eq!(pdf_info.width, bp_to_sp(100.0));
        assert_eq!(pdf_info.height, bp_to_sp(50.0));
        assert_eq!(pdf_info.pages, 3);
        assert_eq!(pdf_info.colordepth, 0);
    }

    #[test]
    fn payload_round_trip_layout_is_self_describing() {
        let bytes = encode(Kind::JPEG, 10, 20, 0, 2, b"a.jpg", b"data");
        assert!(bytes.starts_with(SPECIAL_PREFIX));
        assert_eq!(bytes[SPECIAL_PREFIX.len()], KIND_JPEG);
        let at = SPECIAL_PREFIX.len() + 1 + 16;
        assert_eq!(&bytes[at..at + 4], &5u32.to_le_bytes());
        assert_eq!(&bytes[at + 4..at + 9], b"a.jpg");
        assert_eq!(&bytes[at + 9..at + 13], &4u32.to_le_bytes());
        assert_eq!(&bytes[at + 13..], b"data");
    }
}

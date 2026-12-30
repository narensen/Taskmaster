//! Pure-Rust image preview fallback codec (PNG / PPM -> downscaled Baseline JPEG + SHA-256 hash).
//!
//! Used when the persistent Python/PIL vision worker is unavailable so `POST /api/computer/screen`
//! and `execute_action_with_capture` still return compact `<=1280px` JPEG previews and frame
//! hashes instead of multi-megabyte raw frames.

use std::sync::OnceLock;

use base64::Engine as _;
use sha2::{Digest, Sha256};

pub const PREVIEW_MAX_WIDTH: u32 = 1280;

#[derive(Debug, Clone)]
pub struct PreviewEncoded {
    pub mime: String,
    pub data: Option<String>,
    pub hash: String,
    pub unchanged: bool,
    pub out_w: u32,
    pub out_h: u32,
}

/// Preview dimensions matching `ScreenCoordSpace` and Python vision worker scaling (`<= 1280px` wide).
pub fn preview_dimensions(sw: u32, sh: u32) -> (u32, u32) {
    let sw = sw.max(1);
    let sh = sh.max(1);
    if sw > PREVIEW_MAX_WIDTH {
        let out_h = ((sh as f64) * (PREVIEW_MAX_WIDTH as f64 / sw as f64))
            .round()
            .max(1.0) as u32;
        (PREVIEW_MAX_WIDTH, out_h)
    } else {
        (sw, sh)
    }
}

/// Decode raw captured bytes (PNG or binary PPM/PGM), downscale to `<= 1280px` wide, compute a
/// stable SHA-256 frame hash, and encode Baseline JPEG (`image/jpeg`). Returns `None` only when
/// `bytes` is in an unsupported container format.
pub fn encode_preview_fallback(bytes: &[u8], since_hash: Option<&str>) -> Option<PreviewEncoded> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        let (w, h) = jpeg_dimensions(bytes)?;
        if w > 0 && h > 0 && w <= PREVIEW_MAX_WIDTH {
            let hash = sha256_short(bytes);
            if since_hash.is_some_and(|s| s == hash) {
                return Some(PreviewEncoded {
                    mime: "image/jpeg".into(),
                    data: None,
                    hash,
                    unchanged: true,
                    out_w: w,
                    out_h: h,
                });
            }
            return Some(PreviewEncoded {
                mime: "image/jpeg".into(),
                data: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                hash,
                unchanged: false,
                out_w: w,
                out_h: h,
            });
        }
        return None;
    }

    let (sw, sh, rgb) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(bytes)?
    } else if bytes.starts_with(b"P6") || bytes.starts_with(b"P5") {
        decode_pnm(bytes)?
    } else {
        return None;
    };

    let (tw, th, thumb) = resize_rgb(&rgb, sw, sh, 160, 90);
    let _ = (tw, th);
    let hash = sha256_short(&thumb);
    let (out_w, out_h) = preview_dimensions(sw, sh);
    if since_hash.is_some_and(|s| s == hash) {
        return Some(PreviewEncoded {
            mime: "image/jpeg".into(),
            data: None,
            hash,
            unchanged: true,
            out_w,
            out_h,
        });
    }

    let (_, _, scaled) = if out_w != sw || out_h != sh {
        resize_rgb(&rgb, sw, sh, out_w, out_h)
    } else {
        (sw, sh, rgb)
    };
    let jpg = encode_jpeg_rgb(&scaled, out_w, out_h, 82);
    Some(PreviewEncoded {
        mime: "image/jpeg".into(),
        data: Some(base64::engine::general_purpose::STANDARD.encode(&jpg)),
        hash,
        unchanged: false,
        out_w,
        out_h,
    })
}

pub fn sha256_short(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if matches!(marker, 0xD8 | 0xD9 | 0x00 | 0x01) || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) && seg_len >= 7 {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += seg_len;
    }
    None
}

fn decode_pnm(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut pos = 0usize;
    let magic = next_pnm_token(bytes, &mut pos)?;
    let is_rgb = match magic {
        b"P6" => true,
        b"P5" => false,
        _ => return None,
    };
    let w: u32 = std::str::from_utf8(next_pnm_token(bytes, &mut pos)?).ok()?.parse().ok()?;
    let h: u32 = std::str::from_utf8(next_pnm_token(bytes, &mut pos)?).ok()?.parse().ok()?;
    let maxval: u32 = std::str::from_utf8(next_pnm_token(bytes, &mut pos)?).ok()?.parse().ok()?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 || maxval != 255 {
        return None;
    }
    if pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    let px = (w as usize).checked_mul(h as usize)?;
    if is_rgb {
        let need = px.checked_mul(3)?;
        let raw = bytes.get(pos..pos + need)?;
        Some((w, h, raw.to_vec()))
    } else {
        let raw = bytes.get(pos..pos + px)?;
        let mut rgb = Vec::with_capacity(px * 3);
        for &g in raw {
            rgb.extend_from_slice(&[g, g, g]);
        }
        Some((w, h, rgb))
    }
}

fn next_pnm_token<'a>(bytes: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    while *pos < bytes.len() {
        if bytes[*pos] == b'#' {
            while *pos < bytes.len() && bytes[*pos] != b'\n' {
                *pos += 1;
            }
        } else if bytes[*pos].is_ascii_whitespace() {
            *pos += 1;
        } else {
            break;
        }
    }
    let start = *pos;
    while *pos < bytes.len() && !bytes[*pos].is_ascii_whitespace() && bytes[*pos] != b'#' {
        *pos += 1;
    }
    (*pos > start).then(|| &bytes[start..*pos])
}

/// Fast native 32x18 luma thumbnail directly from raw P6 PPM / P5 PGM bytes (<0.05 ms,
/// zero full-frame copy, zero `/dev/shm`, zero Python). Pixels inside `mask_rects`
/// (`[x, y, w, h]`) are zeroed so moving overlay pills/glow are ignored.
pub fn fast_luma_thumb_32x18(bytes: &[u8], mask_rects: &[[i64; 4]]) -> Option<Vec<u8>> {
    if !(bytes.starts_with(b"P6") || bytes.starts_with(b"P5")) {
        return None;
    }
    let mut pos = 0usize;
    let magic = next_pnm_token(bytes, &mut pos)?;
    let is_rgb = match magic {
        b"P6" => true,
        b"P5" => false,
        _ => return None,
    };
    let w: usize = std::str::from_utf8(next_pnm_token(bytes, &mut pos)?).ok()?.parse().ok()?;
    let h: usize = std::str::from_utf8(next_pnm_token(bytes, &mut pos)?).ok()?.parse().ok()?;
    let maxval: u32 = std::str::from_utf8(next_pnm_token(bytes, &mut pos)?).ok()?.parse().ok()?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 || maxval != 255 {
        return None;
    }
    if pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    let stride = if is_rgb { 3 } else { 1 };
    let need = w.checked_mul(h)?.checked_mul(stride)?;
    let raw = bytes.get(pos..pos + need)?;

    const TW: usize = 32;
    const TH: usize = 18;
    let mut out = Vec::with_capacity(TW * TH);
    for gy in 0..TH {
        let sy = ((gy * h + h / 2) / TH).min(h - 1);
        let sy_i = sy as i64;
        let row_off = sy * w;
        for gx in 0..TW {
            let sx = ((gx * w + w / 2) / TW).min(w - 1);
            let sx_i = sx as i64;
            let masked = mask_rects.iter().any(|&[rx, ry, rw, rh]| {
                sx_i >= rx && sx_i < rx + rw && sy_i >= ry && sy_i < ry + rh
            });
            if masked {
                out.push(0);
            } else if is_rgb {
                let off = (row_off + sx) * 3;
                let r = raw[off] as u32;
                let g = raw[off + 1] as u32;
                let b = raw[off + 2] as u32;
                out.push(((77 * r + 150 * g + 29 * b) >> 8) as u8);
            } else {
                out.push(raw[row_off + sx]);
            }
        }
    }
    Some(out)
}

pub(crate) fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut pos = 8usize;
    let mut w = 0u32;
    let mut h = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut palette: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start.checked_add(len)?;
        if data_end + 4 > bytes.len() {
            return None;
        }
        let chunk = &bytes[data_start..data_end];
        match kind {
            b"IHDR" if chunk.len() >= 13 => {
                w = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                h = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                bit_depth = chunk[8];
                color_type = chunk[9];
                interlace = chunk[12];
            }
            b"PLTE" => palette.extend_from_slice(chunk),
            b"IDAT" => idat.extend_from_slice(chunk),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }

    if w == 0 || h == 0 || w > 16384 || h > 16384 || bit_depth != 8 || interlace != 0 || idat.len() < 6 {
        return None;
    }
    let channels: usize = match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };

    // Parse zlib header (RFC 1950): CMF + FLG (+ optional 4-byte preset dict).
    let cmf = idat[0];
    let flg = idat[1];
    if (cmf & 0x0F) != 8 || !((cmf as u16) * 256 + flg as u16).is_multiple_of(31) {
        return None;
    }
    let hdr_len = if (flg & 0x20) != 0 { 6 } else { 2 };
    let deflated = idat.get(hdr_len..)?;
    let raw = inflate_deflate(deflated)?;

    let stride = (w as usize).checked_mul(channels)?;
    let row_bytes = stride + 1;
    let expected = row_bytes.checked_mul(h as usize)?;
    if raw.len() < expected {
        return None;
    }

    let mut prev_row = vec![0u8; stride];
    let mut cur_row = vec![0u8; stride];
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);

    for y in 0..h as usize {
        let scan = &raw[y * row_bytes..(y + 1) * row_bytes];
        let filter = scan[0];
        let src = &scan[1..];
        for i in 0..stride {
            let a = if i >= channels { cur_row[i - channels] } else { 0 };
            let b = prev_row[i];
            let c = if i >= channels { prev_row[i - channels] } else { 0 };
            let val = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                _ => return None,
            };
            cur_row[i] = val;
        }
        match color_type {
            0 => {
                for &g in &cur_row {
                    rgb.extend_from_slice(&[g, g, g]);
                }
            }
            2 => rgb.extend_from_slice(&cur_row),
            3 => {
                for &idx in &cur_row {
                    let off = (idx as usize) * 3;
                    if off + 2 < palette.len() {
                        rgb.extend_from_slice(&palette[off..off + 3]);
                    } else {
                        rgb.extend_from_slice(&[0, 0, 0]);
                    }
                }
            }
            4 => {
                for chunk in cur_row.chunks_exact(2) {
                    let g = chunk[0];
                    rgb.extend_from_slice(&[g, g, g]);
                }
            }
            6 => {
                for chunk in cur_row.chunks_exact(4) {
                    rgb.extend_from_slice(&[chunk[0], chunk[1], chunk[2]]);
                }
            }
            _ => return None,
        }
        std::mem::swap(&mut prev_row, &mut cur_row);
    }

    Some((w, h, rgb))
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let c = c as i32;
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, byte_pos: 0, bit_pos: 0 }
    }

    fn read_bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.byte_pos)?;
        let bit = ((byte >> self.bit_pos) & 1) as u32;
        self.bit_pos += 1;
        if self.bit_pos == 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Some(bit)
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        let mut out = 0u32;
        for i in 0..n {
            out |= self.read_bit()? << i;
        }
        Some(out)
    }

    fn align_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }

    fn read_u16_le(&mut self) -> Option<u16> {
        let b0 = *self.data.get(self.byte_pos)?;
        let b1 = *self.data.get(self.byte_pos + 1)?;
        self.byte_pos += 2;
        Some(u16::from_le_bytes([b0, b1]))
    }
}

struct HuffTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTable {
    fn from_lengths(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l as usize > 15 {
                return None;
            }
            if l > 0 {
                counts[l as usize] += 1;
            }
        }
        let mut left = 1i32;
        for &c in &counts[1..=15] {
            left = (left << 1) - (c as i32);
            if left < 0 {
                return None;
            }
        }
        let mut offs = [0u16; 16];
        for l in 1..15 {
            offs[l + 1] = offs[l] + counts[l];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                let idx = offs[len as usize] as usize;
                offs[len as usize] += 1;
                symbols[idx] = sym as u16;
            }
        }
        Some(Self { counts, symbols })
    }

    fn decode(&self, r: &mut BitReader<'_>) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for len in 1..=15 {
            code |= r.read_bit()? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self.symbols.get(index + (code - first) as usize).copied();
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn inflate_deflate(data: &[u8]) -> Option<Vec<u8>> {
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let mut r = BitReader::new(data);
    let mut out: Vec<u8> = Vec::new();
    loop {
        let bfinal = r.read_bit()?;
        let btype = r.read_bits(2)?;
        if btype == 0 {
            r.align_byte();
            let len = r.read_u16_le()? as usize;
            let nlen = r.read_u16_le()?;
            if (len as u16) != !nlen {
                return None;
            }
            let slice = r.data.get(r.byte_pos..r.byte_pos + len)?;
            out.extend_from_slice(slice);
            r.byte_pos += len;
        } else {
            let (lit_tbl, dist_tbl) = if btype == 1 {
                let mut lit_lens = vec![0u8; 288];
                lit_lens[..=143].fill(8);
                lit_lens[144..=255].fill(9);
                lit_lens[256..=279].fill(7);
                lit_lens[280..=287].fill(8);
                let dist_lens = vec![5u8; 32];
                (HuffTable::from_lengths(&lit_lens)?, HuffTable::from_lengths(&dist_lens)?)
            } else if btype == 2 {
                let hlit = r.read_bits(5)? as usize + 257;
                let hdist = r.read_bits(5)? as usize + 1;
                let hclen = r.read_bits(4)? as usize + 4;
                if hlit > 286 || hdist > 30 {
                    return None;
                }
                let mut cl_lens = [0u8; 19];
                for &idx in &CL_ORDER[..hclen] {
                    cl_lens[idx] = r.read_bits(3)? as u8;
                }
                let cl_tbl = HuffTable::from_lengths(&cl_lens)?;
                let mut all_lens = Vec::with_capacity(hlit + hdist);
                while all_lens.len() < hlit + hdist {
                    let sym = cl_tbl.decode(&mut r)? as usize;
                    if sym < 16 {
                        all_lens.push(sym as u8);
                    } else {
                        let (val, rep) = match sym {
                            16 => (*all_lens.last()?, 3 + r.read_bits(2)? as usize),
                            17 => (0u8, 3 + r.read_bits(3)? as usize),
                            18 => (0u8, 11 + r.read_bits(7)? as usize),
                            _ => return None,
                        };
                        if all_lens.len() + rep > hlit + hdist {
                            return None;
                        }
                        all_lens.resize(all_lens.len() + rep, val);
                    }
                }
                (
                    HuffTable::from_lengths(&all_lens[..hlit])?,
                    HuffTable::from_lengths(&all_lens[hlit..])?,
                )
            } else {
                return None;
            };

            loop {
                let sym = lit_tbl.decode(&mut r)? as usize;
                if sym < 256 {
                    out.push(sym as u8);
                } else if sym == 256 {
                    break;
                } else {
                    let lidx = sym.checked_sub(257)?;
                    if lidx >= LEN_BASE.len() {
                        return None;
                    }
                    let length = LEN_BASE[lidx] as usize + r.read_bits(LEN_EXTRA[lidx])? as usize;
                    let dsym = dist_tbl.decode(&mut r)? as usize;
                    if dsym >= DIST_BASE.len() {
                        return None;
                    }
                    let dist = DIST_BASE[dsym] as usize + r.read_bits(DIST_EXTRA[dsym])? as usize;
                    if dist == 0 || dist > out.len() {
                        return None;
                    }
                    for _ in 0..length {
                        let b = out[out.len() - dist];
                        out.push(b);
                    }
                }
            }
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

pub(crate) fn resize_rgb(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> (u32, u32, Vec<u8>) {
    let dw = dw.max(1);
    let dh = dh.max(1);
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 3];
    let scale_x = sw as f64 / dw as f64;
    let scale_y = sh as f64 / dh as f64;
    for y in 0..dh {
        let sy = ((y as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f64);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f64;
        for x in 0..dw {
            let sx = ((x as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f64);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f64;
            let p00 = ((y0 * sw + x0) * 3) as usize;
            let p10 = ((y0 * sw + x1) * 3) as usize;
            let p01 = ((y1 * sw + x0) * 3) as usize;
            let p11 = ((y1 * sw + x1) * 3) as usize;
            let out = ((y * dw + x) * 3) as usize;
            for c in 0..3 {
                let top = src[p00 + c] as f64 * (1.0 - fx) + src[p10 + c] as f64 * fx;
                let bot = src[p01 + c] as f64 * (1.0 - fx) + src[p11 + c] as f64 * fx;
                let val = top * (1.0 - fy) + bot * fy;
                dst[out + c] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (dw, dh, dst)
}

#[rustfmt::skip]
const ZIGZAG: [usize; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10,
    17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

#[rustfmt::skip]
const STD_LUMA_Q: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61,
    12, 12, 14, 19, 26, 58, 60, 55,
    14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77,
    24, 35, 55, 64, 81, 104, 113, 92,
    49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103, 99,
];

#[rustfmt::skip]
const STD_CHROMA_Q: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99,
    18, 21, 26, 66, 99, 99, 99, 99,
    24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
];

const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
#[rustfmt::skip]
const AC_LUMA_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119];
#[rustfmt::skip]
const AC_CHROMA_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

fn build_huff_lut(bits: &[u8; 16], vals: &[u8]) -> [(u16, u8); 256] {
    let mut lut = [(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut k = 0usize;
    for (i, &count) in bits.iter().enumerate() {
        let len = (i + 1) as u8;
        for _ in 0..count {
            lut[vals[k] as usize] = (code, len);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    lut
}

fn scale_quant(base: &[u8; 64], quality: u32) -> [u8; 64] {
    let q = quality.clamp(1, 100);
    let scale = if q < 50 { 5000 / q } else { 200 - q * 2 };
    let mut out = [0u8; 64];
    for i in 0..64 {
        let val = ((base[i] as u32 * scale + 50) / 100).clamp(1, 255);
        out[i] = val as u8;
    }
    out
}

fn bit_length(val: i32) -> (u8, u16) {
    if val == 0 {
        return (0, 0);
    }
    let abs = val.unsigned_abs();
    let n = (32 - abs.leading_zeros()) as u8;
    let bits = if val > 0 { abs as u16 } else { (abs ^ ((1u32 << n) - 1)) as u16 };
    (n, bits)
}

struct JpegWriter {
    buf: Vec<u8>,
    acc: u32,
    bits: u8,
}

impl JpegWriter {
    fn new(cap: usize) -> Self {
        Self { buf: Vec::with_capacity(cap), acc: 0, bits: 0 }
    }

    fn write_bits(&mut self, code: u16, len: u8) {
        self.acc = (self.acc << len) | (code as u32 & ((1u32 << len) - 1));
        self.bits += len;
        while self.bits >= 8 {
            self.bits -= 8;
            let b = ((self.acc >> self.bits) & 0xFF) as u8;
            self.buf.push(b);
            if b == 0xFF {
                self.buf.push(0x00);
            }
        }
    }

    fn flush_scan(&mut self) {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            self.write_bits((1u16 << pad) - 1, pad);
        }
    }
}

fn dct_cos_table() -> &'static [f64; 64] {
    static TABLE: OnceLock<[f64; 64]> = OnceLock::new();
    TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let u = i / 8;
            let x = (i % 8) as f64;
            let cu = if u == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
            0.5 * cu * (((2.0 * x + 1.0) * (u as f64) * std::f64::consts::PI) / 16.0).cos()
        })
    })
}

fn fdct_quant(block: &[f64; 64], quant_zz: &[f64; 64]) -> [i32; 64] {
    let c_table = dct_cos_table();
    let mut tmp = [0.0f64; 64];
    let mut dct = [0.0f64; 64];
    for r in 0..8 {
        let row = r * 8;
        for u in 0..8 {
            let cu = u * 8;
            let mut sum = 0.0;
            for x in 0..8 {
                sum += block[row + x] * c_table[cu + x];
            }
            tmp[row + u] = sum;
        }
    }
    for v in 0..8 {
        let cv = v * 8;
        for u in 0..8 {
            let mut sum = 0.0;
            for y in 0..8 {
                sum += tmp[y * 8 + u] * c_table[cv + y];
            }
            dct[cv + u] = sum;
        }
    }
    let mut out = [0i32; 64];
    for i in 0..64 {
        out[i] = (dct[ZIGZAG[i]] / quant_zz[i]).round() as i32;
    }
    out
}

fn encode_block(
    jw: &mut JpegWriter,
    zz: &[i32; 64],
    prev_dc: i32,
    dc_lut: &[(u16, u8); 256],
    ac_lut: &[(u16, u8); 256],
) -> i32 {
    let diff = zz[0] - prev_dc;
    let (dc_cat, dc_bits) = bit_length(diff);
    let (dc_code, dc_len) = dc_lut[dc_cat as usize];
    jw.write_bits(dc_code, dc_len);
    if dc_cat > 0 {
        jw.write_bits(dc_bits, dc_cat);
    }

    let mut last_nz = 63usize;
    while last_nz > 0 && zz[last_nz] == 0 {
        last_nz -= 1;
    }
    if last_nz == 0 {
        let (eob_c, eob_l) = ac_lut[0x00];
        jw.write_bits(eob_c, eob_l);
        return zz[0];
    }
    let mut i = 1usize;
    while i <= last_nz {
        let mut zeros = 0u8;
        while zz[i] == 0 {
            zeros += 1;
            i += 1;
            if zeros == 16 {
                let (zrl_c, zrl_l) = ac_lut[0xF0];
                jw.write_bits(zrl_c, zrl_l);
                zeros = 0;
            }
        }
        let (cat, bits) = bit_length(zz[i]);
        let sym = (zeros << 4) | cat;
        let (ac_c, ac_l) = ac_lut[sym as usize];
        jw.write_bits(ac_c, ac_l);
        jw.write_bits(bits, cat);
        i += 1;
    }
    if last_nz < 63 {
        let (eob_c, eob_l) = ac_lut[0x00];
        jw.write_bits(eob_c, eob_l);
    }
    zz[0]
}

/// Encode tightly packed RGB24 pixels as a Baseline DCT `image/jpeg` (4:4:4 sampling).
pub fn encode_jpeg_rgb(rgb: &[u8], w: u32, h: u32, quality: u32) -> Vec<u8> {
    let q_luma = scale_quant(&STD_LUMA_Q, quality);
    let q_chroma = scale_quant(&STD_CHROMA_Q, quality);
    let mut q_luma_zz = [0.0f64; 64];
    let mut q_chroma_zz = [0.0f64; 64];
    for i in 0..64 {
        q_luma_zz[i] = q_luma[ZIGZAG[i]] as f64;
        q_chroma_zz[i] = q_chroma[ZIGZAG[i]] as f64;
    }
    let dc_luma = build_huff_lut(&DC_LUMA_BITS, &DC_LUMA_VALS);
    let dc_chroma = build_huff_lut(&DC_CHROMA_BITS, &DC_CHROMA_VALS);
    let ac_luma = build_huff_lut(&AC_LUMA_BITS, &AC_LUMA_VALS);
    let ac_chroma = build_huff_lut(&AC_CHROMA_BITS, &AC_CHROMA_VALS);

    let mut jw = JpegWriter::new((w as usize * h as usize) / 4);
    // SOI + APP0 (JFIF 1.1)
    jw.buf.extend_from_slice(&[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00,
    ]);
    // DQT
    let write_dqt = |buf: &mut Vec<u8>, id: u8, table: &[u8; 64]| {
        buf.extend_from_slice(&[0xFF, 0xDB, 0x00, 67, id]);
        for &idx in &ZIGZAG {
            buf.push(table[idx]);
        }
    };
    write_dqt(&mut jw.buf, 0, &q_luma);
    write_dqt(&mut jw.buf, 1, &q_chroma);

    // SOF0 (Baseline DCT, 3 components, 1x1 sampling)
    jw.buf.extend_from_slice(&[0xFF, 0xC0, 0x00, 17, 8]);
    jw.buf.extend_from_slice(&(h as u16).to_be_bytes());
    jw.buf.extend_from_slice(&(w as u16).to_be_bytes());
    jw.buf.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);

    // DHT
    let write_dht = |buf: &mut Vec<u8>, info: u8, bits: &[u8; 16], vals: &[u8]| {
        let len = (2 + 1 + 16 + vals.len()) as u16;
        buf.extend_from_slice(&[0xFF, 0xC4]);
        buf.extend_from_slice(&len.to_be_bytes());
        buf.push(info);
        buf.extend_from_slice(bits);
        buf.extend_from_slice(vals);
    };
    write_dht(&mut jw.buf, 0x00, &DC_LUMA_BITS, &DC_LUMA_VALS);
    write_dht(&mut jw.buf, 0x10, &AC_LUMA_BITS, &AC_LUMA_VALS);
    write_dht(&mut jw.buf, 0x01, &DC_CHROMA_BITS, &DC_CHROMA_VALS);
    write_dht(&mut jw.buf, 0x11, &AC_CHROMA_BITS, &AC_CHROMA_VALS);

    // SOS
    jw.buf.extend_from_slice(&[0xFF, 0xDA, 0x00, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);

    let mut prev_y = 0i32;
    let mut prev_cb = 0i32;
    let mut prev_cr = 0i32;
    let mut by = 0u32;
    while by < h {
        let mut bx = 0u32;
        while bx < w {
            let mut blk_y = [0.0f64; 64];
            let mut blk_cb = [0.0f64; 64];
            let mut blk_cr = [0.0f64; 64];
            for dy in 0..8u32 {
                let py = (by + dy).min(h - 1);
                for dx in 0..8u32 {
                    let px = (bx + dx).min(w - 1);
                    let off = ((py * w + px) * 3) as usize;
                    let r = rgb[off] as f64;
                    let g = rgb[off + 1] as f64;
                    let b = rgb[off + 2] as f64;
                    let idx = (dy * 8 + dx) as usize;
                    blk_y[idx] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    blk_cb[idx] = -0.168736 * r - 0.331264 * g + 0.5 * b;
                    blk_cr[idx] = 0.5 * r - 0.418688 * g - 0.081312 * b;
                }
            }
            let zz_y = fdct_quant(&blk_y, &q_luma_zz);
            let zz_cb = fdct_quant(&blk_cb, &q_chroma_zz);
            let zz_cr = fdct_quant(&blk_cr, &q_chroma_zz);
            prev_y = encode_block(&mut jw, &zz_y, prev_y, &dc_luma, &ac_luma);
            prev_cb = encode_block(&mut jw, &zz_cb, prev_cb, &dc_chroma, &ac_chroma);
            prev_cr = encode_block(&mut jw, &zz_cr, prev_cr, &dc_chroma, &ac_chroma);
            bx += 8;
        }
        by += 8;
    }
    jw.flush_scan();
    jw.buf.extend_from_slice(&[0xFF, 0xD9]);
    jw.buf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_ppm(w: u32, h: u32) -> Vec<u8> {
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        out.reserve((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                out.push(((x * 255) / w.max(1)) as u8);
                out.push(((y * 255) / h.max(1)) as u8);
                out.push(64);
            }
        }
        out
    }

    #[test]
    fn fallback_downscales_ppm_to_1280px_jpeg_with_since_hash() {
        let ppm = synthetic_ppm(1920, 1080);
        let first = encode_preview_fallback(&ppm, None).expect("fallback encodes 1920x1080 PPM");
        assert_eq!(first.mime, "image/jpeg");
        assert_eq!((first.out_w, first.out_h), (1280, 720));
        assert!(!first.unchanged);
        assert!(!first.hash.is_empty());
        let jpg = base64::engine::general_purpose::STANDARD
            .decode(first.data.as_deref().unwrap())
            .unwrap();
        assert_eq!(&jpg[..2], b"\xFF\xD8");
        assert_eq!(&jpg[jpg.len() - 2..], b"\xFF\xD9");
        assert_eq!(jpeg_dimensions(&jpg), Some((1280, 720)));

        // Identical frame with since_hash returns unchanged with no image bytes.
        let second = encode_preview_fallback(&ppm, Some(&first.hash)).unwrap();
        assert!(second.unchanged);
        assert!(second.data.is_none());
        assert_eq!(second.hash, first.hash);
    }

    #[test]
    fn fallback_decodes_and_downscales_compressed_png_without_python() {
        let out = std::process::Command::new("python3")
            .args([
                "-c",
                "import base64, io; from PIL import Image; \
                 im = Image.new('RGBA', (1920, 1080), (40, 120, 210, 255)); \
                 buf = io.BytesIO(); im.save(buf, format='PNG'); \
                 print(base64.b64encode(buf.getvalue()).decode())",
            ])
            .output();
        let Ok(out) = out else { return };
        if !out.status.success() {
            return;
        }
        let png = base64::engine::general_purpose::STANDARD
            .decode(String::from_utf8_lossy(&out.stdout).trim())
            .unwrap();
        let encoded = encode_preview_fallback(&png, None).expect("pure-Rust fallback decodes PNG");
        assert_eq!(encoded.mime, "image/jpeg");
        assert_eq!((encoded.out_w, encoded.out_h), (1280, 720));
        let jpg = base64::engine::general_purpose::STANDARD
            .decode(encoded.data.as_deref().unwrap())
            .unwrap();
        assert_eq!(jpeg_dimensions(&jpg), Some((1280, 720)));

        // Verify Pillow itself decodes the generated JPEG cleanly at 1280x720.
        let check = std::process::Command::new("python3")
            .args([
                "-c",
                "import io, sys; from PIL import Image; \
                 im = Image.open(io.BytesIO(sys.stdin.buffer.read())); \
                 assert im.size == (1280, 720), im.size; \
                 px = im.getpixel((640, 360)); \
                 assert abs(px[0] - 40) < 12 and abs(px[1] - 120) < 12 and abs(px[2] - 210) < 12, px",
            ])
            .stdin(std::process::Stdio::piped())
            .spawn();
        if let Ok(mut child) = check {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(&jpg).unwrap();
            assert!(child.wait().unwrap().success(), "PIL failed to decode fallback JPEG");
        }
    }

    #[test]
    fn fallback_rejects_zero_dimension_or_corrupt_jpeg() {
        let zero_dim_jpeg = [
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x11, 0x00, // SOF0 0x0
            0xFF, 0xD9, // EOI
        ];
        assert!(jpeg_dimensions(&zero_dim_jpeg).is_none());
        assert!(encode_preview_fallback(&zero_dim_jpeg, None).is_none());
        assert!(encode_preview_fallback(&[0xFF, 0xD8, 0xFF, 0xD9], None).is_none());
    }
}

use fearless_simd::{dispatch, prelude::*, u8x16, u8x32, Level, Simd};

use crate::colors::{
    ColorPalette, COLOR_DEL, COLOR_GRADIENT_ASCII_NONPRINTABLE, COLOR_GRADIENT_ASCII_PRINTABLE,
    COLOR_GRADIENT_NONASCII, COLOR_NULL_RGB, COLOR_RESET_BYTES, CP1047, CP437,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Base {
    Binary,
    Octal,
    Decimal,
    Hexadecimal,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum CharacterTable {
    #[default]
    Default,
    Ascii,
    CP1047,
    CP437,
    Braille,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ColorScheme {
    #[default]
    Default,
    Gradient,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Endianness {
    Little,
    #[default]
    Big,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum BorderStyle {
    #[default]
    Unicode,
    Ascii,
    None,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Squeezer {
    Print,
    Delete,
    Ignore,
    Disabled,
}

#[derive(Copy, Clone)]
pub struct FormatConfig {
    pub show_color: bool,
    pub show_char_panel: bool,
    pub show_position_panel: bool,
    pub border_style: BorderStyle,
    pub use_squeeze: bool,
    pub panels: u64,
    pub group_size: u8,
    pub base: Base,
    pub endianness: Endianness,
    pub character_table: CharacterTable,
    pub color_scheme: ColorScheme,
    pub palette: ColorPalette,
}

impl FormatConfig {
    #[inline(always)]
    pub fn base_digits(&self) -> usize {
        match self.base {
            Base::Binary => 8,
            Base::Octal => 3,
            Base::Decimal => 3,
            Base::Hexadecimal => 2,
        }
    }

    #[inline(always)]
    pub fn panel_sz(&self) -> usize {
        let group_sz = self.base_digits() * self.group_size as usize + 1;
        let group_per_panel = 8 / self.group_size as usize;
        1 + group_sz * group_per_panel
    }

    #[inline(always)]
    pub fn line_bytes(&self) -> usize {
        (8 * self.panels) as usize
    }

    #[inline(always)]
    pub fn is_fast_default(&self) -> bool {
        self.panels == 2
            && self.group_size == 1
            && self.base == Base::Hexadecimal
            && self.border_style == BorderStyle::Unicode
            && self.show_position_panel
            && self.show_char_panel
            && self.character_table == CharacterTable::Default
            && self.color_scheme == ColorScheme::Default
            && (!self.show_color || self.palette.all_short)
    }

    /// Conservative upper bound on output bytes per input line.
    pub fn max_bytes_per_line(&self) -> usize {
        if self.is_fast_default() {
            return if self.show_color { 352 } else { 144 };
        }
        let panels = self.panels as usize;
        let color_overhead = if self.show_color { 20 } else { 0 };
        let pos = 32 + color_overhead * 2;
        let hex = panels * (self.panel_sz() + 4 + 8 * color_overhead + color_overhead);
        let ch = if self.show_char_panel {
            panels * (8 * (4 + color_overhead) + color_overhead + 4)
        } else {
            0
        };
        pos + hex + ch + 16
    }
}

/// 2-byte ASCII hex pairs for bytes 0x00..=0xff.
pub const HEX_PAIR: [[u8; 2]; 256] = {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut tbl = [[0u8; 2]; 256];
    let mut i = 0usize;
    while i < 256 {
        tbl[i] = [DIGITS[i >> 4], DIGITS[i & 0x0f]];
        i += 1;
    }
    tbl
};

/// UTF-8 bytes + length for CharacterTable::Default.
pub const CHAR_DEFAULT_BYTES: [[u8; 4]; 256] = {
    let mut tbl = [[0u8; 4]; 256];
    let null_ch = [0xE2, 0x8B, 0x84, 3]; // '⋄'
    let other_ch = [0xE2, 0x80, 0xA2, 3]; // '•'
    let nonascii_ch = [0xC3, 0x97, 0, 2]; // '×'

    let mut i = 0usize;
    while i < 256 {
        let b = i as u8;
        tbl[i] = if b == 0x00 {
            null_ch
        } else if b >= 0x21 && b <= 0x7e {
            [b, 0, 0, 1]
        } else if b == 0x20 {
            [b' ', 0, 0, 1]
        } else if b == 0x09 || b == 0x0a || b == 0x0c || b == 0x0d {
            [b'_', 0, 0, 1]
        } else if b < 0x80 {
            other_ch
        } else {
            nonascii_ch
        };
        i += 1;
    }
    tbl
};

const U_OUTER: &[u8] = "│".as_bytes(); // 3 bytes: E2 94 82
const U_INNER: &[u8] = "┊".as_bytes(); // 3 bytes: E2 94 8A
const U_OUTER_NL: &[u8] = "│\n".as_bytes(); // 4 bytes
const RESET_SPACE_INNER: &[u8] = b"\x1b[39m \xe2\x94\x8a"; // 9 bytes
const RESET_SPACE_OUTER: &[u8] = b"\x1b[39m \xe2\x94\x82"; // 9 bytes
const RESET_INNER: &[u8] = b"\x1b[39m\xe2\x94\x8a"; // 8 bytes
const RESET_OUTER: &[u8] = b"\x1b[39m\xe2\x94\x82"; // 8 bytes
const RESET_OUTER_NL: &[u8] = b"\x1b[39m\xe2\x94\x82\n"; // 9 bytes

#[inline(always)]
pub fn outer_sep_bytes(style: BorderStyle) -> &'static [u8] {
    match style {
        BorderStyle::Unicode => U_OUTER,
        BorderStyle::Ascii => b"|",
        BorderStyle::None => b" ",
    }
}

#[inline(always)]
pub fn inner_sep_bytes(style: BorderStyle) -> &'static [u8] {
    match style {
        BorderStyle::Unicode => U_INNER,
        BorderStyle::Ascii => b"|",
        BorderStyle::None => b" ",
    }
}

#[inline(always)]
fn put_slice(out: &mut [u8], pos: &mut usize, src: &[u8]) {
    let end = *pos + src.len();
    out[*pos..end].copy_from_slice(src);
    *pos = end;
}

#[inline(always)]
fn put_repeat(out: &mut [u8], pos: &mut usize, s: &[u8], count: usize) {
    if s.len() == 1 {
        let end = *pos + count;
        out[*pos..end].fill(s[0]);
        *pos = end;
    } else {
        for _ in 0..count {
            put_slice(out, pos, s);
        }
    }
}

#[inline(always)]
fn write_offset_hex(out: &mut [u8], pos: &mut usize, val: u64) {
    if val <= 0xFFFF_FFFF {
        let v = val as u32;
        let p0 = HEX_PAIR[((v >> 24) & 0xFF) as usize];
        let p1 = HEX_PAIR[((v >> 16) & 0xFF) as usize];
        let p2 = HEX_PAIR[((v >> 8) & 0xFF) as usize];
        let p3 = HEX_PAIR[(v & 0xFF) as usize];
        let arr = [p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]];
        put_slice(out, pos, &arr);
    } else {
        let bytes = val.to_be_bytes();
        let mut i = 0;
        while bytes[i] == 0 && i < 4 {
            i += 1;
        }
        while i < 8 {
            put_slice(out, pos, &HEX_PAIR[bytes[i] as usize]);
            i += 1;
        }
    }
}

pub fn format_border(cfg: &FormatConfig, is_header: bool, out: &mut [u8]) -> usize {
    let (l, h, c, r): (&[u8], &[u8], &[u8], &[u8]) = match (cfg.border_style, is_header) {
        (BorderStyle::Unicode, true) => (
            "┌".as_bytes(),
            "─".as_bytes(),
            "┬".as_bytes(),
            "┐".as_bytes(),
        ),
        (BorderStyle::Unicode, false) => (
            "└".as_bytes(),
            "─".as_bytes(),
            "┴".as_bytes(),
            "┘".as_bytes(),
        ),
        (BorderStyle::Ascii, _) => (b"+", b"-", b"+", b"+"),
        (BorderStyle::None, _) => return 0,
    };

    let mut pos = 0usize;
    let panel_sz = cfg.panel_sz();
    let panels = cfg.panels as usize;

    if cfg.show_position_panel {
        put_slice(out, &mut pos, l);
        put_repeat(out, &mut pos, h, 8);
        put_slice(out, &mut pos, c);
    } else {
        put_slice(out, &mut pos, l);
    }

    for _ in 0..panels.saturating_sub(1) {
        put_repeat(out, &mut pos, h, panel_sz);
        put_slice(out, &mut pos, c);
    }
    put_repeat(out, &mut pos, h, panel_sz);
    if cfg.show_char_panel {
        put_slice(out, &mut pos, c);
        for _ in 0..panels.saturating_sub(1) {
            put_repeat(out, &mut pos, h, 8);
            put_slice(out, &mut pos, c);
        }
        put_repeat(out, &mut pos, h, 8);
    }
    put_slice(out, &mut pos, r);
    out[pos] = b'\n';
    pos += 1;
    pos
}

pub fn format_empty(cfg: &FormatConfig, out: &mut [u8]) -> usize {
    let mut cfg2 = *cfg;
    cfg2.base = Base::Hexadecimal;
    let mut pos = format_border(&cfg2, true, out);
    let panel_sz = cfg2.panel_sz();

    if cfg2.show_position_panel {
        put_slice(out, &mut pos, U_OUTER);
        put_repeat(out, &mut pos, b" ", 8);
    }
    put_slice(out, &mut pos, U_OUTER);
    out[pos] = b' ';
    pos += 1;
    put_slice(out, &mut pos, b"No content");
    let pad1 = (panel_sz - 1).saturating_sub(10);
    put_repeat(out, &mut pos, b" ", pad1);
    put_slice(out, &mut pos, U_OUTER);
    put_repeat(out, &mut pos, b" ", panel_sz);
    put_slice(out, &mut pos, U_OUTER);
    if cfg2.show_char_panel {
        put_repeat(out, &mut pos, b" ", 8);
        put_slice(out, &mut pos, U_OUTER);
        put_repeat(out, &mut pos, b" ", 8);
        put_slice(out, &mut pos, U_OUTER);
    }
    out[pos] = b'\n';
    pos += 1;
    pos += format_border(&cfg2, false, &mut out[pos..]);
    pos
}

/// Checks if all bytes in `slice` equal `val` using word-sized comparisons.
#[inline(always)]
pub fn is_all_byte(slice: &[u8], val: u8) -> bool {
    let pat = u64::from_ne_bytes([val; 8]);
    let mut chunks = slice.chunks_exact(8);
    for c in &mut chunks {
        if u64::from_ne_bytes(c.try_into().unwrap()) != pat {
            return false;
        }
    }
    chunks.remainder().iter().all(|&b| b == val)
}

/// O(1) exact squeezer state at `offset` (multiple of `line_len`) inside `full_data`.
pub fn compute_squeezer_state_at(
    full_data: &[u8],
    offset: usize,
    line_len: usize,
    use_squeeze: bool,
) -> (Squeezer, u8) {
    if !use_squeeze {
        return (Squeezer::Disabled, 0);
    }
    if offset < line_len {
        return (Squeezer::Ignore, 0);
    }
    let prev1 = &full_data[offset - line_len..offset];
    let b = prev1[0];
    if !is_all_byte(prev1, b) {
        return (Squeezer::Ignore, 0);
    }
    if offset >= 2 * line_len {
        let prev2 = &full_data[offset - 2 * line_len..offset - line_len];
        if is_all_byte(prev2, b) {
            return (Squeezer::Delete, b);
        }
    }
    (Squeezer::Print, b)
}

/// Safe, portable SIMD scanner using `fearless_simd`:
/// skips leading `line_len`-byte uniform lines equal to `val` at 128 bytes/iter.
#[inline(always)]
fn skip_uniform_lines_simd<S: Simd>(simd: S, data: &[u8], val: u8, line_len: usize) -> usize {
    let v = u8x32::splat(simd, val);
    let len = data.len();
    let mut pos = 0usize;

    while pos + 128 <= len {
        let c0 = u8x32::from_slice(simd, &data[pos..pos + 32]).simd_eq(v);
        let c1 = u8x32::from_slice(simd, &data[pos + 32..pos + 64]).simd_eq(v);
        let c2 = u8x32::from_slice(simd, &data[pos + 64..pos + 96]).simd_eq(v);
        let c3 = u8x32::from_slice(simd, &data[pos + 96..pos + 128]).simd_eq(v);
        if (c0 & c1 & c2 & c3).to_bitmask() != 0xFFFF_FFFF {
            break;
        }
        pos += 128;
    }

    while pos + 32 <= len {
        if u8x32::from_slice(simd, &data[pos..pos + 32])
            .simd_eq(v)
            .to_bitmask()
            != 0xFFFF_FFFF
        {
            break;
        }
        pos += 32;
    }

    let mut aligned = (pos / line_len) * line_len;
    while aligned + line_len <= len {
        if !is_all_byte(&data[aligned..aligned + line_len], val) {
            break;
        }
        aligned += line_len;
    }
    aligned
}

#[cfg(target_arch = "x86_64")]
fearless_simd::kernel!(
    #[inline]
    fn expand_hex_16_avx2(avx2: Avx2, line: [u8; 16]) -> ([u8; 25], [u8; 25]) {
        use core::arch::x86_64::*;

        let hex_lut: __m128i = u8x16::from_slice(avx2, b"0123456789abcdef").into();
        let mask_0f = _mm_set1_epi8(0x0f);
        let shuf_a = _mm_setr_epi8(-1, 0, 1, -1, 2, 3, -1, 4, 5, -1, 6, 7, -1, 8, 9, -1);
        let space_a = _mm_setr_epi8(
            0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20,
        );
        let shuf_b = _mm_setr_epi8(10, 11, -1, 12, 13, -1, 14, 15, -1, -1, -1, -1, -1, -1, -1, -1);
        let space_b = _mm_setr_epi8(0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0);

        let v: __m128i = u8x16::from_slice(avx2, &line).into();
        let hi_nib = _mm_and_si128(_mm_srli_epi16(v, 4), mask_0f);
        let lo_nib = _mm_and_si128(v, mask_0f);
        let hi_hex = _mm_shuffle_epi8(hex_lut, hi_nib);
        let lo_hex = _mm_shuffle_epi8(hex_lut, lo_nib);

        let h0 = _mm_unpacklo_epi8(hi_hex, lo_hex);
        let p0a_v: u8x16<_> = _mm_or_si128(_mm_shuffle_epi8(h0, shuf_a), space_a).simd_into(avx2);
        let p0b_v: u8x16<_> = _mm_or_si128(_mm_shuffle_epi8(h0, shuf_b), space_b).simd_into(avx2);
        let p0a: [u8; 16] = p0a_v.into();
        let p0b: [u8; 16] = p0b_v.into();

        let h1 = _mm_unpackhi_epi8(hi_hex, lo_hex);
        let p1a_v: u8x16<_> = _mm_or_si128(_mm_shuffle_epi8(h1, shuf_a), space_a).simd_into(avx2);
        let p1b_v: u8x16<_> = _mm_or_si128(_mm_shuffle_epi8(h1, shuf_b), space_b).simd_into(avx2);
        let p1a: [u8; 16] = p1a_v.into();
        let p1b: [u8; 16] = p1b_v.into();

        let mut out0 = [0u8; 25];
        out0[..16].copy_from_slice(&p0a);
        out0[16..25].copy_from_slice(&p0b[..9]);

        let mut out1 = [0u8; 25];
        out1[..16].copy_from_slice(&p1a);
        out1[16..25].copy_from_slice(&p1b[..9]);

        (out0, out1)
    }
);

#[inline(always)]
fn expand_hex_8_scalar(bytes: &[u8]) -> [u8; 25] {
    let mut out = [b' '; 25];
    for i in 0..8 {
        let pair = HEX_PAIR[bytes[i] as usize];
        let o = i * 3 + 1;
        out[o] = pair[0];
        out[o + 1] = pair[1];
    }
    out
}

#[inline(always)]
fn write_fast_squeeze_line(out: &mut [u8], pos: &mut usize, cfg: &FormatConfig) {
    if !cfg.show_color {
        const SQUEEZE_PLAIN: &[u8] =
            "│*       │                         ┊                         │        ┊        │\n"
                .as_bytes();
        put_slice(out, pos, SQUEEZE_PLAIN);
    } else {
        put_slice(out, pos, U_OUTER);
        put_slice(out, pos, cfg.palette.offset.as_slice());
        out[*pos] = b'*';
        *pos += 1;
        put_slice(out, pos, COLOR_RESET_BYTES);
        put_repeat(out, pos, b" ", 7);
        put_slice(out, pos, U_OUTER);
        put_repeat(out, pos, b" ", 24);
        put_slice(out, pos, RESET_SPACE_INNER);
        put_repeat(out, pos, b" ", 24);
        put_slice(out, pos, RESET_SPACE_OUTER);
        put_repeat(out, pos, b" ", 8);
        put_slice(out, pos, RESET_INNER);
        put_repeat(out, pos, b" ", 8);
        put_slice(out, pos, RESET_OUTER_NL);
    }
}

pub struct PackedColorTables {
    pub all_five: bool,
    pub hex_col: [[u8; 8]; 256],
    pub hex_pln: [[u8; 8]; 256],
    pub chr_col: [[u8; 8]; 256],
    pub chr_pln: [[u8; 8]; 256],
    pub chr_len: [u8; 256],
}

impl PackedColorTables {
    pub fn build(cfg: &FormatConfig) -> Self {
        let mut all_five = cfg.show_color && cfg.is_fast_default();
        if all_five {
            for i in 0..5 {
                let l = cfg.palette.seq_len[i];
                if l != 0 && l != 5 {
                    all_five = false;
                }
            }
        }
        let mut hex_col = [[0u8; 8]; 256];
        let mut hex_pln = [[0u8; 8]; 256];
        let mut chr_col = [[0u8; 8]; 256];
        let mut chr_pln = [[0u8; 8]; 256];
        let mut chr_len = [0u8; 256];
        if all_five {
            for b in 0..256 {
                let cid = cfg.palette.byte_id[b] as usize;
                let esc = cfg.palette.seqs[cid].bytes;
                let hp = HEX_PAIR[b];
                hex_col[b] = [b' ', esc[0], esc[1], esc[2], esc[3], esc[4], hp[0], hp[1]];
                hex_pln[b] = [b' ', hp[0], hp[1], 0, 0, 0, 0, 0];
                let ce = CHAR_DEFAULT_BYTES[b];
                chr_col[b] = [esc[0], esc[1], esc[2], esc[3], esc[4], ce[0], ce[1], ce[2]];
                chr_pln[b] = [ce[0], ce[1], ce[2], 0, 0, 0, 0, 0];
                chr_len[b] = ce[3];
            }
        }
        Self {
            all_five,
            hex_col,
            hex_pln,
            chr_col,
            chr_pln,
            chr_len,
        }
    }
}

/// Safe `fearless_simd` fast path for default 2-panel hex Unicode `--color=never`.
#[inline(always)]
fn format_chunk_fast_never_simd<S: Simd>(
    simd: S,
    level: Level,
    input: &[u8],
    base_offset: u64,
    cfg: &FormatConfig,
    mut squeezer: Squeezer,
    mut squeeze_byte: u8,
    out: &mut [u8],
) -> (usize, Squeezer, u8) {
    let full_len = input.len() & !15;
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;

    let lo_print = u8x16::splat(simd, 0x20);
    let hi_print = u8x16::splat(simd, 0x7e);

    #[cfg(target_arch = "x86_64")]
    let avx2_token = level.as_avx2();
    #[cfg(not(target_arch = "x86_64"))]
    let _ = level;

    while in_pos < full_len {
        if squeezer == Squeezer::Delete {
            let skipped = skip_uniform_lines_simd(simd, &input[in_pos..full_len], squeeze_byte, 16);
            in_pos += skipped;
            if in_pos >= full_len {
                break;
            }
            squeezer = Squeezer::Ignore;
        }

        let line: [u8; 16] = input[in_pos..in_pos + 16].try_into().unwrap();
        let lo64 = u64::from_ne_bytes(line[0..8].try_into().unwrap());
        let hi64 = u64::from_ne_bytes(line[8..16].try_into().unwrap());

        if squeezer == Squeezer::Print {
            let pat = u64::from_ne_bytes([squeeze_byte; 8]);
            if lo64 == pat && hi64 == pat {
                write_fast_squeeze_line(out, &mut out_pos, cfg);
                squeezer = Squeezer::Delete;
                in_pos += 16;
                continue;
            } else {
                squeezer = Squeezer::Ignore;
            }
        }

        // Write into a bounded per-line slice so LLVM proves bounds checks away
        let dst = &mut out[out_pos..out_pos + 144];
        let mut lp = 0usize;

        put_slice(dst, &mut lp, U_OUTER);
        write_offset_hex(dst, &mut lp, base_offset + in_pos as u64);
        put_slice(dst, &mut lp, U_OUTER);

        #[cfg(target_arch = "x86_64")]
        let (p0, p1) = if let Some(avx2) = avx2_token {
            expand_hex_16_avx2(avx2, line)
        } else {
            (expand_hex_8_scalar(&line[0..8]), expand_hex_8_scalar(&line[8..16]))
        };
        #[cfg(not(target_arch = "x86_64"))]
        let (p0, p1) = (
            expand_hex_8_scalar(&line[0..8]),
            expand_hex_8_scalar(&line[8..16]),
        );

        put_slice(dst, &mut lp, &p0);
        put_slice(dst, &mut lp, U_INNER);
        put_slice(dst, &mut lp, &p1);
        put_slice(dst, &mut lp, U_OUTER);

        let v = u8x16::from_slice(simd, &line);
        if (v.simd_ge(lo_print) & v.simd_le(hi_print)).to_bitmask() == 0xFFFF {
            put_slice(dst, &mut lp, &line[0..8]);
            put_slice(dst, &mut lp, U_INNER);
            put_slice(dst, &mut lp, &line[8..16]);
        } else {
            for &b in &line[0..8] {
                let e = CHAR_DEFAULT_BYTES[b as usize];
                dst[lp..lp + 4].copy_from_slice(&e);
                lp += e[3] as usize;
            }
            put_slice(dst, &mut lp, U_INNER);
            for &b in &line[8..16] {
                let e = CHAR_DEFAULT_BYTES[b as usize];
                dst[lp..lp + 4].copy_from_slice(&e);
                lp += e[3] as usize;
            }
        }

        put_slice(dst, &mut lp, U_OUTER_NL);
        out_pos += lp;

        if squeezer != Squeezer::Disabled {
            let b0 = line[0];
            let pat = u64::from_ne_bytes([b0; 8]);
            if lo64 == pat && hi64 == pat {
                squeezer = Squeezer::Print;
                squeeze_byte = b0;
            }
        }

        in_pos += 16;
    }

    (out_pos, squeezer, squeeze_byte)
}

/// Safe `fearless_simd` fast path for default 2-panel hex Unicode `--color=always`.
#[inline(always)]
fn format_chunk_fast_color_simd<S: Simd>(
    simd: S,
    level: Level,
    input: &[u8],
    base_offset: u64,
    cfg: &FormatConfig,
    tables: &PackedColorTables,
    mut squeezer: Squeezer,
    mut squeeze_byte: u8,
    out: &mut [u8],
) -> (usize, Squeezer, u8) {
    let full_len = input.len() & !15;
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;

    let lo_graph = u8x16::splat(simd, 0x21);
    let hi_graph = u8x16::splat(simd, 0x7e);

    #[cfg(target_arch = "x86_64")]
    let avx2_token = level.as_avx2();
    #[cfg(not(target_arch = "x86_64"))]
    let _ = level;

    let offset_seq = cfg.palette.offset.as_slice();
    let byte_id = &cfg.palette.byte_id;
    let print_cid = byte_id[b'A' as usize] as usize;
    let print_seq = cfg.palette.seqs[print_cid].as_slice();

    while in_pos < full_len {
        if squeezer == Squeezer::Delete {
            let skipped = skip_uniform_lines_simd(simd, &input[in_pos..full_len], squeeze_byte, 16);
            in_pos += skipped;
            if in_pos >= full_len {
                break;
            }
            squeezer = Squeezer::Ignore;
        }

        let line: [u8; 16] = input[in_pos..in_pos + 16].try_into().unwrap();
        let lo64 = u64::from_ne_bytes(line[0..8].try_into().unwrap());
        let hi64 = u64::from_ne_bytes(line[8..16].try_into().unwrap());

        if squeezer == Squeezer::Print {
            let pat = u64::from_ne_bytes([squeeze_byte; 8]);
            if lo64 == pat && hi64 == pat {
                write_fast_squeeze_line(out, &mut out_pos, cfg);
                squeezer = Squeezer::Delete;
                in_pos += 16;
                continue;
            } else {
                squeezer = Squeezer::Ignore;
            }
        }

        let dst = &mut out[out_pos..out_pos + 352];
        let mut lp = 0usize;

        // Position panel: "│" + COLOR_OFFSET + offset + COLOR_RESET + "│"
        put_slice(dst, &mut lp, U_OUTER);
        put_slice(dst, &mut lp, offset_seq);
        write_offset_hex(dst, &mut lp, base_offset + in_pos as u64);
        put_slice(dst, &mut lp, RESET_OUTER);

        let v = u8x16::from_slice(simd, &line);
        if (v.simd_ge(lo_graph) & v.simd_le(hi_graph)).to_bitmask() == 0xFFFF {
            // All 16 bytes are graphic ASCII (single color!)
            #[cfg(target_arch = "x86_64")]
            let (p0, p1) = if let Some(avx2) = avx2_token {
                expand_hex_16_avx2(avx2, line)
            } else {
                (expand_hex_8_scalar(&line[0..8]), expand_hex_8_scalar(&line[8..16]))
            };
            #[cfg(not(target_arch = "x86_64"))]
            let (p0, p1) = (
                expand_hex_8_scalar(&line[0..8]),
                expand_hex_8_scalar(&line[8..16]),
            );

            dst[lp] = b' ';
            lp += 1;
            put_slice(dst, &mut lp, print_seq);
            put_slice(dst, &mut lp, &p0[1..24]);
            put_slice(dst, &mut lp, RESET_SPACE_INNER);

            dst[lp] = b' ';
            lp += 1;
            put_slice(dst, &mut lp, print_seq);
            put_slice(dst, &mut lp, &p1[1..24]);
            put_slice(dst, &mut lp, RESET_SPACE_OUTER);

            put_slice(dst, &mut lp, print_seq);
            put_slice(dst, &mut lp, &line[0..8]);
            put_slice(dst, &mut lp, RESET_INNER);

            put_slice(dst, &mut lp, print_seq);
            put_slice(dst, &mut lp, &line[8..16]);
            put_slice(dst, &mut lp, RESET_OUTER_NL);
        } else if tables.all_five {
            // Safe, branchless single-8-byte-store path for 5-byte ANSI sequences
            let mut cids = [0u8; 16];
            for i in 0..16 {
                cids[i] = byte_id[line[i] as usize];
            }

            // Hex panel 0 (bytes 0..8)
            {
                let b0 = line[0] as usize;
                dst[lp..lp + 8].copy_from_slice(&tables.hex_col[b0]);
                lp += 8;
                let mut prev = cids[0];
                for i in 1..8 {
                    let b = line[i] as usize;
                    let c = cids[i];
                    let d = c != prev;
                    prev = c;
                    let w = if d { &tables.hex_col[b] } else { &tables.hex_pln[b] };
                    dst[lp..lp + 8].copy_from_slice(w);
                    lp += 3 + (d as usize) * 5;
                }
            }
            put_slice(dst, &mut lp, RESET_SPACE_INNER);

            // Hex panel 1 (bytes 8..16)
            {
                let b8 = line[8] as usize;
                dst[lp..lp + 8].copy_from_slice(&tables.hex_col[b8]);
                lp += 8;
                let mut prev = cids[8];
                for i in 9..16 {
                    let b = line[i] as usize;
                    let c = cids[i];
                    let d = c != prev;
                    prev = c;
                    let w = if d { &tables.hex_col[b] } else { &tables.hex_pln[b] };
                    dst[lp..lp + 8].copy_from_slice(w);
                    lp += 3 + (d as usize) * 5;
                }
            }
            put_slice(dst, &mut lp, RESET_SPACE_OUTER);

            // Char panel 0 (bytes 0..8)
            {
                let b0 = line[0] as usize;
                dst[lp..lp + 8].copy_from_slice(&tables.chr_col[b0]);
                lp += tables.chr_len[b0] as usize + 5;
                let mut prev = cids[0];
                for i in 1..8 {
                    let b = line[i] as usize;
                    let c = cids[i];
                    let d = c != prev;
                    prev = c;
                    let w = if d { &tables.chr_col[b] } else { &tables.chr_pln[b] };
                    dst[lp..lp + 8].copy_from_slice(w);
                    lp += tables.chr_len[b] as usize + (d as usize) * 5;
                }
            }
            put_slice(dst, &mut lp, RESET_INNER);

            // Char panel 1 (bytes 8..16)
            {
                let b8 = line[8] as usize;
                dst[lp..lp + 8].copy_from_slice(&tables.chr_col[b8]);
                lp += tables.chr_len[b8] as usize + 5;
                let mut prev = cids[8];
                for i in 9..16 {
                    let b = line[i] as usize;
                    let c = cids[i];
                    let d = c != prev;
                    prev = c;
                    let w = if d { &tables.chr_col[b] } else { &tables.chr_pln[b] };
                    dst[lp..lp + 8].copy_from_slice(w);
                    lp += tables.chr_len[b] as usize + (d as usize) * 5;
                }
            }
            put_slice(dst, &mut lp, RESET_OUTER_NL);
        } else {
            // Custom short ANSI codes != 5 bytes
            let seqs = &cfg.palette.seqs;
            for panel in 0..2 {
                let mut curr = 0xFFu8;
                for i in (panel * 8)..((panel + 1) * 8) {
                    let b = line[i] as usize;
                    let cid = byte_id[b];
                    dst[lp] = b' ';
                    lp += 1;
                    if cid != curr {
                        curr = cid;
                        put_slice(dst, &mut lp, seqs[cid as usize].as_slice());
                    }
                    put_slice(dst, &mut lp, &HEX_PAIR[b]);
                }
                put_slice(
                    dst,
                    &mut lp,
                    if panel == 0 {
                        RESET_SPACE_INNER
                    } else {
                        RESET_SPACE_OUTER
                    },
                );
            }
            for panel in 0..2 {
                let mut curr = 0xFFu8;
                for i in (panel * 8)..((panel + 1) * 8) {
                    let b = line[i] as usize;
                    let cid = byte_id[b];
                    if cid != curr {
                        curr = cid;
                        put_slice(dst, &mut lp, seqs[cid as usize].as_slice());
                    }
                    let e = CHAR_DEFAULT_BYTES[b];
                    dst[lp..lp + 4].copy_from_slice(&e);
                    lp += e[3] as usize;
                }
                put_slice(
                    dst,
                    &mut lp,
                    if panel == 0 {
                        RESET_INNER
                    } else {
                        RESET_OUTER_NL
                    },
                );
            }
        }

        out_pos += lp;

        if squeezer != Squeezer::Disabled {
            let b0 = line[0];
            let pat = u64::from_ne_bytes([b0; 8]);
            if lo64 == pat && hi64 == pat {
                squeezer = Squeezer::Print;
                squeeze_byte = b0;
            }
        }

        in_pos += 16;
    }

    (out_pos, squeezer, squeeze_byte)
}

#[inline(always)]
fn byte_color_slice(b: u8, cfg: &FormatConfig) -> &[u8] {
    match cfg.color_scheme {
        ColorScheme::Default => {
            let id = cfg.palette.byte_id[b as usize] as usize;
            cfg.palette.seqs[id].as_slice()
        }
        ColorScheme::Gradient => {
            if b == 0x00 {
                COLOR_NULL_RGB
            } else if b == b' ' {
                &COLOR_GRADIENT_ASCII_PRINTABLE[0]
            } else if b.is_ascii_graphic() {
                &COLOR_GRADIENT_ASCII_PRINTABLE[(b - b' ') as usize]
            } else if b.is_ascii() {
                if b == 0x7f {
                    COLOR_DEL
                } else {
                    &COLOR_GRADIENT_ASCII_NONPRINTABLE[b as usize - 1]
                }
            } else {
                &COLOR_GRADIENT_NONASCII[(b - 128) as usize]
            }
        }
    }
}

#[inline(always)]
fn byte_to_char(b: u8, table: CharacterTable) -> char {
    match table {
        CharacterTable::Default => {
            if b == 0x00 {
                '⋄'
            } else if b.is_ascii_graphic() {
                b as char
            } else if b == 0x20 {
                ' '
            } else if b.is_ascii_whitespace() {
                '_'
            } else if b.is_ascii() {
                '•'
            } else {
                '×'
            }
        }
        CharacterTable::Ascii => {
            if b.is_ascii_graphic() {
                b as char
            } else if b == 0x20 {
                ' '
            } else {
                '.'
            }
        }
        CharacterTable::CP1047 => CP1047[b as usize],
        CharacterTable::CP437 => CP437[b as usize],
        CharacterTable::Braille => {
            if b == 0x00 {
                '⋄'
            } else if b.is_ascii_graphic() {
                b as char
            } else if b == b' ' {
                ' '
            } else if b == b'\t' {
                '→'
            } else if b == b'\n' {
                '↵'
            } else if b == b'\r' {
                '←'
            } else {
                let mut out = 0u8;
                let map = [0u8, 3, 1, 4, 2, 5, 6, 7];
                for (from, &to) in map.iter().enumerate() {
                    out |= ((b >> from) & 1) << to;
                }
                char::from_u32(0x2800 + out as u32).unwrap()
            }
        }
    }
}

#[inline(always)]
fn write_byte_in_base(out: &mut [u8], pos: &mut usize, b: u8, base: Base) {
    match base {
        Base::Hexadecimal => put_slice(out, pos, &HEX_PAIR[b as usize]),
        Base::Binary => {
            let mut bits = [0u8; 8];
            for (idx, slot) in bits.iter_mut().enumerate() {
                *slot = b'0' + ((b >> (7 - idx)) & 1);
            }
            put_slice(out, pos, &bits);
        }
        Base::Octal => {
            let arr = [
                b'0' + (b >> 6),
                b'0' + ((b >> 3) & 7),
                b'0' + (b & 7),
            ];
            put_slice(out, pos, &arr);
        }
        Base::Decimal => {
            let arr = [
                b'0' + (b / 100),
                b'0' + ((b / 10) % 10),
                b'0' + (b % 10),
            ];
            put_slice(out, pos, &arr);
        }
    }
}

/// Safe general line formatter (handles all flag combinations, incomplete tails, and squeezed lines).
pub fn format_general_line(
    line: &[u8],
    offset: u64,
    cfg: &FormatConfig,
    is_squeeze_star: bool,
    out: &mut [u8],
) -> usize {
    let mut pos = 0usize;
    let outer = outer_sep_bytes(cfg.border_style);
    let inner = inner_sep_bytes(cfg.border_style);
    let line_bytes = cfg.line_bytes();
    let group_size = cfg.group_size as usize;
    let base_digits = cfg.base_digits();

    // 1. Position panel
    put_slice(out, &mut pos, outer);
    if cfg.show_color {
        put_slice(out, &mut pos, cfg.palette.offset.as_slice());
    }
    if cfg.show_position_panel {
        if is_squeeze_star {
            out[pos] = b'*';
            pos += 1;
            if cfg.show_color {
                put_slice(out, &mut pos, COLOR_RESET_BYTES);
            }
            put_repeat(out, &mut pos, b" ", 7);
        } else {
            write_offset_hex(out, &mut pos, offset);
            if cfg.show_color {
                put_slice(out, &mut pos, COLOR_RESET_BYTES);
            }
        }
        put_slice(out, &mut pos, outer);
    }

    // 2. Bytes panel
    let mut curr_color: Option<&[u8]> = None;
    let n = if is_squeeze_star { 0 } else { line.len() };

    for i in 0..line_bytes {
        if i < n {
            let src_idx = if cfg.endianness == Endianness::Little {
                let g_start = (i / group_size) * group_size;
                let g_end = (g_start + group_size).min(n);
                let g_len = g_end - g_start;
                g_start + (g_len - 1 - (i - g_start))
            } else {
                i
            };
            let b = line[src_idx];
            if i % group_size == 0 {
                out[pos] = b' ';
                pos += 1;
            }
            if cfg.show_color {
                let col = byte_color_slice(b, cfg);
                if curr_color != Some(col) {
                    put_slice(out, &mut pos, col);
                    curr_color = Some(col);
                }
            }
            write_byte_in_base(out, &mut pos, b, cfg.base);
        } else {
            if !cfg.show_position_panel && i == 0 {
                if cfg.show_color {
                    put_slice(out, &mut pos, cfg.palette.offset.as_slice());
                }
                let mut ch_buf = [0u8; 4];
                let s = byte_to_char(b'*', cfg.character_table).encode_utf8(&mut ch_buf);
                put_slice(out, &mut pos, s.as_bytes());
                if cfg.show_color {
                    put_slice(out, &mut pos, COLOR_RESET_BYTES);
                }
            } else if i % group_size == 0 {
                out[pos] = b' ';
                pos += 1;
            }
            put_repeat(out, &mut pos, b" ", base_digits);
        }

        if i % 8 == 7 {
            if cfg.show_color {
                curr_color = None;
                put_slice(out, &mut pos, COLOR_RESET_BYTES);
            }
            out[pos] = b' ';
            pos += 1;
            if i == line_bytes - 1 {
                put_slice(out, &mut pos, outer);
            } else {
                put_slice(out, &mut pos, inner);
            }
        }
    }

    // 3. Char panel
    if cfg.show_char_panel {
        curr_color = None;
        let mut ch_buf = [0u8; 4];
        for i in 0..line_bytes {
            if i < n {
                let b = line[i];
                if cfg.show_color {
                    let col = byte_color_slice(b, cfg);
                    if curr_color != Some(col) {
                        put_slice(out, &mut pos, col);
                        curr_color = Some(col);
                    }
                }
                let s = byte_to_char(b, cfg.character_table).encode_utf8(&mut ch_buf);
                put_slice(out, &mut pos, s.as_bytes());
            } else {
                out[pos] = b' ';
                pos += 1;
            }

            if i == line_bytes - 1 {
                if cfg.show_color {
                    put_slice(out, &mut pos, COLOR_RESET_BYTES);
                    curr_color = None;
                }
                put_slice(out, &mut pos, outer);
            } else if i % 8 == 7 {
                if cfg.show_color {
                    put_slice(out, &mut pos, COLOR_RESET_BYTES);
                    curr_color = None;
                }
                put_slice(out, &mut pos, inner);
            }
        }
    }

    out[pos] = b'\n';
    pos += 1;
    pos
}

/// Formats full lines from `input` via `fearless_simd::dispatch!`.
pub fn format_full_lines(
    input: &[u8],
    base_offset: u64,
    cfg: &FormatConfig,
    tables: &PackedColorTables,
    squeezer: Squeezer,
    squeeze_byte: u8,
    out: &mut [u8],
    level: Level,
) -> (usize, Squeezer, u8) {
    if cfg.is_fast_default() {
        return dispatch!(level, simd => {
            if cfg.show_color {
                format_chunk_fast_color_simd(
                    simd,
                    level,
                    input,
                    base_offset,
                    cfg,
                    tables,
                    squeezer,
                    squeeze_byte,
                    out,
                )
            } else {
                format_chunk_fast_never_simd(
                    simd,
                    level,
                    input,
                    base_offset,
                    cfg,
                    squeezer,
                    squeeze_byte,
                    out,
                )
            }
        });
    }

    let line_len = cfg.line_bytes();
    let full_len = (input.len() / line_len) * line_len;
    let mut pos = 0usize;
    let mut out_pos = 0usize;
    let mut sq = squeezer;
    let mut sq_byte = squeeze_byte;

    while pos < full_len {
        if sq == Squeezer::Delete {
            let skipped = dispatch!(level, simd => {
                skip_uniform_lines_simd(simd, &input[pos..full_len], sq_byte, line_len)
            });
            pos += skipped;
            if pos >= full_len {
                break;
            }
            sq = Squeezer::Ignore;
        }

        let line = &input[pos..pos + line_len];
        if sq == Squeezer::Print {
            if is_all_byte(line, sq_byte) {
                out_pos +=
                    format_general_line(&[], base_offset + pos as u64, cfg, true, &mut out[out_pos..]);
                sq = Squeezer::Delete;
                pos += line_len;
                continue;
            } else {
                sq = Squeezer::Ignore;
            }
        }

        out_pos += format_general_line(
            line,
            base_offset + pos as u64,
            cfg,
            false,
            &mut out[out_pos..],
        );

        if sq != Squeezer::Disabled && is_all_byte(line, line[0]) {
            sq = Squeezer::Print;
            sq_byte = line[0];
        }
        pos += line_len;
    }

    (out_pos, sq, sq_byte)
}

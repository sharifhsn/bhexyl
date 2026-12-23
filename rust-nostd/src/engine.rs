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

/// Packed little-endian 2-byte ASCII hex pairs for bytes 0x00..=0xff.
pub const HEX_PAIR: [u16; 256] = {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut tbl = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let hi = DIGITS[i >> 4];
        let lo = DIGITS[i & 0x0f];
        tbl[i] = u16::from_le_bytes([hi, lo]);
        i += 1;
    }
    tbl
};

/// Packed UTF-8 representation for CharacterTable::Default.
/// Low 24 bits: UTF-8 bytes (little-endian). Top 8 bits: byte length (1 or 3).
pub const CHAR_DEFAULT_PACKED: [u32; 256] = {
    let mut tbl = [0u32; 256];
    // '⋄' = E2 8B 84 (len 3)
    let null_ch: u32 = 0xE2 | (0x8B << 8) | (0x84 << 16) | (3 << 24);
    // '•' = E2 80 A2 (len 3)
    let other_ch: u32 = 0xE2 | (0x80 << 8) | (0xA2 << 16) | (3 << 24);
    // '×' = C3 97 (len 2)
    let nonascii_ch: u32 = 0xC3 | (0x97 << 8) | (2 << 24);

    let mut i = 0usize;
    while i < 256 {
        let b = i as u8;
        tbl[i] = if b == 0x00 {
            null_ch
        } else if b >= 0x21 && b <= 0x7e {
            (b as u32) | (1 << 24)
        } else if b == 0x20 {
            (b' ' as u32) | (1 << 24)
        } else if b == 0x09 || b == 0x0a || b == 0x0c || b == 0x0d {
            (b'_' as u32) | (1 << 24)
        } else if b < 0x80 {
            other_ch
        } else {
            nonascii_ch
        };
        i += 1;
    }
    tbl
};

// Unicode border UTF-8 bytes
const U_OUTER: &[u8] = "│".as_bytes(); // E2 94 82 (3 bytes)
const U_INNER: &[u8] = "┊".as_bytes(); // E2 94 8A (3 bytes)
const U_OUTER_U32: u32 = 0x0082_94E2; // E2 94 82 00
const U_INNER_U32: u32 = 0x008A_94E2; // E2 94 8A 00
const U_OUTER_NL_U32: u32 = 0x0A82_94E2; // E2 94 82 0A ("│\n")
const RESET_SPACE_INNER_U64: u64 =
    u64::from_le_bytes([0x1b, b'[', b'3', b'9', b'm', b' ', 0xE2, 0x94]); // + 0x8A
const RESET_SPACE_OUTER_U64: u64 =
    u64::from_le_bytes([0x1b, b'[', b'3', b'9', b'm', b' ', 0xE2, 0x94]); // + 0x82
const RESET_INNER_U64: u64 = u64::from_le_bytes([0x1b, b'[', b'3', b'9', b'm', 0xE2, 0x94, 0x8A]);
const RESET_OUTER_U64: u64 = u64::from_le_bytes([0x1b, b'[', b'3', b'9', b'm', 0xE2, 0x94, 0x82]);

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
pub fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let max_leaf = core::arch::x86_64::__cpuid(0).eax;
        if max_leaf < 7 {
            return false;
        }
        let leaf1 = core::arch::x86_64::__cpuid(1);
        // SSSE3 (bit 9 of ecx) + OSXSAVE (bit 27 of ecx) + AVX (bit 28 of ecx)
        if (leaf1.ecx & ((1 << 9) | (1 << 27) | (1 << 28)))
            != ((1 << 9) | (1 << 27) | (1 << 28))
        {
            return false;
        }
        let leaf7 = core::arch::x86_64::__cpuid_count(7, 0);
        // AVX2 is bit 5 of ebx
        (leaf7.ebx & (1 << 5)) != 0
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

#[inline(always)]
unsafe fn write_bytes(p: &mut *mut u8, s: &[u8]) {
    core::ptr::copy_nonoverlapping(s.as_ptr(), *p, s.len());
    *p = (*p).add(s.len());
}

#[inline(always)]
unsafe fn write_repeat(p: &mut *mut u8, s: &[u8], count: usize) {
    if s.len() == 1 {
        core::ptr::write_bytes(*p, s[0], count);
        *p = (*p).add(count);
    } else {
        for _ in 0..count {
            write_bytes(p, s);
        }
    }
}

#[inline(always)]
unsafe fn write_offset_hex(p: &mut *mut u8, val: u64) {
    if val <= 0xFFFF_FFFF {
        let v = val as u32;
        let p0 = HEX_PAIR[((v >> 24) & 0xFF) as usize];
        let p1 = HEX_PAIR[((v >> 16) & 0xFF) as usize];
        let p2 = HEX_PAIR[((v >> 8) & 0xFF) as usize];
        let p3 = HEX_PAIR[(v & 0xFF) as usize];
        let w = (p0 as u64) | ((p1 as u64) << 16) | ((p2 as u64) << 32) | ((p3 as u64) << 48);
        core::ptr::write_unaligned(*p as *mut u64, w);
        *p = (*p).add(8);
    } else {
        let bytes = val.to_be_bytes();
        let mut i = 0;
        while bytes[i] == 0 && i < 4 {
            i += 1;
        }
        while i < 8 {
            core::ptr::write_unaligned(*p as *mut u16, HEX_PAIR[bytes[i] as usize]);
            *p = (*p).add(2);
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

    let mut p = out.as_mut_ptr();
    let start = p;
    let panel_sz = cfg.panel_sz();
    let panels = cfg.panels as usize;

    unsafe {
        if cfg.show_position_panel {
            write_bytes(&mut p, l);
            write_repeat(&mut p, h, 8);
            write_bytes(&mut p, c);
        } else {
            write_bytes(&mut p, l);
        }

        for _ in 0..panels.saturating_sub(1) {
            write_repeat(&mut p, h, panel_sz);
            write_bytes(&mut p, c);
        }
        write_repeat(&mut p, h, panel_sz);
        if cfg.show_char_panel {
            write_bytes(&mut p, c);
            for _ in 0..panels.saturating_sub(1) {
                write_repeat(&mut p, h, 8);
                write_bytes(&mut p, c);
            }
            write_repeat(&mut p, h, 8);
        }
        write_bytes(&mut p, r);
        *p = b'\n';
        p = p.add(1);
        p.offset_from(start) as usize
    }
}

pub fn format_empty(cfg: &FormatConfig, out: &mut [u8]) -> usize {
    let mut cfg2 = *cfg;
    cfg2.base = Base::Hexadecimal; // upstream sets self.base_digits = 2
    let mut pos = format_border(&cfg2, true, out);
    let mut p = unsafe { out.as_mut_ptr().add(pos) };
    let start = out.as_mut_ptr();
    let panel_sz = cfg2.panel_sz();

    unsafe {
        if cfg2.show_position_panel {
            write_bytes(&mut p, U_OUTER);
            write_repeat(&mut p, b" ", 8);
        }
        write_bytes(&mut p, U_OUTER);
        *p = b' ';
        p = p.add(1);
        write_bytes(&mut p, b"No content");
        let pad1 = (panel_sz - 1).saturating_sub(10);
        write_repeat(&mut p, b" ", pad1);
        write_bytes(&mut p, U_OUTER);
        write_repeat(&mut p, b" ", panel_sz);
        write_bytes(&mut p, U_OUTER);
        if cfg2.show_char_panel {
            write_repeat(&mut p, b" ", 8);
            write_bytes(&mut p, U_OUTER);
            write_repeat(&mut p, b" ", 8);
            write_bytes(&mut p, U_OUTER);
        }
        *p = b'\n';
        p = p.add(1);
        pos = p.offset_from(start) as usize;
    }
    pos += format_border(&cfg2, false, &mut out[pos..]);
    pos
}

/// Checks if all bytes in `slice` equal `val`.
#[inline(always)]
pub fn is_all_byte(slice: &[u8], val: u8) -> bool {
    let pat = (val as u64).wrapping_mul(0x0101_0101_0101_0101);
    let mut i = 0;
    let len = slice.len();
    unsafe {
        let ptr = slice.as_ptr();
        while i + 8 <= len {
            if core::ptr::read_unaligned(ptr.add(i) as *const u64) != pat {
                return false;
            }
            i += 8;
        }
        while i < len {
            if *ptr.add(i) != val {
                return false;
            }
            i += 1;
        }
    }
    true
}

/// O(1) exact squeezer state at `offset` (which must be a multiple of `line_len`)
/// inside a full input slice `full_data`.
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

/// AVX2 fast scanner: returns number of leading 16-byte lines in `data`
/// that consist entirely of `val`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn skip_uniform_lines_avx2(data: &[u8], val: u8, line_len: usize) -> usize {
    use core::arch::x86_64::*;
    let len = data.len();
    let ptr = data.as_ptr();
    let v = _mm256_set1_epi8(val as i8);
    let mut pos = 0usize;

    while pos + 128 <= len {
        let c0 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(pos) as *const __m256i), v);
        let c1 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(pos + 32) as *const __m256i), v);
        let c2 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(pos + 64) as *const __m256i), v);
        let c3 = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(pos + 96) as *const __m256i), v);
        let all = _mm256_and_si256(_mm256_and_si256(c0, c1), _mm256_and_si256(c2, c3));
        if _mm256_movemask_epi8(all) != -1i32 {
            break;
        }
        pos += 128;
    }

    while pos + 32 <= len {
        let c = _mm256_cmpeq_epi8(_mm256_loadu_si256(ptr.add(pos) as *const __m256i), v);
        if _mm256_movemask_epi8(c) != -1i32 {
            break;
        }
        pos += 32;
    }

    // Align down to multiple of line_len
    let mut aligned = (pos / line_len) * line_len;
    while aligned + line_len <= len {
        if !is_all_byte(&data[aligned..aligned + line_len], val) {
            break;
        }
        aligned += line_len;
    }
    aligned
}

/// Writes the squeezed `*` line for default 2-panel Unicode hex mode.
#[inline(always)]
unsafe fn write_fast_squeeze_line(p: &mut *mut u8, cfg: &FormatConfig) {
    if !cfg.show_color {
        const SQUEEZE_PLAIN: &[u8] =
            "│*       │                         ┊                         │        ┊        │\n"
                .as_bytes();
        write_bytes(p, SQUEEZE_PLAIN);
    } else {
        // │ + COLOR_OFFSET + * + COLOR_RESET + 7sp + │ + 24sp + COLOR_RESET + 1sp + ┊
        // + 24sp + COLOR_RESET + 1sp + │ + 8sp + COLOR_RESET + ┊ + 8sp + COLOR_RESET + │ + \n
        write_bytes(p, U_OUTER);
        write_bytes(p, cfg.palette.offset.as_slice());
        **p = b'*';
        *p = (*p).add(1);
        write_bytes(p, COLOR_RESET_BYTES);
        write_repeat(p, b" ", 7);
        write_bytes(p, U_OUTER);
        write_repeat(p, b" ", 24);
        write_bytes(p, COLOR_RESET_BYTES);
        **p = b' ';
        *p = (*p).add(1);
        write_bytes(p, U_INNER);
        write_repeat(p, b" ", 24);
        write_bytes(p, COLOR_RESET_BYTES);
        **p = b' ';
        *p = (*p).add(1);
        write_bytes(p, U_OUTER);
        write_repeat(p, b" ", 8);
        write_bytes(p, COLOR_RESET_BYTES);
        write_bytes(p, U_INNER);
        write_repeat(p, b" ", 8);
        write_bytes(p, COLOR_RESET_BYTES);
        write_bytes(p, U_OUTER);
        **p = b'\n';
        *p = (*p).add(1);
    }
}

/// AVX2 fast path for default 2-panel hex Unicode `--color=never`.
/// Processes all full 16-byte lines in `input`.
/// Returns `(bytes_written, new_squeezer, new_squeeze_byte)`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn format_chunk_fast_never_avx2(
    input: &[u8],
    base_offset: u64,
    cfg: &FormatConfig,
    mut squeezer: Squeezer,
    mut squeeze_byte: u8,
    out: &mut [u8],
) -> (usize, Squeezer, u8) {
    use core::arch::x86_64::*;

    let hex_lut = _mm_loadu_si128(b"0123456789abcdef".as_ptr() as *const __m128i);
    let mask_0f = _mm_set1_epi8(0x0f);
    let shuf_a = _mm_setr_epi8(-1, 0, 1, -1, 2, 3, -1, 4, 5, -1, 6, 7, -1, 8, 9, -1);
    let space_a = _mm_setr_epi8(
        0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20,
    );
    let shuf_b = _mm_setr_epi8(10, 11, -1, 12, 13, -1, 14, 15, -1, -1, -1, -1, -1, -1, -1, -1);
    let space_b = _mm_setr_epi8(0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0);
    // ASCII printable range check: 0x20..=0x7e => (b - 0x20) < 0x5f unsigned
    // signed: (b - 0x20 - 0x80) < (0x5f - 0x80) => cmpgt(0x5f - 128, b - (0x20 + 128))
    let print_sub = _mm_set1_epi8((0x20u8.wrapping_add(0x80)) as i8);
    let print_hi = _mm_set1_epi8((0x5fu8.wrapping_sub(0x80)) as i8);

    let full_len = input.len() & !15;
    let mut pos = 0usize;
    let start = out.as_mut_ptr();
    let mut p = start;

    while pos < full_len {
        // Fast squeeze skip
        if squeezer == Squeezer::Delete {
            let skipped = skip_uniform_lines_avx2(&input[pos..full_len], squeeze_byte, 16);
            pos += skipped;
            if pos >= full_len {
                break;
            }
            squeezer = Squeezer::Ignore;
        }

        let line_ptr = input.as_ptr().add(pos);
        let lo64 = core::ptr::read_unaligned(line_ptr as *const u64);
        let hi64 = core::ptr::read_unaligned(line_ptr.add(8) as *const u64);

        if squeezer == Squeezer::Print {
            let pat = (squeeze_byte as u64).wrapping_mul(0x0101_0101_0101_0101);
            if lo64 == pat && hi64 == pat {
                write_fast_squeeze_line(&mut p, cfg);
                squeezer = Squeezer::Delete;
                pos += 16;
                continue;
            } else {
                squeezer = Squeezer::Ignore;
            }
        }

        // Write "│" + offset + "│"
        core::ptr::write_unaligned(p as *mut u32, U_OUTER_U32);
        p = p.add(3);
        write_offset_hex(&mut p, base_offset + pos as u64);
        core::ptr::write_unaligned(p as *mut u32, U_OUTER_U32);
        p = p.add(3);

        // Load 16 input bytes and convert to 32 hex ASCII chars
        let v = _mm_loadu_si128(line_ptr as *const __m128i);
        let hi_nib = _mm_and_si128(_mm_srli_epi16(v, 4), mask_0f);
        let lo_nib = _mm_and_si128(v, mask_0f);
        let hi_hex = _mm_shuffle_epi8(hex_lut, hi_nib);
        let lo_hex = _mm_shuffle_epi8(hex_lut, lo_nib);

        // Panel 0 (bytes 0..8)
        let h0 = _mm_unpacklo_epi8(hi_hex, lo_hex);
        let p0a = _mm_or_si128(_mm_shuffle_epi8(h0, shuf_a), space_a);
        let p0b = _mm_or_si128(_mm_shuffle_epi8(h0, shuf_b), space_b);
        _mm_storeu_si128(p as *mut __m128i, p0a);
        _mm_storeu_si128(p.add(16) as *mut __m128i, p0b);
        // p0a is 16 bytes, p0b valid part is 9 bytes ("55 66 77 "), total 25 bytes
        p = p.add(25);

        // Inner separator "┊"
        core::ptr::write_unaligned(p as *mut u32, U_INNER_U32);
        p = p.add(3);

        // Panel 1 (bytes 8..16)
        let h1 = _mm_unpackhi_epi8(hi_hex, lo_hex);
        let p1a = _mm_or_si128(_mm_shuffle_epi8(h1, shuf_a), space_a);
        let p1b = _mm_or_si128(_mm_shuffle_epi8(h1, shuf_b), space_b);
        _mm_storeu_si128(p as *mut __m128i, p1a);
        _mm_storeu_si128(p.add(16) as *mut __m128i, p1b);
        p = p.add(25);

        // Outer separator "│"
        core::ptr::write_unaligned(p as *mut u32, U_OUTER_U32);
        p = p.add(3);

        // Char panel: fast path if all 16 bytes are printable ASCII (0x20..=0x7e)
        let is_print = _mm_cmpgt_epi8(print_hi, _mm_sub_epi8(v, print_sub));
        if _mm_movemask_epi8(is_print) == 0xFFFF {
            core::ptr::write_unaligned(p as *mut u64, lo64);
            p = p.add(8);
            core::ptr::write_unaligned(p as *mut u32, U_INNER_U32);
            p = p.add(3);
            core::ptr::write_unaligned(p as *mut u64, hi64);
            p = p.add(8);
        } else {
            let tbl = CHAR_DEFAULT_PACKED.as_ptr();
            for pair in 0..4 {
                let i = pair * 2;
                let e0 = *tbl.add(*line_ptr.add(i) as usize);
                let e1 = *tbl.add(*line_ptr.add(i + 1) as usize);
                let l0 = (e0 >> 24) as usize;
                let l1 = (e1 >> 24) as usize;
                core::ptr::write_unaligned(p as *mut u32, e0);
                core::ptr::write_unaligned(p.add(l0) as *mut u32, e1);
                p = p.add(l0 + l1);
            }
            core::ptr::write_unaligned(p as *mut u32, U_INNER_U32);
            p = p.add(3);
            for pair in 4..8 {
                let i = pair * 2;
                let e0 = *tbl.add(*line_ptr.add(i) as usize);
                let e1 = *tbl.add(*line_ptr.add(i + 1) as usize);
                let l0 = (e0 >> 24) as usize;
                let l1 = (e1 >> 24) as usize;
                core::ptr::write_unaligned(p as *mut u32, e0);
                core::ptr::write_unaligned(p.add(l0) as *mut u32, e1);
                p = p.add(l0 + l1);
            }
        }

        // Trailing "│\n"
        core::ptr::write_unaligned(p as *mut u32, U_OUTER_NL_U32);
        p = p.add(4);

        // Update squeezer if enabled
        if squeezer != Squeezer::Disabled {
            let b0 = *line_ptr;
            let pat = (b0 as u64).wrapping_mul(0x0101_0101_0101_0101);
            if lo64 == pat && hi64 == pat {
                squeezer = Squeezer::Print;
                squeeze_byte = b0;
            }
        }

        pos += 16;
    }

    (p.offset_from(start) as usize, squeezer, squeeze_byte)
}

pub struct PackedColorTables {
    pub all_five: bool,
    pub hex_col: [u64; 256],
    pub hex_pln: [u64; 256],
    pub chr_col: [u64; 256],
    pub chr_pln: [u64; 256],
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
        let mut hex_col = [0u64; 256];
        let mut hex_pln = [0u64; 256];
        let mut chr_col = [0u64; 256];
        let mut chr_pln = [0u64; 256];
        let mut chr_len = [0u8; 256];
        if all_five {
            let mut b = 0usize;
            while b < 256 {
                let cid = cfg.palette.byte_id[b] as usize;
                let esc = cfg.palette.seqs[cid].bytes;
                let hp = HEX_PAIR[b].to_le_bytes();
                hex_col[b] = u64::from_le_bytes([
                    b' ', esc[0], esc[1], esc[2], esc[3], esc[4], hp[0], hp[1],
                ]);
                hex_pln[b] = u64::from_le_bytes([b' ', hp[0], hp[1], 0, 0, 0, 0, 0]);
                let ce = CHAR_DEFAULT_PACKED[b];
                let cl = (ce >> 24) as u8;
                let cb = ce.to_le_bytes();
                chr_col[b] = u64::from_le_bytes([
                    esc[0], esc[1], esc[2], esc[3], esc[4], cb[0], cb[1], cb[2],
                ]);
                chr_pln[b] = (ce & 0x00FF_FFFF) as u64;
                chr_len[b] = cl;
                b += 1;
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

/// AVX2 fast path for default 2-panel hex Unicode `--color=always` (when `palette.all_short`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn format_chunk_fast_color_avx2(
    input: &[u8],
    base_offset: u64,
    cfg: &FormatConfig,
    tables: &PackedColorTables,
    mut squeezer: Squeezer,
    mut squeeze_byte: u8,
    out: &mut [u8],
) -> (usize, Squeezer, u8) {
    use core::arch::x86_64::*;

    let hex_lut = _mm_loadu_si128(b"0123456789abcdef".as_ptr() as *const __m128i);
    let mask_0f = _mm_set1_epi8(0x0f);
    let shuf_a = _mm_setr_epi8(-1, 0, 1, -1, 2, 3, -1, 4, 5, -1, 6, 7, -1, 8, 9, -1);
    let space_a = _mm_setr_epi8(
        0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20,
    );
    let shuf_b = _mm_setr_epi8(10, 11, -1, 12, 13, -1, 14, 15, -1, -1, -1, -1, -1, -1, -1, -1);
    let space_b = _mm_setr_epi8(0, 0, 0x20, 0, 0, 0x20, 0, 0, 0x20, 0, 0, 0, 0, 0, 0, 0);

    // Graphic ASCII check: 0x21..=0x7e (excludes space 0x20 which is AsciiWhitespace!)
    // (b - 0x21) < 0x5e unsigned => cmpgt(0x5e - 128, b - (0x21 + 128))
    let graph_sub = _mm_set1_epi8((0x21u8.wrapping_add(0x80)) as i8);
    let graph_hi = _mm_set1_epi8((0x5eu8.wrapping_sub(0x80)) as i8);

    let offset_u64 = cfg.palette.offset.as_u64();
    let offset_len = cfg.palette.offset.len as usize;
    let byte_id = cfg.palette.byte_id.as_ptr();
    let seq_u64 = cfg.palette.seq_u64.as_ptr();
    let seq_len = cfg.palette.seq_len.as_ptr();
    let hex_pair = HEX_PAIR.as_ptr();
    let char_tbl = CHAR_DEFAULT_PACKED.as_ptr();

    let print_cid = *byte_id.add(b'A' as usize) as usize;
    let print_u64 = *seq_u64.add(print_cid);
    let print_len = *seq_len.add(print_cid) as usize;

    let all_five = tables.all_five;
    let hc = tables.hex_col.as_ptr();
    let hp = tables.hex_pln.as_ptr();
    let cc = tables.chr_col.as_ptr();
    let cp = tables.chr_pln.as_ptr();
    let cl = tables.chr_len.as_ptr();

    let full_len = input.len() & !15;
    let mut pos = 0usize;
    let start = out.as_mut_ptr();
    let mut p = start;

    while pos < full_len {
        if squeezer == Squeezer::Delete {
            let skipped = skip_uniform_lines_avx2(&input[pos..full_len], squeeze_byte, 16);
            pos += skipped;
            if pos >= full_len {
                break;
            }
            squeezer = Squeezer::Ignore;
        }

        let line_ptr = input.as_ptr().add(pos);
        let lo64 = core::ptr::read_unaligned(line_ptr as *const u64);
        let hi64 = core::ptr::read_unaligned(line_ptr.add(8) as *const u64);

        if squeezer == Squeezer::Print {
            let pat = (squeeze_byte as u64).wrapping_mul(0x0101_0101_0101_0101);
            if lo64 == pat && hi64 == pat {
                write_fast_squeeze_line(&mut p, cfg);
                squeezer = Squeezer::Delete;
                pos += 16;
                continue;
            } else {
                squeezer = Squeezer::Ignore;
            }
        }

        // Position panel: "│" + COLOR_OFFSET + offset + COLOR_RESET + "│"
        core::ptr::write_unaligned(p as *mut u32, U_OUTER_U32);
        p = p.add(3);
        core::ptr::write_unaligned(p as *mut u64, offset_u64);
        p = p.add(offset_len);
        write_offset_hex(&mut p, base_offset + pos as u64);
        core::ptr::write_unaligned(p as *mut u64, RESET_OUTER_U64);
        p = p.add(8); // "\x1b[39m│" = 5 + 3 = 8 bytes!

        // Check if either 8-byte half-panel is all graphic ASCII (0x21..=0x7e)
        let v = _mm_loadu_si128(line_ptr as *const __m128i);
        let gmask = _mm_movemask_epi8(_mm_cmpgt_epi8(graph_hi, _mm_sub_epi8(v, graph_sub)));

        if gmask == 0xFFFF {
            // SUPER FAST PATH: all 16 bytes are graphic ASCII (same single color!)
            let hi_nib = _mm_and_si128(_mm_srli_epi16(v, 4), mask_0f);
            let lo_nib = _mm_and_si128(v, mask_0f);
            let hi_hex = _mm_shuffle_epi8(hex_lut, hi_nib);
            let lo_hex = _mm_shuffle_epi8(hex_lut, lo_nib);

            // Panel 0: ' ' + COLOR_PRINT + "XX XX XX XX XX XX XX XX" + COLOR_RESET + " ┊"
            *p = b' ';
            p = p.add(1);
            core::ptr::write_unaligned(p as *mut u64, print_u64);
            p = p.add(print_len);
            let h0 = _mm_unpacklo_epi8(hi_hex, lo_hex);
            let p0a = _mm_or_si128(_mm_shuffle_epi8(h0, shuf_a), space_a);
            let p0b = _mm_or_si128(_mm_shuffle_epi8(h0, shuf_b), space_b);
            let s0a = _mm_alignr_epi8(p0b, p0a, 1);
            let s0b = _mm_srli_si128(p0b, 1);
            _mm_storeu_si128(p as *mut __m128i, s0a);
            _mm_storeu_si128(p.add(16) as *mut __m128i, s0b);
            p = p.add(23);
            core::ptr::write_unaligned(p as *mut u64, RESET_SPACE_INNER_U64);
            *p.add(8) = 0x8A;
            p = p.add(9);

            // Panel 1
            *p = b' ';
            p = p.add(1);
            core::ptr::write_unaligned(p as *mut u64, print_u64);
            p = p.add(print_len);
            let h1 = _mm_unpackhi_epi8(hi_hex, lo_hex);
            let p1a = _mm_or_si128(_mm_shuffle_epi8(h1, shuf_a), space_a);
            let p1b = _mm_or_si128(_mm_shuffle_epi8(h1, shuf_b), space_b);
            let s1a = _mm_alignr_epi8(p1b, p1a, 1);
            let s1b = _mm_srli_si128(p1b, 1);
            _mm_storeu_si128(p as *mut __m128i, s1a);
            _mm_storeu_si128(p.add(16) as *mut __m128i, s1b);
            p = p.add(23);
            core::ptr::write_unaligned(p as *mut u64, RESET_SPACE_OUTER_U64);
            *p.add(8) = 0x82;
            p = p.add(9);

            // Char panel 0: COLOR_PRINT + 8 chars + COLOR_RESET + "┊"
            core::ptr::write_unaligned(p as *mut u64, print_u64);
            p = p.add(print_len);
            core::ptr::write_unaligned(p as *mut u64, lo64);
            p = p.add(8);
            core::ptr::write_unaligned(p as *mut u64, RESET_INNER_U64);
            p = p.add(8);

            // Char panel 1: COLOR_PRINT + 8 chars + COLOR_RESET + "│\n"
            core::ptr::write_unaligned(p as *mut u64, print_u64);
            p = p.add(print_len);
            core::ptr::write_unaligned(p as *mut u64, hi64);
            p = p.add(8);
            core::ptr::write_unaligned(p as *mut u64, RESET_OUTER_U64);
            p = p.add(8);
            *p = b'\n';
            p = p.add(1);
        } else if all_five {
            // ULTRA-FAST SINGLE-U64-STORE PATH (5-byte ANSI codes)
            let b0 = *line_ptr as usize;
            let b1 = *line_ptr.add(1) as usize;
            let b2 = *line_ptr.add(2) as usize;
            let b3 = *line_ptr.add(3) as usize;
            let b4 = *line_ptr.add(4) as usize;
            let b5 = *line_ptr.add(5) as usize;
            let b6 = *line_ptr.add(6) as usize;
            let b7 = *line_ptr.add(7) as usize;
            let c0 = *byte_id.add(b0);
            let c1 = *byte_id.add(b1);
            let c2 = *byte_id.add(b2);
            let c3 = *byte_id.add(b3);
            let c4 = *byte_id.add(b4);
            let c5 = *byte_id.add(b5);
            let c6 = *byte_id.add(b6);
            let c7 = *byte_id.add(b7);

            // Hex panel 0 (bytes 0..8) — single-load branchless pointer cmov
            {
                let d1 = c1 != c0;
                let a1 = 3usize + (d1 as usize) * 5;
                let p1 = if d1 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *hc.add(b0));
                core::ptr::write_unaligned(p.add(8) as *mut u64, *p1.add(b1));
                p = p.add(8 + a1);

                let d2 = c2 != c1;
                let d3 = c3 != c2;
                let a2 = 3usize + (d2 as usize) * 5;
                let a3 = 3usize + (d3 as usize) * 5;
                let p2 = if d2 { hc } else { hp };
                let p3 = if d3 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *p2.add(b2));
                core::ptr::write_unaligned(p.add(a2) as *mut u64, *p3.add(b3));
                p = p.add(a2 + a3);

                let d4 = c4 != c3;
                let d5 = c5 != c4;
                let a4 = 3usize + (d4 as usize) * 5;
                let a5 = 3usize + (d5 as usize) * 5;
                let p4 = if d4 { hc } else { hp };
                let p5 = if d5 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *p4.add(b4));
                core::ptr::write_unaligned(p.add(a4) as *mut u64, *p5.add(b5));
                p = p.add(a4 + a5);

                let d6 = c6 != c5;
                let d7 = c7 != c6;
                let a6 = 3usize + (d6 as usize) * 5;
                let a7 = 3usize + (d7 as usize) * 5;
                let p6 = if d6 { hc } else { hp };
                let p7 = if d7 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *p6.add(b6));
                core::ptr::write_unaligned(p.add(a6) as *mut u64, *p7.add(b7));
                p = p.add(a6 + a7);
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_SPACE_INNER_U64);
            *p.add(8) = 0x8A;
            p = p.add(9);

            let b8 = *line_ptr.add(8) as usize;
            let b9 = *line_ptr.add(9) as usize;
            let b10 = *line_ptr.add(10) as usize;
            let b11 = *line_ptr.add(11) as usize;
            let b12 = *line_ptr.add(12) as usize;
            let b13 = *line_ptr.add(13) as usize;
            let b14 = *line_ptr.add(14) as usize;
            let b15 = *line_ptr.add(15) as usize;
            let c8 = *byte_id.add(b8);
            let c9 = *byte_id.add(b9);
            let c10 = *byte_id.add(b10);
            let c11 = *byte_id.add(b11);
            let c12 = *byte_id.add(b12);
            let c13 = *byte_id.add(b13);
            let c14 = *byte_id.add(b14);
            let c15 = *byte_id.add(b15);

            // Hex panel 1 (bytes 8..16)
            {
                let d9 = c9 != c8;
                let a9 = 3usize + (d9 as usize) * 5;
                let p9 = if d9 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *hc.add(b8));
                core::ptr::write_unaligned(p.add(8) as *mut u64, *p9.add(b9));
                p = p.add(8 + a9);

                let d10 = c10 != c9;
                let d11 = c11 != c10;
                let a10 = 3usize + (d10 as usize) * 5;
                let a11 = 3usize + (d11 as usize) * 5;
                let p10 = if d10 { hc } else { hp };
                let p11 = if d11 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *p10.add(b10));
                core::ptr::write_unaligned(p.add(a10) as *mut u64, *p11.add(b11));
                p = p.add(a10 + a11);

                let d12 = c12 != c11;
                let d13 = c13 != c12;
                let a12 = 3usize + (d12 as usize) * 5;
                let a13 = 3usize + (d13 as usize) * 5;
                let p12 = if d12 { hc } else { hp };
                let p13 = if d13 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *p12.add(b12));
                core::ptr::write_unaligned(p.add(a12) as *mut u64, *p13.add(b13));
                p = p.add(a12 + a13);

                let d14 = c14 != c13;
                let d15 = c15 != c14;
                let a14 = 3usize + (d14 as usize) * 5;
                let a15 = 3usize + (d15 as usize) * 5;
                let p14 = if d14 { hc } else { hp };
                let p15 = if d15 { hc } else { hp };
                core::ptr::write_unaligned(p as *mut u64, *p14.add(b14));
                core::ptr::write_unaligned(p.add(a14) as *mut u64, *p15.add(b15));
                p = p.add(a14 + a15);
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_SPACE_OUTER_U64);
            *p.add(8) = 0x82;
            p = p.add(9);

            // Char panel 0 (bytes 0..8)
            {
                let a0 = *cl.add(b0) as usize + 5;
                let d1 = c1 != c0;
                let a1 = *cl.add(b1) as usize + (d1 as usize) * 5;
                let p1 = if d1 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *cc.add(b0));
                core::ptr::write_unaligned(p.add(a0) as *mut u64, *p1.add(b1));
                p = p.add(a0 + a1);

                let d2 = c2 != c1;
                let d3 = c3 != c2;
                let a2 = *cl.add(b2) as usize + (d2 as usize) * 5;
                let a3 = *cl.add(b3) as usize + (d3 as usize) * 5;
                let p2 = if d2 { cc } else { cp };
                let p3 = if d3 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *p2.add(b2));
                core::ptr::write_unaligned(p.add(a2) as *mut u64, *p3.add(b3));
                p = p.add(a2 + a3);

                let d4 = c4 != c3;
                let d5 = c5 != c4;
                let a4 = *cl.add(b4) as usize + (d4 as usize) * 5;
                let a5 = *cl.add(b5) as usize + (d5 as usize) * 5;
                let p4 = if d4 { cc } else { cp };
                let p5 = if d5 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *p4.add(b4));
                core::ptr::write_unaligned(p.add(a4) as *mut u64, *p5.add(b5));
                p = p.add(a4 + a5);

                let d6 = c6 != c5;
                let d7 = c7 != c6;
                let a6 = *cl.add(b6) as usize + (d6 as usize) * 5;
                let a7 = *cl.add(b7) as usize + (d7 as usize) * 5;
                let p6 = if d6 { cc } else { cp };
                let p7 = if d7 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *p6.add(b6));
                core::ptr::write_unaligned(p.add(a6) as *mut u64, *p7.add(b7));
                p = p.add(a6 + a7);
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_INNER_U64);
            p = p.add(8);

            // Char panel 1 (bytes 8..16)
            {
                let a8 = *cl.add(b8) as usize + 5;
                let d9 = c9 != c8;
                let a9 = *cl.add(b9) as usize + (d9 as usize) * 5;
                let p9 = if d9 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *cc.add(b8));
                core::ptr::write_unaligned(p.add(a8) as *mut u64, *p9.add(b9));
                p = p.add(a8 + a9);

                let d10 = c10 != c9;
                let d11 = c11 != c10;
                let a10 = *cl.add(b10) as usize + (d10 as usize) * 5;
                let a11 = *cl.add(b11) as usize + (d11 as usize) * 5;
                let p10 = if d10 { cc } else { cp };
                let p11 = if d11 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *p10.add(b10));
                core::ptr::write_unaligned(p.add(a10) as *mut u64, *p11.add(b11));
                p = p.add(a10 + a11);

                let d12 = c12 != c11;
                let d13 = c13 != c12;
                let a12 = *cl.add(b12) as usize + (d12 as usize) * 5;
                let a13 = *cl.add(b13) as usize + (d13 as usize) * 5;
                let p12 = if d12 { cc } else { cp };
                let p13 = if d13 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *p12.add(b12));
                core::ptr::write_unaligned(p.add(a12) as *mut u64, *p13.add(b13));
                p = p.add(a12 + a13);

                let d14 = c14 != c13;
                let d15 = c15 != c14;
                let a14 = *cl.add(b14) as usize + (d14 as usize) * 5;
                let a15 = *cl.add(b15) as usize + (d15 as usize) * 5;
                let p14 = if d14 { cc } else { cp };
                let p15 = if d15 { cc } else { cp };
                core::ptr::write_unaligned(p as *mut u64, *p14.add(b14));
                core::ptr::write_unaligned(p.add(a14) as *mut u64, *p15.add(b15));
                p = p.add(a14 + a15);
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_OUTER_U64);
            p = p.add(8);
            *p = b'\n';
            p = p.add(1);
        } else {
            // General mixed-color fast path (custom short ANSI codes != 5 bytes)
            // Hex panel 0 (bytes 0..8)
            {
                let b0 = *line_ptr as usize;
                let mut curr = *byte_id.add(b0);
                *p = b' ';
                p = p.add(1);
                core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(curr as usize));
                p = p.add(*seq_len.add(curr as usize) as usize);
                core::ptr::write_unaligned(p as *mut u16, *hex_pair.add(b0));
                p = p.add(2);
                for i in 1..8 {
                    let b = *line_ptr.add(i) as usize;
                    let cid = *byte_id.add(b);
                    *p = b' ';
                    p = p.add(1);
                    let changed = (cid != curr) as usize;
                    curr = cid;
                    core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(cid as usize));
                    p = p.add(changed * (*seq_len.add(cid as usize) as usize));
                    core::ptr::write_unaligned(p as *mut u16, *hex_pair.add(b));
                    p = p.add(2);
                }
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_SPACE_INNER_U64);
            *p.add(8) = 0x8A;
            p = p.add(9);

            // Hex panel 1 (bytes 8..16)
            {
                let b8 = *line_ptr.add(8) as usize;
                let mut curr = *byte_id.add(b8);
                *p = b' ';
                p = p.add(1);
                core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(curr as usize));
                p = p.add(*seq_len.add(curr as usize) as usize);
                core::ptr::write_unaligned(p as *mut u16, *hex_pair.add(b8));
                p = p.add(2);
                for i in 9..16 {
                    let b = *line_ptr.add(i) as usize;
                    let cid = *byte_id.add(b);
                    *p = b' ';
                    p = p.add(1);
                    let changed = (cid != curr) as usize;
                    curr = cid;
                    core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(cid as usize));
                    p = p.add(changed * (*seq_len.add(cid as usize) as usize));
                    core::ptr::write_unaligned(p as *mut u16, *hex_pair.add(b));
                    p = p.add(2);
                }
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_SPACE_OUTER_U64);
            *p.add(8) = 0x82;
            p = p.add(9);

            // Char panel 0 (bytes 0..8)
            {
                let b0 = *line_ptr as usize;
                let mut curr = *byte_id.add(b0);
                core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(curr as usize));
                p = p.add(*seq_len.add(curr as usize) as usize);
                let e0 = *char_tbl.add(b0);
                core::ptr::write_unaligned(p as *mut u32, e0);
                p = p.add((e0 >> 24) as usize);
                for i in 1..8 {
                    let b = *line_ptr.add(i) as usize;
                    let cid = *byte_id.add(b);
                    let changed = (cid != curr) as usize;
                    curr = cid;
                    core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(cid as usize));
                    p = p.add(changed * (*seq_len.add(cid as usize) as usize));
                    let entry = *char_tbl.add(b);
                    core::ptr::write_unaligned(p as *mut u32, entry);
                    p = p.add((entry >> 24) as usize);
                }
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_INNER_U64);
            p = p.add(8);

            // Char panel 1 (bytes 8..16)
            {
                let b8 = *line_ptr.add(8) as usize;
                let mut curr = *byte_id.add(b8);
                core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(curr as usize));
                p = p.add(*seq_len.add(curr as usize) as usize);
                let e8 = *char_tbl.add(b8);
                core::ptr::write_unaligned(p as *mut u32, e8);
                p = p.add((e8 >> 24) as usize);
                for i in 9..16 {
                    let b = *line_ptr.add(i) as usize;
                    let cid = *byte_id.add(b);
                    let changed = (cid != curr) as usize;
                    curr = cid;
                    core::ptr::write_unaligned(p as *mut u64, *seq_u64.add(cid as usize));
                    p = p.add(changed * (*seq_len.add(cid as usize) as usize));
                    let entry = *char_tbl.add(b);
                    core::ptr::write_unaligned(p as *mut u32, entry);
                    p = p.add((entry >> 24) as usize);
                }
            }
            core::ptr::write_unaligned(p as *mut u64, RESET_OUTER_U64);
            p = p.add(8);
            *p = b'\n';
            p = p.add(1);
        }

        if squeezer != Squeezer::Disabled {
            let b0 = *line_ptr;
            let pat = (b0 as u64).wrapping_mul(0x0101_0101_0101_0101);
            if lo64 == pat && hi64 == pat {
                squeezer = Squeezer::Print;
                squeeze_byte = b0;
            }
        }

        pos += 16;
    }

    (p.offset_from(start) as usize, squeezer, squeeze_byte)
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
                let mut from = 0;
                while from < 8 {
                    out |= ((b >> from) & 1) << map[from];
                    from += 1;
                }
                char::from_u32(0x2800 + out as u32).unwrap()
            }
        }
    }
}

#[inline(always)]
unsafe fn write_byte_in_base(p: &mut *mut u8, b: u8, base: Base) {
    match base {
        Base::Hexadecimal => {
            core::ptr::write_unaligned(*p as *mut u16, HEX_PAIR[b as usize]);
            *p = (*p).add(2);
        }
        Base::Binary => {
            let mut shift = 7;
            loop {
                **p = b'0' + ((b >> shift) & 1);
                *p = (*p).add(1);
                if shift == 0 {
                    break;
                }
                shift -= 1;
            }
        }
        Base::Octal => {
            **p = b'0' + (b >> 6);
            *(*p).add(1) = b'0' + ((b >> 3) & 7);
            *(*p).add(2) = b'0' + (b & 7);
            *p = (*p).add(3);
        }
        Base::Decimal => {
            **p = b'0' + (b / 100);
            *(*p).add(1) = b'0' + ((b / 10) % 10);
            *(*p).add(2) = b'0' + (b % 10);
            *p = (*p).add(3);
        }
    }
}

/// Formats a single general line (complete, incomplete, squeezed `*`, or EOF-after-squeeze).
/// - If `is_squeeze_star` is true, prints a squeezed `*` line (`line` is ignored).
/// - Otherwise `line` has `0..=line_bytes` valid bytes; any remaining positions up to `line_bytes`
///   are padded identically to upstream `hexyl`.
pub unsafe fn format_general_line(
    line: &[u8],
    offset: u64,
    cfg: &FormatConfig,
    is_squeeze_star: bool,
    out: &mut [u8],
) -> usize {
    let start = out.as_mut_ptr();
    let mut p = start;
    let outer = outer_sep_bytes(cfg.border_style);
    let inner = inner_sep_bytes(cfg.border_style);
    let line_bytes = cfg.line_bytes();
    let group_size = cfg.group_size as usize;
    let base_digits = cfg.base_digits();

    // 1. Position panel
    write_bytes(&mut p, outer);
    if cfg.show_color {
        write_bytes(&mut p, cfg.palette.offset.as_slice());
    }
    if cfg.show_position_panel {
        if is_squeeze_star {
            *p = b'*';
            p = p.add(1);
            if cfg.show_color {
                write_bytes(&mut p, COLOR_RESET_BYTES);
            }
            write_repeat(&mut p, b" ", 7);
        } else {
            write_offset_hex(&mut p, offset);
            if cfg.show_color {
                write_bytes(&mut p, COLOR_RESET_BYTES);
            }
        }
        write_bytes(&mut p, outer);
    }

    // 2. Bytes panel
    let mut curr_color: Option<&[u8]> = None;
    let n = if is_squeeze_star { 0 } else { line.len() };

    for i in 0..line_bytes {
        if i < n {
            // Reorder index within group for little-endian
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
                *p = b' ';
                p = p.add(1);
            }
            if cfg.show_color {
                let col = byte_color_slice(b, cfg);
                if curr_color != Some(col) {
                    write_bytes(&mut p, col);
                    curr_color = Some(col);
                }
            }
            write_byte_in_base(&mut p, b, cfg.base);
        } else {
            // Squeezer::Print padding (used for both squeezed lines and incomplete tails)
            if !cfg.show_position_panel && i == 0 {
                if cfg.show_color {
                    write_bytes(&mut p, cfg.palette.offset.as_slice());
                }
                let mut ch_buf = [0u8; 4];
                let s = byte_to_char(b'*', cfg.character_table).encode_utf8(&mut ch_buf);
                write_bytes(&mut p, s.as_bytes());
                if cfg.show_color {
                    write_bytes(&mut p, COLOR_RESET_BYTES);
                }
            } else if i % group_size == 0 {
                *p = b' ';
                p = p.add(1);
            }
            write_repeat(&mut p, b" ", base_digits);
        }

        if i % 8 == 7 {
            if cfg.show_color {
                curr_color = None;
                write_bytes(&mut p, COLOR_RESET_BYTES);
            }
            *p = b' ';
            p = p.add(1);
            if i == line_bytes - 1 {
                write_bytes(&mut p, outer);
            } else {
                write_bytes(&mut p, inner);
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
                        write_bytes(&mut p, col);
                        curr_color = Some(col);
                    }
                }
                let s = byte_to_char(b, cfg.character_table).encode_utf8(&mut ch_buf);
                write_bytes(&mut p, s.as_bytes());
            } else {
                *p = b' ';
                p = p.add(1);
            }

            if i == line_bytes - 1 {
                if cfg.show_color {
                    write_bytes(&mut p, COLOR_RESET_BYTES);
                    curr_color = None;
                }
                write_bytes(&mut p, outer);
            } else if i % 8 == 7 {
                if cfg.show_color {
                    write_bytes(&mut p, COLOR_RESET_BYTES);
                    curr_color = None;
                }
                write_bytes(&mut p, inner);
            }
        }
    }

    *p = b'\n';
    p = p.add(1);
    p.offset_from(start) as usize
}

/// Formats full lines from `input` using the best available kernel (AVX2 fast path or general).
pub fn format_full_lines(
    input: &[u8],
    base_offset: u64,
    cfg: &FormatConfig,
    tables: &PackedColorTables,
    squeezer: Squeezer,
    squeeze_byte: u8,
    out: &mut [u8],
    use_avx2: bool,
) -> (usize, Squeezer, u8) {
    #[cfg(target_arch = "x86_64")]
    if use_avx2 && cfg.is_fast_default() {
        unsafe {
            if cfg.show_color {
                return format_chunk_fast_color_avx2(
                    input,
                    base_offset,
                    cfg,
                    tables,
                    squeezer,
                    squeeze_byte,
                    out,
                );
            } else {
                return format_chunk_fast_never_avx2(
                    input,
                    base_offset,
                    cfg,
                    squeezer,
                    squeeze_byte,
                    out,
                );
            }
        }
    }

    let line_len = cfg.line_bytes();
    let full_len = (input.len() / line_len) * line_len;
    let mut pos = 0usize;
    let mut out_pos = 0usize;
    let mut sq = squeezer;
    let mut sq_byte = squeeze_byte;

    while pos < full_len {
        if sq == Squeezer::Delete {
            #[cfg(target_arch = "x86_64")]
            if use_avx2 {
                let skipped = unsafe { skip_uniform_lines_avx2(&input[pos..full_len], sq_byte, line_len) };
                pos += skipped;
                if pos >= full_len {
                    break;
                }
                sq = Squeezer::Ignore;
            }
            if sq == Squeezer::Delete {
                if is_all_byte(&input[pos..pos + line_len], sq_byte) {
                    pos += line_len;
                    continue;
                } else {
                    sq = Squeezer::Ignore;
                }
            }
        }

        let line = &input[pos..pos + line_len];
        if sq == Squeezer::Print {
            if is_all_byte(line, sq_byte) {
                out_pos += unsafe {
                    format_general_line(&[], base_offset + pos as u64, cfg, true, &mut out[out_pos..])
                };
                sq = Squeezer::Delete;
                pos += line_len;
                continue;
            } else {
                sq = Squeezer::Ignore;
            }
        }

        out_pos += unsafe {
            format_general_line(line, base_offset + pos as u64, cfg, false, &mut out[out_pos..])
        };

        if sq != Squeezer::Disabled && is_all_byte(line, line[0]) {
            sq = Squeezer::Print;
            sq_byte = line[0];
        }
        pos += line_len;
    }

    (out_pos, sq, sq_byte)
}

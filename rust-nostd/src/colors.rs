#[allow(dead_code)]
pub const COLOR_RESET: &str = "\x1b[39m";
pub const COLOR_RESET_BYTES: &[u8] = b"\x1b[39m";

pub const DEFAULT_COLOR_NULL: &[u8] = b"\x1b[90m";
pub const DEFAULT_COLOR_OFFSET: &[u8] = b"\x1b[90m";
pub const DEFAULT_COLOR_ASCII_PRINTABLE: &[u8] = b"\x1b[36m";
pub const DEFAULT_COLOR_ASCII_WHITESPACE: &[u8] = b"\x1b[32m";
pub const DEFAULT_COLOR_ASCII_OTHER: &[u8] = b"\x1b[32m";
pub const DEFAULT_COLOR_NONASCII: &[u8] = b"\x1b[33m";

#[derive(Copy, Clone)]
pub struct ColorSeq {
    pub bytes: [u8; 24],
    pub len: u8,
}

impl ColorSeq {
    pub const fn from_slice(s: &[u8]) -> Self {
        let mut bytes = [0u8; 24];
        let mut i = 0;
        while i < s.len() && i < 24 {
            bytes[i] = s[i];
            i += 1;
        }
        Self {
            bytes,
            len: i as u8,
        }
    }

    #[inline(always)]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    #[inline(always)]
    pub fn as_u64(&self) -> u64 {
        u64::from_le_bytes([
            self.bytes[0],
            self.bytes[1],
            self.bytes[2],
            self.bytes[3],
            self.bytes[4],
            self.bytes[5],
            self.bytes[6],
            self.bytes[7],
        ])
    }
}

#[derive(Copy, Clone)]
pub struct ColorPalette {
    pub offset: ColorSeq,
    pub null: ColorSeq,
    pub ascii_printable: ColorSeq,
    pub ascii_whitespace: ColorSeq,
    pub ascii_other: ColorSeq,
    pub nonascii: ColorSeq,
    /// Deduplicated color sequences (up to 5 for Default scheme)
    pub seqs: [ColorSeq; 5],
    pub seq_u64: [u64; 5],
    pub seq_len: [u8; 5],
    /// Maps each byte 0..=255 to its deduplicated color ID in 0..5
    pub byte_id: [u8; 256],
    /// True if all 5 category colors + offset fit in <= 8 bytes
    pub all_short: bool,
}

impl ColorPalette {
    #[allow(dead_code)]
    pub fn default_palette() -> Self {
        Self::from_seqs(
            ColorSeq::from_slice(DEFAULT_COLOR_OFFSET),
            ColorSeq::from_slice(DEFAULT_COLOR_NULL),
            ColorSeq::from_slice(DEFAULT_COLOR_ASCII_PRINTABLE),
            ColorSeq::from_slice(DEFAULT_COLOR_ASCII_WHITESPACE),
            ColorSeq::from_slice(DEFAULT_COLOR_ASCII_OTHER),
            ColorSeq::from_slice(DEFAULT_COLOR_NONASCII),
        )
    }

    pub fn from_seqs(
        offset: ColorSeq,
        null: ColorSeq,
        ascii_printable: ColorSeq,
        ascii_whitespace: ColorSeq,
        ascii_other: ColorSeq,
        nonascii: ColorSeq,
    ) -> Self {
        let raw = [null, ascii_printable, ascii_whitespace, ascii_other, nonascii];
        let mut seqs = [ColorSeq::from_slice(b""); 5];
        let mut cat_to_id = [0u8; 5];
        let mut unique = 0usize;

        for c in 0..5 {
            let mut found = None;
            for u in 0..unique {
                if seqs[u].as_slice() == raw[c].as_slice() {
                    found = Some(u as u8);
                    break;
                }
            }
            if let Some(id) = found {
                cat_to_id[c] = id;
            } else {
                seqs[unique] = raw[c];
                cat_to_id[c] = unique as u8;
                unique += 1;
            }
        }

        let mut seq_u64 = [0u64; 5];
        let mut seq_len = [0u8; 5];
        let mut all_short = offset.len <= 8;
        for u in 0..unique {
            seq_u64[u] = seqs[u].as_u64();
            seq_len[u] = seqs[u].len;
            if seqs[u].len > 8 {
                all_short = false;
            }
        }

        let mut byte_id = [0u8; 256];
        let mut b = 0usize;
        while b < 256 {
            let v = b as u8;
            let cat = if v == 0x00 {
                0
            } else if v.is_ascii_graphic() {
                1
            } else if v.is_ascii_whitespace() {
                2
            } else if v.is_ascii() {
                3
            } else {
                4
            };
            byte_id[b] = cat_to_id[cat];
            b += 1;
        }

        Self {
            offset,
            null,
            ascii_printable,
            ascii_whitespace,
            ascii_other,
            nonascii,
            seqs,
            seq_u64,
            seq_len,
            byte_id,
            all_short,
        }
    }
}

fn push_u8_dec(buf: &mut [u8; 24], pos: &mut usize, v: u8) {
    if v >= 100 {
        buf[*pos] = b'0' + (v / 100);
        *pos += 1;
        buf[*pos] = b'0' + ((v / 10) % 10);
        *pos += 1;
        buf[*pos] = b'0' + (v % 10);
        *pos += 1;
    } else if v >= 10 {
        buf[*pos] = b'0' + (v / 10);
        *pos += 1;
        buf[*pos] = b'0' + (v % 10);
        *pos += 1;
    } else {
        buf[*pos] = b'0' + v;
        *pos += 1;
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn eq_ignore_case_and_sep(a: &[u8], b: &[u8]) -> bool {
    let mut i = 0;
    let mut j = 0;
    while i < a.len() && j < b.len() {
        let ca = a[i];
        if ca == b' ' || ca == b'_' || ca == b'-' {
            i += 1;
            continue;
        }
        let cb = b[j];
        if ca.to_ascii_lowercase() != cb {
            return false;
        }
        i += 1;
        j += 1;
    }
    while i < a.len() && (a[i] == b' ' || a[i] == b'_' || a[i] == b'-') {
        i += 1;
    }
    i == a.len() && j == b.len()
}

/// Parses an owo-colors DynColors string (ANSI name, #RRGGBB, or 0..255 xterm)
/// into its ANSI foreground escape sequence.
pub fn parse_color_seq(s: &[u8]) -> Option<ColorSeq> {
    if s.is_empty() {
        return None;
    }
    if s[0] == b'#' && s.len() == 7 {
        let r = (hex_nibble(s[1])? << 4) | hex_nibble(s[2])?;
        let g = (hex_nibble(s[3])? << 4) | hex_nibble(s[4])?;
        let b = (hex_nibble(s[5])? << 4) | hex_nibble(s[6])?;
        let mut out = [0u8; 24];
        out[..7].copy_from_slice(b"\x1b[38;2;");
        let mut pos = 7;
        push_u8_dec(&mut out, &mut pos, r);
        out[pos] = b';';
        pos += 1;
        push_u8_dec(&mut out, &mut pos, g);
        out[pos] = b';';
        pos += 1;
        push_u8_dec(&mut out, &mut pos, b);
        out[pos] = b'm';
        pos += 1;
        return Some(ColorSeq {
            bytes: out,
            len: pos as u8,
        });
    }
    // Check xterm 0..255
    if s.iter().all(|c| c.is_ascii_digit()) {
        let mut val: u16 = 0;
        for &c in s {
            val = val.checked_mul(10)?.checked_add((c - b'0') as u16)?;
            if val > 255 {
                return None;
            }
        }
        let mut out = [0u8; 24];
        out[..7].copy_from_slice(b"\x1b[38;5;");
        let mut pos = 7;
        push_u8_dec(&mut out, &mut pos, val as u8);
        out[pos] = b'm';
        pos += 1;
        return Some(ColorSeq {
            bytes: out,
            len: pos as u8,
        });
    }

    let code: &[u8] = if eq_ignore_case_and_sep(s, b"black") {
        b"\x1b[30m"
    } else if eq_ignore_case_and_sep(s, b"red") {
        b"\x1b[31m"
    } else if eq_ignore_case_and_sep(s, b"green") {
        b"\x1b[32m"
    } else if eq_ignore_case_and_sep(s, b"yellow") {
        b"\x1b[33m"
    } else if eq_ignore_case_and_sep(s, b"blue") {
        b"\x1b[34m"
    } else if eq_ignore_case_and_sep(s, b"magenta") {
        b"\x1b[35m"
    } else if eq_ignore_case_and_sep(s, b"cyan") {
        b"\x1b[36m"
    } else if eq_ignore_case_and_sep(s, b"white") {
        b"\x1b[37m"
    } else if eq_ignore_case_and_sep(s, b"default") {
        b"\x1b[39m"
    } else if eq_ignore_case_and_sep(s, b"brightblack") {
        b"\x1b[90m"
    } else if eq_ignore_case_and_sep(s, b"brightred") {
        b"\x1b[91m"
    } else if eq_ignore_case_and_sep(s, b"brightgreen") {
        b"\x1b[92m"
    } else if eq_ignore_case_and_sep(s, b"brightyellow") {
        b"\x1b[93m"
    } else if eq_ignore_case_and_sep(s, b"brightblue") {
        b"\x1b[94m"
    } else if eq_ignore_case_and_sep(s, b"brightmagenta") {
        b"\x1b[95m"
    } else if eq_ignore_case_and_sep(s, b"brightcyan") {
        b"\x1b[96m"
    } else if eq_ignore_case_and_sep(s, b"brightwhite") {
        b"\x1b[97m"
    } else {
        return None;
    };
    Some(ColorSeq::from_slice(code))
}

pub const COLOR_NULL_RGB: &[u8] = &rgb_bytes(100, 100, 100);

pub const COLOR_DEL: &[u8] = &rgb_bytes(64, 128, 0);

pub const COLOR_GRADIENT_NONASCII: [[u8; 19]; 128] =
    generate_color_gradient(&[(255, 0, 0, 0.0), (255, 255, 0, 0.66), (255, 255, 255, 1.0)]);

pub const COLOR_GRADIENT_ASCII_NONPRINTABLE: [[u8; 19]; 31] =
    generate_color_gradient(&[(255, 0, 255, 0.0), (128, 0, 255, 1.0)]);

pub const COLOR_GRADIENT_ASCII_PRINTABLE: [[u8; 19]; 95] =
    generate_color_gradient(&[(0, 128, 255, 0.0), (0, 255, 128, 1.0)]);

const fn as_dec(byte: u8) -> [u8; 3] {
    [
        b'0' + (byte / 100),
        b'0' + ((byte % 100) / 10),
        b'0' + (byte % 10),
    ]
}

const fn rgb_bytes(r: u8, g: u8, b: u8) -> [u8; 19] {
    let mut buf = *b"\x1b[38;2;rrr;ggg;bbbm";

    buf[7] = as_dec(r)[0];
    buf[8] = as_dec(r)[1];
    buf[9] = as_dec(r)[2];

    buf[11] = as_dec(g)[0];
    buf[12] = as_dec(g)[1];
    buf[13] = as_dec(g)[2];

    buf[15] = as_dec(b)[0];
    buf[16] = as_dec(b)[1];
    buf[17] = as_dec(b)[2];

    buf
}

const fn generate_color_gradient<const N: usize>(stops: &[(u8, u8, u8, f64)]) -> [[u8; 19]; N] {
    let mut out = [rgb_bytes(0, 0, 0); N];

    assert!(stops.len() >= 2, "need at least two stops for the gradient");

    let mut byte = 0;
    while byte < N {
        let relative_byte = byte as f64 / N as f64;

        let mut i = 1;
        while i < stops.len() && stops[i].3 < relative_byte {
            i += 1;
        }
        if i >= stops.len() {
            i = stops.len() - 1;
        }
        let prev_stop = stops[i - 1];
        let stop = stops[i];
        let diff = stop.3 - prev_stop.3;
        let t = (relative_byte - prev_stop.3) / diff;

        let r = (prev_stop.0 as f64 + (t * (stop.0 as f64 - prev_stop.0 as f64))) as u8;
        let g = (prev_stop.1 as f64 + (t * (stop.1 as f64 - prev_stop.1 as f64))) as u8;
        let b = (prev_stop.2 as f64 + (t * (stop.2 as f64 - prev_stop.2 as f64))) as u8;

        out[byte] = rgb_bytes(r, g, b);

        byte += 1;
    }

    out
}

#[rustfmt::skip]
pub const CP437: [char; 256] = [
    '⋄','☺','☻','♥','♦','♣','♠','•','◘','○','◙','♂','♀','♪','♫','☼',
    '►','◄','↕','‼','¶','§','▬','↨','↑','↓','→','←','∟','↔','▲','▼',
    ' ','!','"','#','$','%','&','\'','(',')','*','+',',','-','.','/',
    '0','1','2','3','4','5','6','7','8','9',':',';','<','=','>','?',
    '@','A','B','C','D','E','F','G','H','I','J','K','L','M','N','O',
    'P','Q','R','S','T','U','V','W','X','Y','Z','[','\\',']','^','_',
    '`','a','b','c','d','e','f','g','h','i','j','k','l','m','n','o',
    'p','q','r','s','t','u','v','w','x','y','z','{','|','}','~','⌂',
    'Ç','ü','é','â','ä','à','å','ç','ê','ë','è','ï','î','ì','Ä','Å',
    'É','æ','Æ','ô','ö','ò','û','ù','ÿ','Ö','Ü','¢','£','¥','₧','ƒ',
    'á','í','ó','ú','ñ','Ñ','ª','º','¿','⌐','¬','½','¼','¡','«','»',
    '░','▒','▓','│','┤','╡','╢','╖','╕','╣','║','╗','╝','╜','╛','┐',
    '└','┴','┬','├','─','┼','╞','╟','╚','╔','╩','╦','╠','═','╬','╧',
    '╨','╤','╥','╙','╘','╒','╓','╫','╪','┘','┌','█','▄','▌','▐','▀',
    'α','ß','Γ','π','Σ','σ','µ','τ','Φ','Θ','Ω','δ','∞','φ','ε','∩',
    '≡','±','≥','≤','⌠','⌡','÷','≈','°','∙','·','√','ⁿ','²','■','ﬀ',
];

#[rustfmt::skip]
pub const CP1047: [char; 256] = [
    '.','.','.','.','.','.','.','.','.','.','.','.','.','.','.','.',
    '.','.','.','.','.','.','.','.','.','.','.','.','.','.','.','.',
    '.','.','.','.','.','.','.','.','.','.','.','.','.','.','.','.',
    '.','.','.','.','.','.','.','.','.','.','.','.','.','.','.','.',
    ' ','.','.','.','.','.','.','.','.','.','$','.','<','(','+','|',
    '&','.','.','.','.','.','.','.','.','.','!','$','*',')',';','.',
    '-','/','.','.','.','.','.','.','.','.','.',',','%','_','>','?',
    '.','.','.','.','.','.','.','.','.','.',':','#','@','\'','=','.',
    '.','a','b','c','d','e','f','g','h','i','.','{','.','(','+','.',
    '.','j','k','l','m','n','o','p','q','r','.','}','.',')','.','.',
    '.','~','s','t','u','v','w','x','y','z','.','.','.','.','.','.',
    '.','.','.','.','.','.','.','.','.','.','[',']','.','.','.','-',
    '{','A','B','C','D','E','F','G','H','I','.','.','.','.','.','.',
    '}','J','K','L','M','N','O','P','Q','R','.','.','.','.','.','.',
    '.','.','S','T','U','V','W','X','Y','Z','.','.','.','.','.','.',
    '0','1','2','3','4','5','6','7','8','9','.','.','.','.','.','.'
];

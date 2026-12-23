// Fair Rust backport of bhexyl's architectural & algorithmic improvements:
// 1. Batched large-buffer I/O (zero per-byte BufWriter::write_all calls)
// 2. Pre-initialized stack row templates with unrolled hex & branchless glyph/color stores
// 3. Fast 64-byte unrolled squeeze skipping
// 4. Multi-threaded parallel chunk formatting via std::thread::scope with 2-row lookback squeezing
//    and pre-allocated reusable worker buffers (zero external crates, zero unsafe).

use std::env;
use std::fs::File;
use std::io::{self, Read, Write};
use std::thread;

const HEX: [u8; 16] = *b"0123456789abcdef";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Squeezer {
    Ignore,
    Print,
    Delete,
    Disabled,
}

#[derive(Clone, Copy)]
struct Glyph {
    utf8: [u8; 4],
    len: u8,
    is_space: bool,
}

struct Tables {
    glyphs: [Glyph; 256],
    color_id: [u8; 256],
    seqs: [[u8; 5]; 5],
}

fn build_tables() -> Tables {
    let mut glyphs = [Glyph { utf8: [0; 4], len: 1, is_space: false }; 256];
    let mut color_id = [0u8; 256];
    // 0: null (\x1b[90m), 1: printable (\x1b[36m), 2: whitespace/other (\x1b[32m), 3: nonascii (\x1b[33m)
    let seqs: [[u8; 5]; 5] = [
        *b"\x1b[90m",
        *b"\x1b[36m",
        *b"\x1b[32m",
        *b"\x1b[33m",
        *b"\x1b[39m",
    ];
    for i in 0..256usize {
        let b = i as u8;
        let (ch, cid) = if b == 0 {
            ('⋄', 0)
        } else if b.is_ascii_graphic() {
            (b as char, 1)
        } else if b == b' ' {
            (' ', 2)
        } else if b.is_ascii_whitespace() {
            ('_', 2)
        } else if b.is_ascii() {
            ('•', 2)
        } else {
            ('×', 3)
        };
        let mut buf = [0u8; 4];
        let len = ch.encode_utf8(&mut buf).len() as u8;
        glyphs[i] = Glyph {
            utf8: buf,
            len,
            is_space: b == b' ',
        };
        color_id[i] = cid;
    }
    Tables { glyphs, color_id, seqs }
}

#[inline(always)]
fn row16_all_eq(data: &[u8], off: usize, b: u8) -> bool {
    let target = u64::from_ne_bytes([b; 8]);
    let w0 = u64::from_ne_bytes(data[off..off + 8].try_into().unwrap());
    let w1 = u64::from_ne_bytes(data[off + 8..off + 16].try_into().unwrap());
    w0 == target && w1 == target
}

fn lookback_squeezer(data: &[u8], start: usize, use_squeeze: bool) -> (Squeezer, u8) {
    if !use_squeeze {
        return (Squeezer::Disabled, 0);
    }
    if start < 16 {
        return (Squeezer::Ignore, 0);
    }
    let prev_b = data[start - 16];
    if !row16_all_eq(data, start - 16, prev_b) {
        return (Squeezer::Ignore, 0);
    }
    if start >= 32 && row16_all_eq(data, start - 32, prev_b) {
        return (Squeezer::Delete, prev_b);
    }
    (Squeezer::Print, prev_b)
}

#[inline(always)]
fn fmt_row16_nocolor(dst: &mut Vec<u8>, row: &mut [u8; 160], b: &[u8; 16], disp_off: u32, tables: &Tables) {
    row[3] = HEX[((disp_off >> 28) & 0xf) as usize];
    row[4] = HEX[((disp_off >> 24) & 0xf) as usize];
    row[5] = HEX[((disp_off >> 20) & 0xf) as usize];
    row[6] = HEX[((disp_off >> 16) & 0xf) as usize];
    row[7] = HEX[((disp_off >> 12) & 0xf) as usize];
    row[8] = HEX[((disp_off >> 8) & 0xf) as usize];
    row[9] = HEX[((disp_off >> 4) & 0xf) as usize];
    row[10] = HEX[(disp_off & 0xf) as usize];

    for i in 0..8 {
        let bv = b[i] as usize;
        row[15 + i * 3] = HEX[bv >> 4];
        row[16 + i * 3] = HEX[bv & 0xf];
    }
    for i in 0..8 {
        let bv = b[8 + i] as usize;
        row[43 + i * 3] = HEX[bv >> 4];
        row[44 + i * 3] = HEX[bv & 0xf];
    }

    // Fast all-printable-ASCII check
    if b.iter().all(|&x| (0x20..=0x7e).contains(&x)) {
        row[70..78].copy_from_slice(&b[0..8]);
        row[78..81].copy_from_slice(&[0xe2, 0x94, 0x8a]);
        row[81..89].copy_from_slice(&b[8..16]);
        row[89..93].copy_from_slice(&[0xe2, 0x94, 0x82, b'\n']);
        dst.extend_from_slice(&row[..93]);
        return;
    }

    let mut r = 70usize;
    for i in 0..8 {
        let g = tables.glyphs[b[i] as usize];
        row[r..r + 4].copy_from_slice(&g.utf8);
        r += g.len as usize;
    }
    row[r..r + 3].copy_from_slice(&[0xe2, 0x94, 0x8a]);
    r += 3;
    for i in 8..16 {
        let g = tables.glyphs[b[i] as usize];
        row[r..r + 4].copy_from_slice(&g.utf8);
        r += g.len as usize;
    }
    row[r..r + 4].copy_from_slice(&[0xe2, 0x94, 0x82, b'\n']);
    dst.extend_from_slice(&row[..r + 4]);
}

#[inline(always)]
fn fmt_row16_color(dst: &mut Vec<u8>, crow: &mut [u8; 352], b: &[u8; 16], disp_off: u32, tables: &Tables) {
    crow[8] = HEX[((disp_off >> 28) & 0xf) as usize];
    crow[9] = HEX[((disp_off >> 24) & 0xf) as usize];
    crow[10] = HEX[((disp_off >> 20) & 0xf) as usize];
    crow[11] = HEX[((disp_off >> 16) & 0xf) as usize];
    crow[12] = HEX[((disp_off >> 12) & 0xf) as usize];
    crow[13] = HEX[((disp_off >> 8) & 0xf) as usize];
    crow[14] = HEX[((disp_off >> 4) & 0xf) as usize];
    crow[15] = HEX[(disp_off & 0xf) as usize];

    let mut r = 24usize;
    let mut curr = 255u8;
    for i in 0..8 {
        let bv = b[i] as usize;
        crow[r] = b' ';
        r += 1;
        let cid = tables.color_id[bv];
        crow[r..r + 5].copy_from_slice(&tables.seqs[cid as usize]);
        r += if curr != cid { 5 } else { 0 };
        curr = cid;
        crow[r] = HEX[bv >> 4];
        crow[r + 1] = HEX[bv & 0xf];
        r += 2;
    }
    crow[r..r + 9].copy_from_slice(b"\x1b[39m \xe2\x94\x8a");
    r += 9;
    curr = 255;

    for i in 8..16 {
        let bv = b[i] as usize;
        crow[r] = b' ';
        r += 1;
        let cid = tables.color_id[bv];
        crow[r..r + 5].copy_from_slice(&tables.seqs[cid as usize]);
        r += if curr != cid { 5 } else { 0 };
        curr = cid;
        crow[r] = HEX[bv >> 4];
        crow[r + 1] = HEX[bv & 0xf];
        r += 2;
    }
    crow[r..r + 9].copy_from_slice(b"\x1b[39m \xe2\x94\x82");
    r += 9;
    curr = 255;

    for i in 0..8 {
        let bv = b[i] as usize;
        let g = tables.glyphs[bv];
        let cid = tables.color_id[bv];
        let need_c = !g.is_space && curr != cid;
        crow[r..r + 5].copy_from_slice(&tables.seqs[cid as usize]);
        r += if need_c { 5 } else { 0 };
        if need_c { curr = cid; }
        crow[r..r + 4].copy_from_slice(&g.utf8);
        r += g.len as usize;
    }
    if curr != 255 {
        crow[r..r + 5].copy_from_slice(b"\x1b[39m");
        r += 5;
        curr = 255;
    }
    crow[r..r + 3].copy_from_slice(&[0xe2, 0x94, 0x8a]);
    r += 3;

    for i in 8..16 {
        let bv = b[i] as usize;
        let g = tables.glyphs[bv];
        let cid = tables.color_id[bv];
        let need_c = !g.is_space && curr != cid;
        crow[r..r + 5].copy_from_slice(&tables.seqs[cid as usize]);
        r += if need_c { 5 } else { 0 };
        if need_c { curr = cid; }
        crow[r..r + 4].copy_from_slice(&g.utf8);
        r += g.len as usize;
    }
    if curr != 255 {
        crow[r..r + 5].copy_from_slice(b"\x1b[39m");
        r += 5;
    }
    crow[r..r + 4].copy_from_slice(&[0xe2, 0x94, 0x82, b'\n']);
    dst.extend_from_slice(&crow[..r + 4]);
}

fn push_squeeze_star(dst: &mut Vec<u8>, show_color: bool) {
    if show_color {
        dst.extend_from_slice("│\x1b[90m*       \x1b[39m│                         ┊                         │        ┊        │\n".as_bytes());
    } else {
        dst.extend_from_slice("│*       │                         ┊                         │        ┊        │\n".as_bytes());
    }
}

fn format_chunk(data: &[u8], start: usize, end: usize, mut sq: Squeezer, mut sqb: u8, show_color: bool, use_squeeze: bool, tables: &Tables, out: &mut Vec<u8>) {
    out.clear();
    let mut row = [0u8; 160];
    row[0..3].copy_from_slice("│".as_bytes());
    row[11..14].copy_from_slice("│".as_bytes());
    for i in 0..8 { row[14 + i * 3] = b' '; }
    row[38..42].copy_from_slice(" ┊".as_bytes());
    for i in 0..8 { row[42 + i * 3] = b' '; }
    row[66..70].copy_from_slice(" │".as_bytes());

    let mut crow = [0u8; 352];
    crow[0..3].copy_from_slice("│".as_bytes());
    crow[3..8].copy_from_slice(b"\x1b[90m");
    crow[16..24].copy_from_slice("\x1b[39m│".as_bytes());

    let mut pos = start;
    while pos + 16 <= end {
        if sq == Squeezer::Delete {
            let target = u64::from_ne_bytes([sqb; 8]);
            while pos + 64 <= end {
                let mut ok = true;
                for k in 0..8 {
                    let w = u64::from_ne_bytes(data[pos + k * 8..pos + k * 8 + 8].try_into().unwrap());
                    if w != target { ok = false; break; }
                }
                if ok { pos += 64; } else { break; }
            }
            while pos + 16 <= end && row16_all_eq(data, pos, sqb) {
                pos += 16;
            }
            if pos + 16 > end { break; }
            sq = Squeezer::Ignore;
        }
        if sq == Squeezer::Print {
            if row16_all_eq(data, pos, sqb) {
                push_squeeze_star(out, show_color);
                pos += 16;
                sq = Squeezer::Delete;
                continue;
            } else {
                sq = Squeezer::Ignore;
            }
        }
        let b: &[u8; 16] = data[pos..pos + 16].try_into().unwrap();
        if show_color {
            fmt_row16_color(out, &mut crow, b, pos as u32, tables);
        } else {
            fmt_row16_nocolor(out, &mut row, b, pos as u32, tables);
        }
        if use_squeeze && row16_all_eq(data, pos, b[0]) {
            sq = Squeezer::Print;
            sqb = b[0];
        }
        pos += 16;
    }
}

fn main() -> io::Result<()> {
    let mut show_color = true;
    let mut use_squeeze = true;
    let mut file_path: Option<String> = None;
    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--color=never" => show_color = false,
            "--color=always" | "--color=force" => show_color = true,
            "-v" | "--no-squeezing" => use_squeeze = false,
            _ => file_path = Some(a),
        }
    }
    let path = file_path.expect("usage: rhexyl [--color=never|always] [-v] FILE");
    let mut data = Vec::new();
    File::open(&path)?.read_to_end(&mut data)?;

    let tables = build_tables();
    let mut stdout = io::stdout().lock();
    stdout.write_all("┌────────┬─────────────────────────┬─────────────────────────┬────────┬────────┐\n".as_bytes())?;

    let full_end = (data.len() / 16) * 16;
    let n_threads = thread::available_parallelism().map(|n| n.get()).unwrap_or(12).min(12);
    let mut bufs: Vec<Vec<u8>> = (0..n_threads).map(|_| Vec::new()).collect();
    let base_chunk = 65536usize;
    let mut chunk_bytes = base_chunk;
    let mut cursor = 0usize;

    while cursor < full_end {
        let mut specs = Vec::with_capacity(n_threads);
        while specs.len() < n_threads && cursor < full_end {
            let end_c = (cursor + chunk_bytes).min(full_end);
            let (sq, sqb) = lookback_squeezer(&data, cursor, use_squeeze);
            specs.push((cursor, end_c, sq, sqb));
            cursor = end_c;
        }
        let active = specs.len();
        thread::scope(|s| {
            for (slot, &(st, en, sq, sqb)) in bufs[..active].iter_mut().zip(specs.iter()) {
                let d_ref = &data[..];
                let t_ref = &tables;
                s.spawn(move || {
                    format_chunk(d_ref, st, en, sq, sqb, show_color, use_squeeze, t_ref, slot);
                });
            }
        });
        let mut batch_out = 0usize;
        for buf in &bufs[..active] {
            batch_out += buf.len();
            if !buf.is_empty() {
                stdout.write_all(buf)?;
            }
        }
        if batch_out < 4096 {
            chunk_bytes = (chunk_bytes << 2).min(16 * 1024 * 1024);
        } else {
            chunk_bytes = base_chunk;
        }
    }

    stdout.write_all("└────────┴─────────────────────────┴─────────────────────────┴────────┴────────┘\n".as_bytes())?;
    stdout.flush()?;
    Ok(())
}

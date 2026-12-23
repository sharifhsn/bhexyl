use std::fs::File;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::FileExt;

use fearless_simd::Level;
use rayon::prelude::*;

use crate::engine::{
    compute_squeezer_state_at, format_border, format_empty, format_full_lines,
    format_general_line, FormatConfig, PackedColorTables, Squeezer, HEX_PAIR,
};

/// Upper bound on total parallel output buffer memory across all worker slots.
const MAX_BATCH_OUT_BYTES: usize = 16 * 1024 * 1024;
const TARGET_SLOT_OUT_BYTES: usize = 512 * 1024;

fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<usize> {
    let mut total = 0usize;
    while !buf.is_empty() {
        match file.read_at(buf, offset) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                offset += n as u64;
                buf = &mut buf[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

/// Formats a regular file via 100% safe `FileExt::read_at` (`pread`).
/// Stays single-threaded on small inputs (< 1 MiB) and TTYs; uses bounded-memory
/// `rayon` batches across all flag combinations for large non-TTY files.
pub fn run_regular_file(
    file: &File,
    file_size: u64,
    skip_offset: u64,
    limit: Option<u64>,
    display_offset: u64,
    cfg: &FormatConfig,
) -> io::Result<()> {
    let avail = file_size.saturating_sub(skip_offset);
    let eff_len = match limit {
        Some(l) => avail.min(l),
        None => avail,
    } as usize;

    let stdout_handle = io::stdout();
    let stdout_is_tty = stdout_handle.is_terminal();
    let mut stdout = stdout_handle.lock();

    let max_line = cfg.max_bytes_per_line();
    let header_cap = max_line.max(1024) + 128;

    if eff_len == 0 {
        let mut buf = vec![0u8; header_cap * 3];
        let n = format_empty(cfg, &mut buf);
        return stdout.write_all(&buf[..n]);
    }

    let level = Level::new();
    let tables = PackedColorTables::build(cfg);
    let line_len = cfg.line_bytes();
    let full_len = (eff_len / line_len) * line_len;
    let tail_len = eff_len - full_len;

    let mut hdr_buf = vec![0u8; header_cap];
    let hdr_n = format_border(cfg, true, &mut hdr_buf);
    if hdr_n > 0 {
        stdout.write_all(&hdr_buf[..hdr_n])?;
    }

    let use_mt = !stdout_is_tty && full_len >= 1024 * 1024 && line_len <= 256;
    let final_sq = run_pread_body(
        &mut stdout,
        file,
        skip_offset,
        full_len,
        display_offset,
        cfg,
        &tables,
        level,
        use_mt,
        stdout_is_tty,
    )?;

    if tail_len > 0 {
        let mut tail_buf = vec![0u8; tail_len];
        read_exact_at(file, &mut tail_buf, skip_offset + full_len as u64)?;
        let n = format_general_line(
            &tail_buf,
            display_offset + full_len as u64,
            cfg,
            &tables,
            false,
            &mut hdr_buf,
        );
        stdout.write_all(&hdr_buf[..n])?;
    } else if final_sq == Squeezer::Delete {
        let n = format_general_line(
            &[],
            display_offset + full_len as u64,
            cfg,
            &tables,
            false,
            &mut hdr_buf,
        );
        stdout.write_all(&hdr_buf[..n])?;
    }

    let ftr_n = format_border(cfg, false, &mut hdr_buf);
    if ftr_n > 0 {
        stdout.write_all(&hdr_buf[..ftr_n])?;
    }
    stdout.flush()
}

#[allow(clippy::too_many_arguments)]
fn run_pread_body<W: Write>(
    stdout: &mut W,
    file: &File,
    skip_offset: u64,
    full_len: usize,
    display_offset: u64,
    cfg: &FormatConfig,
    tables: &PackedColorTables,
    level: Level,
    use_mt: bool,
    stdout_is_tty: bool,
) -> io::Result<Squeezer> {
    let line_len = cfg.line_bytes();
    let max_line = cfg.max_bytes_per_line();

    if full_len == 0 {
        return Ok(if cfg.use_squeeze {
            Squeezer::Ignore
        } else {
            Squeezer::Disabled
        });
    }

    if use_mt {
        // Bound per-slot and total batch output buffers so wide modes (--panels=8 -b binary)
        // never blow up RSS, while still allowing 256 KiB chunks on huge uniform files.
        let max_lines_for_budget = (TARGET_SLOT_OUT_BYTES / max_line).max(16);
        let desired_in = if full_len >= 128 * 1024 * 1024 {
            256 * 1024usize
        } else {
            32 * 1024usize
        };
        let lines_per_chunk = (desired_in / line_len)
            .clamp(16, max_lines_for_budget)
            .max(1);
        let chunk_bytes = lines_per_chunk * line_len;
        let num_chunks = full_len.div_ceil(chunk_bytes);
        let out_buf_cap = lines_per_chunk * max_line + 128;
        let prefix_max = 2 * line_len;

        let max_slots = (MAX_BATCH_OUT_BYTES / out_buf_cap).clamp(1, 32);
        let batch_size = max_slots.min(num_chunks);
        let mut batch: Vec<(Vec<u8>, Vec<u8>, io::Result<usize>)> = (0..batch_size)
            .map(|_| (vec![0u8; prefix_max + chunk_bytes], vec![0u8; out_buf_cap], Ok(0)))
            .collect();

        let mut batch_start = 0usize;
        while batch_start < num_chunks {
            let count = (num_chunks - batch_start).min(batch_size);
            batch[..count]
                .par_iter_mut()
                .enumerate()
                .for_each(|(i, (in_buf, out_buf, res))| {
                    let cid = batch_start + i;
                    let start = cid * chunk_bytes;
                    let end = (start + chunk_bytes).min(full_len);
                    let chunk_len = end - start;
                    let pre = start.min(prefix_max);
                    let read_off = skip_offset + (start - pre) as u64;
                    if let Err(e) = read_exact_at(file, &mut in_buf[..pre + chunk_len], read_off) {
                        *res = Err(e);
                        return;
                    }
                    let (sq, sq_byte) = compute_squeezer_state_at(
                        &in_buf[..pre + chunk_len],
                        pre,
                        line_len,
                        cfg.use_squeeze,
                    );
                    let (w, _, _) = format_full_lines(
                        &in_buf[pre..pre + chunk_len],
                        display_offset + start as u64,
                        cfg,
                        tables,
                        sq,
                        sq_byte,
                        out_buf,
                        level,
                    );
                    *res = Ok(w);
                });

            for (_, out_buf, res) in &mut batch[..count] {
                let w = match res {
                    Ok(w) => *w,
                    Err(e) => return Err(io::Error::new(e.kind(), e.to_string())),
                };
                if w > 0 {
                    stdout.write_all(&out_buf[..w])?;
                }
            }
            batch_start += count;
        }

        if cfg.use_squeeze && full_len >= line_len {
            let pre = full_len.min(2 * line_len);
            let mut tail_ctx = vec![0u8; pre];
            read_exact_at(file, &mut tail_ctx, skip_offset + (full_len - pre) as u64)?;
            let (sq, _) = compute_squeezer_state_at(&tail_ctx, pre, line_len, true);
            Ok(sq)
        } else {
            Ok(Squeezer::Disabled)
        }
    } else {
        let target_chunk = if stdout_is_tty { 4 * 1024 } else { 32 * 1024 };
        let chunk_bytes = ((target_chunk / line_len).max(1)) * line_len;
        let out_buf_cap = (chunk_bytes / line_len) * max_line + 128;
        let mut in_buf = vec![0u8; chunk_bytes];
        let mut out_buf = vec![0u8; out_buf_cap];
        let mut pos = 0usize;
        let mut sq = if cfg.use_squeeze {
            Squeezer::Ignore
        } else {
            Squeezer::Disabled
        };
        let mut sq_byte = 0u8;
        while pos < full_len {
            let take = (full_len - pos).min(chunk_bytes);
            read_exact_at(file, &mut in_buf[..take], skip_offset + pos as u64)?;
            let (w, nsq, nsqb) = format_full_lines(
                &in_buf[..take],
                display_offset + pos as u64,
                cfg,
                tables,
                sq,
                sq_byte,
                &mut out_buf,
                level,
            );
            sq = nsq;
            sq_byte = nsqb;
            if w > 0 {
                stdout.write_all(&out_buf[..w])?;
            }
            pos += take;
        }
        Ok(sq)
    }
}

/// Unified streaming formatter for stdin, pipes, non-regular inputs, and library `Printer::print_all`.
pub fn stream_to_writer<R: Read, W: Write>(
    mut reader: R,
    writer: &mut W,
    limit: Option<u64>,
    display_offset: u64,
    cfg: &FormatConfig,
) -> io::Result<()> {
    let level = Level::new();
    let tables = PackedColorTables::build(cfg);
    let line_len = cfg.line_bytes();
    let max_line = cfg.max_bytes_per_line();
    let in_cap = ((64 * 1024usize / line_len).max(1)) * line_len;
    let out_cap = ((in_cap / line_len) * max_line + 128).max(max_line * 3 + 1024);

    let mut in_buf = vec![0u8; in_cap];
    let mut out_buf = vec![0u8; out_cap];
    let mut rem = limit;
    let mut buffered = 0usize;
    let mut is_empty = true;
    let mut idx = 0u64;
    let mut sq = if cfg.use_squeeze {
        Squeezer::Ignore
    } else {
        Squeezer::Disabled
    };
    let mut sq_byte = 0u8;

    loop {
        let max_read = match rem {
            Some(0) => 0,
            Some(r) => (r as usize).min(in_cap - buffered),
            None => in_cap - buffered,
        };
        let n = if max_read == 0 {
            0
        } else {
            reader.read(&mut in_buf[buffered..buffered + max_read])?
        };
        if let Some(ref mut r) = rem {
            *r -= n as u64;
        }
        buffered += n;

        if n == 0 {
            if is_empty {
                let wn = format_empty(cfg, &mut out_buf);
                writer.write_all(&out_buf[..wn])?;
                return writer.flush();
            }
            let mut wn = 0usize;
            if buffered > 0 {
                wn += format_general_line(
                    &in_buf[..buffered],
                    display_offset + idx,
                    cfg,
                    &tables,
                    false,
                    &mut out_buf[wn..],
                );
            } else if sq == Squeezer::Delete {
                wn += format_general_line(
                    &[],
                    display_offset + idx,
                    cfg,
                    &tables,
                    false,
                    &mut out_buf[wn..],
                );
            }
            wn += format_border(cfg, false, &mut out_buf[wn..]);
            if wn > 0 {
                writer.write_all(&out_buf[..wn])?;
            }
            return writer.flush();
        }

        if is_empty {
            let hn = format_border(cfg, true, &mut out_buf);
            if hn > 0 {
                writer.write_all(&out_buf[..hn])?;
            }
            is_empty = false;
        }

        let full = (buffered / line_len) * line_len;
        if full > 0 {
            let (wn, nsq, nsqb) = format_full_lines(
                &in_buf[..full],
                display_offset + idx,
                cfg,
                &tables,
                sq,
                sq_byte,
                &mut out_buf,
                level,
            );
            sq = nsq;
            sq_byte = nsqb;
            idx += full as u64;
            if wn > 0 {
                writer.write_all(&out_buf[..wn])?;
            }
            let left = buffered - full;
            if left > 0 {
                in_buf.copy_within(full..buffered, 0);
            }
            buffered = left;
        }
    }
}

pub fn run_streaming<R: Read>(
    reader: R,
    limit: Option<u64>,
    display_offset: u64,
    cfg: &FormatConfig,
) -> io::Result<()> {
    let stdout_handle = io::stdout();
    let mut stdout = stdout_handle.lock();
    stream_to_writer(reader, &mut stdout, limit, display_offset, cfg)
}

/// Fast C include mode (`-i` / `--include`).
pub fn stream_include<R: Read, W: Write>(
    mut reader: R,
    writer: &mut W,
    limit: Option<u64>,
    var_name: Option<&str>,
) -> io::Result<()> {
    let mut in_buf = [0u8; 8192];
    let mut out_buf = Vec::with_capacity(65536);

    let sanitized: Option<String> = var_name.map(|name| {
        name.chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect()
    });

    if let Some(ref name) = sanitized {
        out_buf.extend_from_slice(b"unsigned char ");
        out_buf.extend_from_slice(name.as_bytes());
        out_buf.extend_from_slice(b"[] = {\n");
    }

    let mut total_bytes = 0usize;
    let mut is_first_chunk = true;
    let mut line_counter = 0usize;
    let mut rem = limit;

    loop {
        let max_read = match rem {
            Some(0) => 0,
            Some(r) => (r as usize).min(in_buf.len()),
            None => in_buf.len(),
        };
        let n = if max_read == 0 {
            0
        } else {
            reader.read(&mut in_buf[..max_read])?
        };
        if n == 0 {
            break;
        }
        if let Some(ref mut r) = rem {
            *r -= n as u64;
        }
        total_bytes += n;

        for &byte in &in_buf[..n] {
            if out_buf.len() >= 65000 {
                writer.write_all(&out_buf)?;
                out_buf.clear();
            }
            if line_counter % 12 == 0 {
                if !is_first_chunk || line_counter > 0 {
                    out_buf.extend_from_slice(b",\n");
                }
                out_buf.extend_from_slice(b"  ");
                is_first_chunk = false;
            } else {
                out_buf.extend_from_slice(b", ");
            }
            let pair = HEX_PAIR[byte as usize];
            out_buf.extend_from_slice(&[b'0', b'x', pair[0], pair[1]]);
            line_counter += 1;
        }
    }
    out_buf.push(b'\n');

    if let Some(ref name) = sanitized {
        out_buf.extend_from_slice(b"};\nunsigned int ");
        out_buf.extend_from_slice(name.as_bytes());
        out_buf.extend_from_slice(b"_len = ");
        out_buf.extend_from_slice(total_bytes.to_string().as_bytes());
        out_buf.extend_from_slice(b";\n");
    }

    if !out_buf.is_empty() {
        writer.write_all(&out_buf)?;
    }
    writer.flush()
}

pub fn run_include<R: Read>(
    reader: R,
    limit: Option<u64>,
    var_name: Option<&str>,
) -> io::Result<()> {
    let stdout_handle = io::stdout();
    let mut stdout = stdout_handle.lock();
    stream_include(reader, &mut stdout, limit, var_name)
}

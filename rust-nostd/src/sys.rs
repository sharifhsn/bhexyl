#![allow(dead_code)]

use core::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

use crate::engine::{
    compute_squeezer_state_at, format_border, format_empty, format_full_lines,
    format_general_line, has_avx2, FormatConfig, PackedColorTables, Squeezer,
};

pub const STDIN_FD: i32 = 0;
pub const STDOUT_FD: i32 = 1;
pub const STDERR_FD: i32 = 2;

pub const O_RDONLY: i32 = 0;
pub const SEEK_SET: i32 = 0;
pub const SEEK_CUR: i32 = 1;
pub const SEEK_END: i32 = 2;

pub const EINTR: i32 = 4;
pub const ESPIPE: i32 = 29;
pub const EPIPE: i32 = 32;

const PROT_READ: i32 = 1;
const MAP_PRIVATE: i32 = 2;
const MADV_SEQUENTIAL: i32 = 2;
const TIOCGWINSZ: usize = 0x5413;
const SC_NPROCESSORS_ONLN: i32 = 84;

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

#[repr(C)]
pub struct Stat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_nlink: u64,
    pub st_mode: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub __pad0: i32,
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
    pub __unused: [i64; 3],
}

#[repr(C)]
struct Winsize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

#[link(name = "c")]
extern "C" {
    pub fn open(pathname: *const i8, flags: i32, ...) -> i32;
    pub fn read(fd: i32, buf: *mut core::ffi::c_void, count: usize) -> isize;
    pub fn pread(fd: i32, buf: *mut core::ffi::c_void, count: usize, offset: i64) -> isize;
    pub fn write(fd: i32, buf: *const core::ffi::c_void, count: usize) -> isize;
    pub fn close(fd: i32) -> i32;
    pub fn lseek(fd: i32, offset: i64, whence: i32) -> i64;
    pub fn fstat(fd: i32, statbuf: *mut Stat) -> i32;
    pub fn ioctl(fd: i32, request: usize, ...) -> i32;
    pub fn isatty(fd: i32) -> i32;
    pub fn getenv(name: *const i8) -> *const i8;
    pub fn malloc(size: usize) -> *mut core::ffi::c_void;
    pub fn free(ptr: *mut core::ffi::c_void);
    pub fn mmap(
        addr: *mut core::ffi::c_void,
        length: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut core::ffi::c_void;
    pub fn munmap(addr: *mut core::ffi::c_void, length: usize) -> i32;
    pub fn madvise(addr: *mut core::ffi::c_void, length: usize, advice: i32) -> i32;
    pub fn pthread_create(
        thread: *mut usize,
        attr: *const core::ffi::c_void,
        start_routine: extern "C" fn(*mut core::ffi::c_void) -> *mut core::ffi::c_void,
        arg: *mut core::ffi::c_void,
    ) -> i32;
    pub fn pthread_join(thread: usize, retval: *mut *mut core::ffi::c_void) -> i32;
    pub fn sched_yield() -> i32;
    pub fn sysconf(name: i32) -> isize;
    pub fn __errno_location() -> *mut i32;
    pub fn _exit(status: i32) -> !;
}

#[inline(always)]
pub fn errno() -> i32 {
    unsafe { *__errno_location() }
}

pub fn getenv_bytes(name_nul: &[u8]) -> Option<&'static [u8]> {
    unsafe {
        let ptr = getenv(name_nul.as_ptr() as *const i8) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        Some(core::slice::from_raw_parts(ptr, len))
    }
}

pub fn terminal_cols() -> u64 {
    unsafe {
        let mut ws = Winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        if ioctl(STDOUT_FD, TIOCGWINSZ, &mut ws as *mut Winsize) == 0 && ws.ws_col > 0 {
            return ws.ws_col as u64;
        }
        if ioctl(STDIN_FD, TIOCGWINSZ, &mut ws as *mut Winsize) == 0 && ws.ws_col > 0 {
            return ws.ws_col as u64;
        }
        80
    }
}

pub fn stdout_supports_color() -> bool {
    if getenv_bytes(b"NO_COLOR\0").is_some() {
        return false;
    }
    unsafe {
        if isatty(STDOUT_FD) == 0 {
            return false;
        }
    }
    if let Some(term) = getenv_bytes(b"TERM\0") {
        if term == b"dumb" {
            return false;
        }
    }
    true
}

/// Writes all bytes to `fd`. Returns `Ok(())` or `Err(errno)`.
pub fn write_all_fd(fd: i32, mut buf: &[u8]) -> Result<(), i32> {
    while !buf.is_empty() {
        let n = unsafe { write(fd, buf.as_ptr() as *const core::ffi::c_void, buf.len()) };
        if n < 0 {
            let e = errno();
            if e == EINTR {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(EPIPE);
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

pub fn fstat_fd(fd: i32) -> Option<Stat> {
    unsafe {
        let mut st = core::mem::zeroed::<Stat>();
        if fstat(fd, &mut st) == 0 {
            Some(st)
        } else {
            None
        }
    }
}

#[inline(always)]
pub fn is_dir(st: &Stat) -> bool {
    (st.st_mode & S_IFMT) == S_IFDIR
}

#[inline(always)]
pub fn is_reg(st: &Stat) -> bool {
    (st.st_mode & S_IFMT) == S_IFREG
}

/// Skips `count` bytes by reading from `fd` into a discard buffer.
pub fn skip_by_reading(fd: i32, mut count: u64) -> Result<u64, i32> {
    let mut buf = [0u8; 8192];
    let mut total = 0u64;
    while count > 0 {
        let to_read = (count as usize).min(buf.len());
        let n = unsafe { read(fd, buf.as_mut_ptr() as *mut core::ffi::c_void, to_read) };
        if n < 0 {
            let e = errno();
            if e == EINTR {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            break;
        }
        total += n as u64;
        count -= n as u64;
    }
    Ok(total)
}

fn pread_exact(fd: i32, mut buf: &mut [u8], mut offset: i64) -> Result<(), i32> {
    while !buf.is_empty() {
        let n = unsafe { pread(fd, buf.as_mut_ptr() as *mut core::ffi::c_void, buf.len(), offset) };
        if n < 0 {
            let e = errno();
            if e == EINTR {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            break;
        }
        let nu = n as usize;
        offset += n as i64;
        buf = &mut buf[nu..];
    }
    Ok(())
}

const RING_SLOTS: usize = 32;

struct RingSlot {
    buf: *mut u8,
    /// 0 = free, `written + 1` = ready for writer
    ready_len: AtomicUsize,
}

struct SharedJob<'a> {
    fd: i32,
    skip_offset: u64,
    full_len: usize,
    chunk_bytes: usize,
    num_chunks: usize,
    display_offset: u64,
    cfg: FormatConfig,
    tables: &'a PackedColorTables,
    use_avx2: bool,
    out_buf_cap: usize,
    slots: [RingSlot; RING_SLOTS],
    next_chunk: AtomicUsize,
    write_turn: AtomicUsize,
    error: AtomicI32,
}

extern "C" fn worker_entry(arg: *mut core::ffi::c_void) -> *mut core::ffi::c_void {
    unsafe {
        let job = &*(arg as *const SharedJob<'_>);
        worker_loop(job);
    }
    core::ptr::null_mut()
}

unsafe fn worker_loop(job: &SharedJob<'_>) {
    let line_len = job.cfg.line_bytes();
    let prefix_max = 2 * line_len;
    let in_cap = prefix_max + job.chunk_bytes;
    let in_ptr = malloc(in_cap) as *mut u8;
    if in_ptr.is_null() {
        job.error.store(12, Ordering::Relaxed);
        return;
    }
    let in_buf = core::slice::from_raw_parts_mut(in_ptr, in_cap);

    loop {
        if job.error.load(Ordering::Relaxed) != 0 {
            break;
        }
        let cid = job.next_chunk.fetch_add(1, Ordering::Relaxed);
        if cid >= job.num_chunks {
            break;
        }

        // Wait until ring slot `cid % RING_SLOTS` has been consumed by the writer
        let mut spins = 0u32;
        while cid >= job.write_turn.load(Ordering::Acquire) + RING_SLOTS {
            if job.error.load(Ordering::Relaxed) != 0 {
                free(in_ptr as *mut core::ffi::c_void);
                return;
            }
            if spins < 256 {
                core::hint::spin_loop();
                spins += 1;
            } else {
                sched_yield();
            }
        }

        let slot = &job.slots[cid % RING_SLOTS];
        let out_buf = core::slice::from_raw_parts_mut(slot.buf, job.out_buf_cap);

        let start = cid * job.chunk_bytes;
        let end = (start + job.chunk_bytes).min(job.full_len);
        let chunk_len = end - start;
        let pre = start.min(prefix_max);
        let read_off = (job.skip_offset as usize + start - pre) as i64;
        if let Err(e) = pread_exact(job.fd, &mut in_buf[..pre + chunk_len], read_off) {
            job.error.store(e, Ordering::Relaxed);
            slot.ready_len.store(1, Ordering::Release);
            break;
        }

        let (sq, sq_byte) = compute_squeezer_state_at(
            &in_buf[..pre + chunk_len],
            pre,
            line_len,
            job.cfg.use_squeeze,
        );

        let (written, _, _) = format_full_lines(
            &in_buf[pre..pre + chunk_len],
            job.display_offset + start as u64,
            &job.cfg,
            job.tables,
            sq,
            sq_byte,
            out_buf,
            job.use_avx2,
        );

        // Publish completed chunk to writer and IMMEDIATELY grab next chunk!
        slot.ready_len.store(written + 1, Ordering::Release);
    }

    free(in_ptr as *mut core::ffi::c_void);
}

/// Runs formatting over a regular file using zero-page-fault `pread` (single- or multi-threaded).
pub fn run_mmap_file(
    fd: i32,
    file_size: u64,
    skip_offset: u64,
    limit: Option<u64>,
    display_offset: u64,
    cfg: &FormatConfig,
) -> Result<(), i32> {
    let avail = file_size.saturating_sub(skip_offset);
    let eff_len = match limit {
        Some(l) => avail.min(l),
        None => avail,
    } as usize;

    let max_line = cfg.max_bytes_per_line();
    let header_cap = max_line.max(1024) + 128;

    if eff_len == 0 {
        unsafe {
            let p = malloc(header_cap * 3) as *mut u8;
            if p.is_null() {
                return Err(12);
            }
            let buf = core::slice::from_raw_parts_mut(p, header_cap * 3);
            let n = format_empty(cfg, buf);
            let res = write_all_fd(STDOUT_FD, &buf[..n]);
            free(p as *mut core::ffi::c_void);
            return res;
        }
    }

    unsafe {
        let use_avx2 = has_avx2();
        let line_len = cfg.line_bytes();
        let full_len = (eff_len / line_len) * line_len;
        let tail_len = eff_len - full_len;

        let hdr_ptr = malloc(header_cap) as *mut u8;
        if hdr_ptr.is_null() {
            return Err(12);
        }
        let hdr_buf = core::slice::from_raw_parts_mut(hdr_ptr, header_cap);
        let hdr_n = format_border(cfg, true, hdr_buf);
        if hdr_n > 0 {
            if let Err(e) = write_all_fd(STDOUT_FD, &hdr_buf[..hdr_n]) {
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(e);
            }
        }

        let mut final_sq = if cfg.use_squeeze {
            Squeezer::Ignore
        } else {
            Squeezer::Disabled
        };

        let tables = PackedColorTables::build(cfg);
        let stdout_is_tty = isatty(STDOUT_FD) != 0;
        let ncpus = sysconf(SC_NPROCESSORS_ONLN).max(1) as usize;
        let use_mt = !stdout_is_tty && full_len >= 1024 * 1024 && ncpus > 1 && line_len <= 128;

        if use_mt {
            // Spawn `ncpus - 1` workers so workers + dedicated writer = `ncpus` (no oversubscription)
            let num_workers = ncpus.saturating_sub(1).clamp(1, 11);
            let target_chunk = if full_len >= 128 * 1024 * 1024 {
                512 * 1024usize
            } else {
                32 * 1024usize
            };
            let chunk_bytes = ((target_chunk / line_len).max(1)) * line_len;
            let num_chunks = (full_len + chunk_bytes - 1) / chunk_bytes;
            let lines_per_chunk = chunk_bytes / line_len;
            let out_buf_cap = lines_per_chunk * max_line + 128;

            // Allocate single contiguous backing buffer for all RING_SLOTS
            let total_ring_bytes = out_buf_cap * RING_SLOTS;
            let ring_mem = malloc(total_ring_bytes) as *mut u8;
            if ring_mem.is_null() {
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(12);
            }

            let mut slots: [RingSlot; RING_SLOTS] = core::array::from_fn(|i| RingSlot {
                buf: ring_mem.add(i * out_buf_cap),
                ready_len: AtomicUsize::new(0),
            });
            let _ = &mut slots;

            let job = SharedJob {
                fd,
                skip_offset,
                full_len,
                chunk_bytes,
                num_chunks,
                display_offset,
                cfg: *cfg,
                tables: &tables,
                use_avx2,
                out_buf_cap,
                slots,
                next_chunk: AtomicUsize::new(0),
                write_turn: AtomicUsize::new(0),
                error: AtomicI32::new(0),
            };

            let mut tids = [0usize; 12];
            let spawn_cnt = num_workers.min(num_chunks);
            for i in 0..spawn_cnt {
                pthread_create(
                    &mut tids[i],
                    core::ptr::null(),
                    worker_entry,
                    (&job as *const SharedJob<'_>) as *mut core::ffi::c_void,
                );
            }

            // Dedicated ordered writer loop on main thread
            for cid in 0..num_chunks {
                let slot = &job.slots[cid % RING_SLOTS];
                let mut spins = 0u32;
                let rlen = loop {
                    let v = slot.ready_len.load(Ordering::Acquire);
                    if v != 0 {
                        break v;
                    }
                    if job.error.load(Ordering::Relaxed) != 0 {
                        break 0;
                    }
                    if spins < 256 {
                        core::hint::spin_loop();
                        spins += 1;
                    } else {
                        sched_yield();
                    }
                };
                if rlen == 0 {
                    break;
                }
                let written = rlen - 1;
                if written > 0 {
                    let slice = core::slice::from_raw_parts(slot.buf, written);
                    if let Err(e) = write_all_fd(STDOUT_FD, slice) {
                        job.error.store(e, Ordering::Relaxed);
                        break;
                    }
                }
                slot.ready_len.store(0, Ordering::Release);
                job.write_turn.store(cid + 1, Ordering::Release);
            }

            for i in 0..spawn_cnt {
                if tids[i] != 0 {
                    pthread_join(tids[i], core::ptr::null_mut());
                }
            }

            let err = job.error.load(Ordering::Relaxed);
            free(ring_mem as *mut core::ffi::c_void);
            if err != 0 {
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(err);
            }

            if cfg.use_squeeze && full_len >= line_len {
                let mut tail_ctx = [0u8; 256];
                let pre = full_len.min(2 * line_len);
                let _ = pread_exact(
                    fd,
                    &mut tail_ctx[..pre],
                    (skip_offset as usize + full_len - pre) as i64,
                );
                let (sq, _) = compute_squeezer_state_at(&tail_ctx[..pre], pre, line_len, true);
                final_sq = sq;
            }
        } else if full_len > 0 {
            let target_chunk = if stdout_is_tty { 4 * 1024usize } else { 32 * 1024usize };
            let chunk_bytes = ((target_chunk / line_len).max(1)) * line_len;
            let lines_per_chunk = chunk_bytes / line_len;
            let out_buf_cap = lines_per_chunk * max_line + 128;
            let in_ptr = malloc(chunk_bytes) as *mut u8;
            let out_ptr = malloc(out_buf_cap) as *mut u8;
            if in_ptr.is_null() || out_ptr.is_null() {
                if !in_ptr.is_null() {
                    free(in_ptr as *mut core::ffi::c_void);
                }
                if !out_ptr.is_null() {
                    free(out_ptr as *mut core::ffi::c_void);
                }
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(12);
            }
            let in_buf = core::slice::from_raw_parts_mut(in_ptr, chunk_bytes);
            let out_buf = core::slice::from_raw_parts_mut(out_ptr, out_buf_cap);
            let mut pos = 0usize;
            let mut sq = final_sq;
            let mut sq_byte = 0u8;
            while pos < full_len {
                let take = (full_len - pos).min(chunk_bytes);
                if let Err(e) = pread_exact(fd, &mut in_buf[..take], (skip_offset as usize + pos) as i64) {
                    free(in_ptr as *mut core::ffi::c_void);
                    free(out_ptr as *mut core::ffi::c_void);
                    free(hdr_ptr as *mut core::ffi::c_void);
                    return Err(e);
                }
                let (written, nsq, nsqb) = format_full_lines(
                    &in_buf[..take],
                    display_offset + pos as u64,
                    cfg,
                    &tables,
                    sq,
                    sq_byte,
                    out_buf,
                    use_avx2,
                );
                sq = nsq;
                sq_byte = nsqb;
                if written > 0 {
                    if let Err(e) = write_all_fd(STDOUT_FD, &out_buf[..written]) {
                        free(in_ptr as *mut core::ffi::c_void);
                        free(out_ptr as *mut core::ffi::c_void);
                        free(hdr_ptr as *mut core::ffi::c_void);
                        return Err(e);
                    }
                }
                pos += take;
            }
            free(in_ptr as *mut core::ffi::c_void);
            free(out_ptr as *mut core::ffi::c_void);
            final_sq = sq;
        }

        // Handle tail or EOF-while-squeezed
        if tail_len > 0 {
            let tail_ptr = malloc(tail_len) as *mut u8;
            if tail_ptr.is_null() {
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(12);
            }
            let tail_buf = core::slice::from_raw_parts_mut(tail_ptr, tail_len);
            if let Err(e) = pread_exact(fd, tail_buf, (skip_offset as usize + full_len) as i64) {
                free(tail_ptr as *mut core::ffi::c_void);
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(e);
            }
            let n = format_general_line(
                tail_buf,
                display_offset + full_len as u64,
                cfg,
                false,
                hdr_buf,
            );
            free(tail_ptr as *mut core::ffi::c_void);
            if let Err(e) = write_all_fd(STDOUT_FD, &hdr_buf[..n]) {
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(e);
            }
        } else if final_sq == Squeezer::Delete {
            let n = format_general_line(
                &[],
                display_offset + full_len as u64,
                cfg,
                false,
                hdr_buf,
            );
            if let Err(e) = write_all_fd(STDOUT_FD, &hdr_buf[..n]) {
                free(hdr_ptr as *mut core::ffi::c_void);
                return Err(e);
            }
        }

        // Write footer
        let ftr_n = format_border(cfg, false, hdr_buf);
        let res = if ftr_n > 0 {
            write_all_fd(STDOUT_FD, &hdr_buf[..ftr_n])
        } else {
            Ok(())
        };

        free(hdr_ptr as *mut core::ffi::c_void);
        res
    }
}

/// Streaming formatter for stdin / pipes / non-mmap inputs.
pub fn run_streaming_fd(
    fd: i32,
    limit: Option<u64>,
    display_offset: u64,
    cfg: &FormatConfig,
) -> Result<(), i32> {
    let use_avx2 = has_avx2();
    let tables = PackedColorTables::build(cfg);
    let line_len = cfg.line_bytes();
    let max_line = cfg.max_bytes_per_line();
    let in_cap = ((64 * 1024usize / line_len).max(1)) * line_len;
    let out_cap = ((in_cap / line_len) * max_line + 128).max(max_line * 3 + 1024);

    unsafe {
        let in_ptr = malloc(in_cap) as *mut u8;
        let out_ptr = malloc(out_cap) as *mut u8;
        if in_ptr.is_null() || out_ptr.is_null() {
            if !in_ptr.is_null() {
                free(in_ptr as *mut core::ffi::c_void);
            }
            if !out_ptr.is_null() {
                free(out_ptr as *mut core::ffi::c_void);
            }
            return Err(12);
        }
        let in_buf = core::slice::from_raw_parts_mut(in_ptr, in_cap);
        let out_buf = core::slice::from_raw_parts_mut(out_ptr, out_cap);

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

        let res = loop {
            let max_read = match rem {
                Some(0) => 0,
                Some(r) => (r as usize).min(in_cap - buffered),
                None => in_cap - buffered,
            };

            let n = if max_read == 0 {
                0
            } else {
                let r = read(fd, in_ptr.add(buffered) as *mut core::ffi::c_void, max_read);
                if r < 0 {
                    let e = errno();
                    if e == EINTR {
                        continue;
                    }
                    break Err(e);
                }
                r as usize
            };

            if let Some(ref mut r) = rem {
                *r -= n as u64;
            }
            buffered += n;

            if n == 0 {
                // EOF
                if is_empty {
                    let wn = format_empty(cfg, out_buf);
                    break write_all_fd(STDOUT_FD, &out_buf[..wn]);
                }
                let mut wn = 0usize;
                if buffered > 0 {
                    wn += format_general_line(
                        &in_buf[..buffered],
                        display_offset + idx,
                        cfg,
                        false,
                        &mut out_buf[wn..],
                    );
                } else if sq == Squeezer::Delete {
                    wn += format_general_line(
                        &[],
                        display_offset + idx,
                        cfg,
                        false,
                        &mut out_buf[wn..],
                    );
                }
                wn += format_border(cfg, false, &mut out_buf[wn..]);
                if wn > 0 {
                    break write_all_fd(STDOUT_FD, &out_buf[..wn]);
                }
                break Ok(());
            }

            if is_empty {
                let hn = format_border(cfg, true, out_buf);
                if hn > 0 {
                    if let Err(e) = write_all_fd(STDOUT_FD, &out_buf[..hn]) {
                        break Err(e);
                    }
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
                    out_buf,
                    use_avx2,
                );
                sq = nsq;
                sq_byte = nsqb;
                idx += full as u64;
                if wn > 0 {
                    if let Err(e) = write_all_fd(STDOUT_FD, &out_buf[..wn]) {
                        break Err(e);
                    }
                }
                let left = buffered - full;
                if left > 0 {
                    core::ptr::copy(in_ptr.add(full), in_ptr, left);
                }
                buffered = left;
            }
        };

        free(in_ptr as *mut core::ffi::c_void);
        free(out_ptr as *mut core::ffi::c_void);
        res
    }
}

/// Fast C include mode (`-i` / `--include`).
pub fn run_include_fd(
    fd: i32,
    limit: Option<u64>,
    var_name: Option<&[u8]>,
) -> Result<(), i32> {
    use crate::engine::HEX_PAIR;
    let mut in_buf = [0u8; 8192];
    let mut out_buf = [0u8; 65536];
    let mut out_pos = 0usize;

    let flush = |buf: &[u8], pos: &mut usize| -> Result<(), i32> {
        if *pos > 0 {
            write_all_fd(STDOUT_FD, &buf[..*pos])?;
            *pos = 0;
        }
        Ok(())
    };

    let push = |buf: &mut [u8], pos: &mut usize, s: &[u8]| -> Result<(), i32> {
        if *pos + s.len() > buf.len() {
            write_all_fd(STDOUT_FD, &buf[..*pos])?;
            *pos = 0;
        }
        buf[*pos..*pos + s.len()].copy_from_slice(s);
        *pos += s.len();
        Ok(())
    };

    if let Some(name) = var_name {
        push(&mut out_buf, &mut out_pos, b"unsigned char ")?;
        for &b in name {
            let c = if b.is_ascii_alphanumeric() { b } else { b'_' };
            push(&mut out_buf, &mut out_pos, &[c])?;
        }
        push(&mut out_buf, &mut out_pos, b"[] = {\n")?;
    }

    let mut total_bytes: usize = 0;
    let mut is_first_chunk = true;
    let mut line_counter: usize = 0;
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
            let r = unsafe { read(fd, in_buf.as_mut_ptr() as *mut core::ffi::c_void, max_read) };
            if r < 0 {
                let e = errno();
                if e == EINTR {
                    continue;
                }
                return Err(e);
            }
            r as usize
        };
        if n == 0 {
            break;
        }
        if let Some(ref mut r) = rem {
            *r -= n as u64;
        }
        total_bytes += n;

        for &byte in &in_buf[..n] {
            if line_counter % 12 == 0 {
                if !is_first_chunk || line_counter > 0 {
                    push(&mut out_buf, &mut out_pos, b",\n")?;
                }
                push(&mut out_buf, &mut out_pos, b"  ")?;
                is_first_chunk = false;
            } else {
                push(&mut out_buf, &mut out_pos, b", ")?;
            }
            let pair = HEX_PAIR[byte as usize].to_le_bytes();
            let item = [b'0', b'x', pair[0], pair[1]];
            push(&mut out_buf, &mut out_pos, &item)?;
            line_counter += 1;
        }
    }
    push(&mut out_buf, &mut out_pos, b"\n")?;

    if let Some(name) = var_name {
        push(&mut out_buf, &mut out_pos, b"};\nunsigned int ")?;
        for &b in name {
            let c = if b.is_ascii_alphanumeric() { b } else { b'_' };
            push(&mut out_buf, &mut out_pos, &[c])?;
        }
        push(&mut out_buf, &mut out_pos, b"_len = ")?;
        let mut num_buf = [0u8; 24];
        let mut np = 24;
        let mut v = total_bytes;
        if v == 0 {
            np -= 1;
            num_buf[np] = b'0';
        } else {
            while v > 0 {
                np -= 1;
                num_buf[np] = b'0' + (v % 10) as u8;
                v /= 10;
            }
        }
        push(&mut out_buf, &mut out_pos, &num_buf[np..])?;
        push(&mut out_buf, &mut out_pos, b";\n")?;
    }

    flush(&out_buf, &mut out_pos)
}

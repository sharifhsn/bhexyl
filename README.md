# bhexyl — Rewriting `hexyl` in Blood vs. Rust (Controlled Benchmark Study)

A full-CLI, zero-`unsafe` rewrite of [`hexyl`](https://github.com/sharkdp/hexyl) in [Blood](https://blood-lang.org/) (`v0.0.19`), paired with a **controlled blind-agent Rust experiment** and an **idiomatic safe Rust** port (`lexopt` + `fearless_simd` + `rayon` + `FileExt::read_at`/`memmap2`) to separate **algorithmic gains** from **language & runtime differences**.

## Repository layout

| Path | Implementation | Safety / Dependencies |
|---|---|---|
| [`./`](.) (`*.blood`) | **Blood `bhexyl`** | Zero `unsafe`, `std` only (`std.sys.Fs.mmap_ro_fd`, `std.simd`, `std.tasks.PoolTasks`) |
| [`rust-idiomatic/`](rust-idiomatic/) | **Idiomatic Rust `hexyl`** | `#![forbid(unsafe_code)]` everywhere except 1 optional `memmap2` line; `lexopt` + `fearless_simd` + `rayon` + `FileExt::read_at` |
| [`rust-nostd/`](rust-nostd/) | **Blind `#![no_std]` Rust `hexyl`** | Zero runtime crates; `#![no_std]` + `#![no_main]` + raw glibc/pthreads/AVX2 intrinsics (built by an independent agent with zero knowledge of Blood or our crate choices) |

---

## Summary of findings

All benchmarks run on an AMD Ryzen 5 5600X (6 physical cores / 12 threads, x86-64 AVX2, Linux) with exact byte-for-byte parity verified against upstream Rust `hexyl` (`211-head` / `0.13.1` + `0.17.0` test suite: **56/56** `cargo test --release` passing on both Rust builds, **9/9** `blood test` + **21/21** parity on Blood).

### 1. Binary size (stripped release)

| Binary | Scope | Size | Ratio vs. `211-head` |
|---|---|---:|---:|
| Upstream Rust `hexyl` (`211-head`) | Full CLI (`clap`) | 986.0 KiB | 1.000x |
| Blood `bhexyl-fast` (`--opt 3 --lto thin`) | Full CLI + `std.simd` + `PoolTasks` | 552.3 KiB | 0.560x |
| Idiomatic Rust (`opt-level = 3`) | Full CLI (`lexopt` + `fearless_simd` + `rayon` + `memmap2`) | 506.4 KiB | 0.514x |
| Idiomatic Rust (`opt-level = "z"`) | Full CLI (`lexopt` + `fearless_simd` + `rayon` + `memmap2`) | 451.9 KiB | 0.458x |
| Blood `bhexyl-z` (`--opt z --lto full`) | Full CLI + `std.simd` + `PoolTasks` | 373.0 KiB | 0.378x |
| Blood single-threaded (`--opt z --lto full`) | Full CLI + `std.simd` (no `PoolTasks`) | 201.0 KiB | 0.204x |
| **Blind `#![no_std]` Rust** | Full CLI, zero runtime crates | **72.7 KiB** | **0.074x (13.6x smaller)** |

### 2. Large throughput to `/dev/null`

| Workload | Upstream `211-head` | Blood `bhexyl-fast` | Idiomatic Rust (`pread` / `mmap`) | Blind `#![no_std]` Rust |
|---|---:|---:|---:|---:|
| **64 MiB ASCII `--color=never`** | 971.5 ms | 37.4 ms (26.0x) | 18.0 / 19.8 ms (53.9x) | **11.78 ms med / 9.50 ms min (82.5x / 102.3x)** |
| **64 MiB bin `--color=never`** | 1233.0 ms | 61.3 ms (20.1x) | 22.3 / 22.1 ms (55.4x) | **17.07 ms (72.2x)** |
| **64 MiB bin `--color=always`** | 1909.2 ms | 171.2 ms (11.2x) | **45.9** / 48.3 ms (**41.6x**) | 47.66 med / 36.57 min (40.1x / 52.2x) |
| **64 MiB ASCII `--color=always`** | 1401.6 ms | 165.5 ms (8.5x) | **43.7** / 42.3 ms (**32.0x**) | 52.83 med / 47.22 min (26.5x / 29.7x) |
| **256 MiB zeros (squeeze)** | 125.7 ms | 21.3 ms (5.9x) | **15.0** / 19.4 ms (**8.4x**) | 16.76 ms (7.5x) |

*Key surprise:* **`pread` (`std::os::unix::fs::FileExt::read_at`, 100% safe Rust!) is 23% faster than `mmap`** on 256 MiB zeros (15.0 ms vs. 19.4 ms, 17.1 GiB/s) because `mmap` incurs 65,536 minor page faults + `mmap_lock` contention across worker threads. And the idiomatic `rayon` + `fearless_simd` + `FileExt::read_at` build even **beats** the hand-rolled `#![no_std]` pthreads build on `--color=always` and 256 MiB zeros.

### 3. Small-input startup & latency (`0 B`–`1 MiB`, `--color=always`, median / min of 25 runs)

| Input size | Upstream `211-head` | Idiomatic Rust (`std`) | Blood `bhexyl-fast` | Blind `#![no_std]` Rust |
|---|---:|---:|---:|---:|
| **0 B** | 0.74 / 0.65 ms | 0.64 / 0.58 ms | 0.48 / 0.45 ms | **0.43 / 0.40 ms** |
| **64 B** | 0.67 / 0.63 ms | 0.61 / 0.57 ms | 0.53 / 0.51 ms | **0.43 / 0.42 ms** |
| **4 KiB** | 0.83 / 0.76 ms | 0.64 / 0.60 ms | 0.63 / 0.57 ms | **0.48 / 0.45 ms** |
| **64 KiB** | 2.65 / 2.49 ms | 0.97 / 0.91 ms | 1.42 / 1.26 ms | **0.83 / 0.79 ms** |
| **256 KiB** | 8.20 / 7.97 ms | 1.63 / 1.44 ms | 3.43 / 3.28 ms | **1.51 / 1.36 ms** |
| **1 MiB** | 30.72 / 30.12 ms | 4.21 / 3.94 ms | 6.93 / 6.63 ms | **3.52 / 3.08 ms** |

**Why Blood (`0.48 ms`) starts faster than standard Rust (`0.64 ms`) on `0 B`:**
- Blood links **only `libc.so.6`** (no `libgcc_s.so.1` because Blood uses typed value errors + trap-and-abort instead of DWARF unwinding) and emits **67 PIE relocations** vs. **503–883** in standard Rust (`57` syscalls vs. `64–67`, skipping Rust's `poll` stdio-fd sanitization and `sigaltstack` teardown).
- Stripping Rust `std` (`#![no_std]` + `#![no_main]`) removes `libgcc_s.so.1` and `std` startup ceremony, bringing Rust down to **0.43 ms**.
- When both pools eagerly spin up 12 threads (measured on 512 KiB zeros), **Rayon** spins up slightly faster (+0.58 ms) than Blood's **`PoolTasks`** (+0.80 ms).

### 4. Real terminals & PTY (2 MiB binary, `--color=always`, ~24–31 MB ANSI output)

| Output sink | Upstream `211-head` | Blood `bhexyl-fast` | Idiomatic Rust | Blind `#![no_std]` Rust |
|---|---:|---:|---:|---:|
| `/dev/null` | 59.3 ms | 9.4 ms | 5.18 ms (11.4x) | **4.98 ms (11.9x)** |
| Raw Linux PTY (`n_tty`) | 231.7 ms | 192.4 ms (1.20x) | **182.9 ms (1.27x)** | 183.8 ms (1.26x) |
| `XTerm(398)` (Xvfb, 100×30) | 856.1 ms | 957.3 ms | 811.7 ms (1.05x) | **809.5 ms (1.06x)** |
| `tmux 3.5a` (100×30) | 1813.5 ms | 2100.5 ms | 1777.6 ms (1.02x) | **1760.2 ms (1.03x)** |

Real terminals bottleneck on the kernel `N_TTY` line discipline (~125 MiB/s) and VT100/ANSI/UTF-8 parsing (`xterm` ~25 MiB/s, `tmux` ~11 MiB/s), collapsing 10x–100x producer speedups to **1.02x–1.27x** unless the input is heavily squeezed.

---

## Building

```sh
# Blood
blood test && blood build --release --opt 3 --lto thin -o bhexyl-fast

# Idiomatic safe Rust (lexopt + fearless_simd + rayon + FileExt::read_at / memmap2)
cd rust-idiomatic && RUSTFLAGS="-C target-cpu=native" cargo build --release

# Blind #![no_std] Rust (72.7 KiB, 102x peak)
cd rust-nostd && cargo build --release
```

## License

MIT (Blood code); MIT / Apache-2.0 (Rust `hexyl` derivatives).

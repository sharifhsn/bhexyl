# bhexyl — Rewriting `hexyl` in Blood vs. Rust (Controlled Benchmark Study)

A full-CLI, zero-`unsafe` rewrite of [`hexyl`](https://github.com/sharkdp/hexyl) in [Blood](https://blood-lang.org/) (`v0.0.19`), paired with a **holistic idiomatic safe Rust** implementation (`#![forbid(unsafe_code)]`, `lexopt` + `fearless_simd` + `rayon` + `FileExt::read_at`) and a **controlled blind-agent `#![no_std]` Rust** experiment to separate **algorithmic gains** from **language & runtime differences**.

## Repository layout

| Path | Implementation | Safety / Dependencies | Source LOC |
|---|---|---|---:|
| [`./`](.) (`*.blood`) | **Holistic Blood `bhexyl`** | Zero `unsafe`, `std` only (`std.os.Fd.pread`, `std.simd`, `std.tasks.PoolTasks`) | **2,667** |
| [`rust-idiomatic/`](rust-idiomatic/) | **Holistic Idiomatic Rust `hexyl`** | `#![forbid(unsafe_code)]` everywhere; `lexopt` + `fearless_simd` + `rayon` + `terminal_size` + `FileExt::read_at` | **3,605** |
| [`rust-nostd/`](rust-nostd/) | **Blind `#![no_std]` Rust `hexyl`** | Zero runtime crates; `#![no_std]` + `#![no_main]` + raw glibc/pthreads/AVX2 intrinsics (built by an independent agent with zero knowledge of Blood or our crate choices) | 4,764 |

## Holistic architecture (shared by Blood & Idiomatic Rust)

Both flagship implementations share the same anti-pathological design distilled from our experiments:
- **100% safe `pread` (no `mmap`):** avoids `SIGBUS` truncation hazards, eliminates 65k minor page faults + `mmap_lock` contention on large sparse/zero files, keeps Rust `#![forbid(unsafe_code)]`, and holds Peak RSS flat at **15–16 MiB**.
- **Memory-budgeted parallelism (`<= 16 MiB` output batch cap):** worker chunk sizes and slot counts scale from `max_bytes_per_line`, so even wide modes (`--panels=8 -b binary`) stay flat at **15 MiB RSS**.
- **Adaptive TTY & small-file guard:** inputs `< 1 MiB` or `stdout.is_tty()` stay single-threaded (zero thread-pool spin-up; 4 KiB immediate streaming on TTYs).
- **Zero non-default performance cliff:** parallel `pread`, O(1) 2-row lookback squeezing, and SIMD squeeze skipping apply uniformly to **every** flag combination (`-g`, `-e`, `-b`, `--panels`, `--border`, `--color-scheme=gradient`, `--character-table`).

---

## Summary of findings

All benchmarks run on an AMD Ryzen 5 5600X (6 physical cores / 12 threads, x86-64 AVX2, Linux).
Verification: **56/56** `cargo test --release` (Rust), **9/9** `blood test` + `blood check` (Blood), and **35/35 exact SHA-256 parity matches** between holistic Rust and holistic Blood (matching upstream `hexyl 0.17.0`, including 9 multi-threaded `> 2 MiB` boundary-crossing workloads).

### 1. Binary size (stripped release)

| Binary | Scope | Size | Ratio vs. `211-head` |
|---|---|---:|---:|
| Upstream Rust `hexyl` (`211-head`) | Full CLI (`clap`) | 986.0 KiB | 1.000x |
| Holistic Idiomatic Rust (`opt-level = 3`) | Full CLI (`lexopt` + `fearless_simd` + `rayon`) | 527.8 KiB | 0.535x |
| Holistic Blood (`--opt 3 --lto thin`) | Full CLI + `std.simd` + `PoolTasks` | 524.2 KiB | 0.532x |
| Holistic Blood (`--opt z --lto full`) | Full CLI + `std.simd` + `PoolTasks` | **349.0 KiB** | **0.354x** |
| **Blind `#![no_std]` Rust** | Full CLI, zero runtime crates | **72.7 KiB** | **0.074x (13.6x smaller)** |

### 2. Large canonical throughput to `/dev/null` & Peak RSS

| Workload | Upstream `211-head` | Holistic Blood (`pread`) | Holistic Rust (`pread`) | Blind `#![no_std]` Rust | Peak RSS (Rust / Blood) |
|---|---:|---:|---:|---:|---:|
| **64 MiB ASCII `--color=never`** | 971.5 ms | 23.8 ms (40.8x) | **15.7 ms (61.9x)** | **11.8 med / 9.5 min ms** | 15.0 / 15.0 MiB |
| **64 MiB bin `--color=never`** | 1233.0 ms | 46.9 ms (26.3x) | **20.7 ms (59.6x)** | **17.1 ms (72.2x)** | 15.0 / 15.0 MiB |
| **64 MiB bin `--color=always`** | 1909.2 ms | 116.5 ms (16.4x) | **39.7 ms (48.1x)** | 47.7 med / 36.6 min ms | 16.0 / 15.0 MiB |
| **64 MiB ASCII `--color=always`** | 1401.6 ms | 87.5 ms (16.0x) | **34.3 ms (40.9x)** | 52.8 ms | 15.0 / 15.0 MiB |
| **256 MiB zeros (squeeze)** | 125.7 ms | 24.6 ms (10.4 GiB/s) | **7.5 ms (34.1 GiB/s)** | 16.8 ms | 15.0 / 15.0 MiB |

### 3. General-purpose & pathological stress workloads (16 MiB, median ms & Peak RSS)

| Workload | Holistic Rust | Holistic Blood | Peak RSS (Rust / Blood) |
|---|---:|---:|---:|
| `stdin` pipe `--color=always` | **43.4 ms** | 134.9 ms | 15.0 / 15.0 MiB |
| `-g 4 -e --color=always` | **54.2 ms** | 60.6 ms | 15.0 / 15.0 MiB |
| `-b binary --color=always` | 63.3 ms | **59.8 ms** | 15.0 / 15.0 MiB |
| `--panels=4 --color=always` | **54.0 ms** | 67.8 ms | 15.0 / 15.0 MiB |
| `--border=ascii --color=always` | 55.4 ms | **50.9 ms** | 15.0 / 15.0 MiB |
| `--color-scheme=gradient` | 60.9 ms | **56.1 ms** | 15.0 / 15.0 MiB |
| `--character-table=braille --color=never` | 25.1 ms | **12.4 ms** | 15.0 / 15.0 MiB |
| `--panels=8 -b binary` (wide RSS stress test) | 58.6 ms | **47.8 ms** | **15.0 / 15.0 MiB** |

### 4. Small-input startup & latency (`0 B`–`1 MiB`, `--color=always`, median ms)

| Input size | Upstream `211-head` | Holistic Rust (`std`) | Holistic Blood | Blind `#![no_std]` Rust |
|---|---:|---:|---:|---:|
| **0 B** | 0.74 ms | 0.69 ms | **0.58 ms** | **0.43 ms** |
| **64 B** | 0.67 ms | 0.78 ms | 0.89 ms | **0.43 ms** |
| **4 KiB** | 0.83 ms | 0.82 ms | 1.01 ms | **0.48 ms** |
| **64 KiB** | 2.65 ms | **1.08 ms** | 1.80 ms | **0.83 ms** |
| **512 KiB** | 15.9 ms | **2.28 ms** | 5.42 ms | — |
| **1 MiB** | 30.7 ms | **3.52 ms** | 3.87 ms | **3.52 ms** |

**Why Blood starts faster than standard Rust on `0 B`:**
- Blood links **only `libc.so.6`** (no `libgcc_s.so.1`, since Blood uses typed value errors + trap-and-abort instead of DWARF unwinding) and emits **67 PIE relocations** vs. **503–883** in standard Rust (`57` syscalls vs. `64–67`, skipping Rust's `poll` stdio-fd sanitization and `sigaltstack` teardown).
- When both pools eagerly spin up 12 threads (measured on 512 KiB zeros), **Rayon** spins up slightly faster (+0.58 ms) than Blood's **`PoolTasks`** (+0.80 ms).

### 5. Real terminals & PTY (2 MiB binary, `--color=always`, ~24–31 MB ANSI output)

| Output sink | Upstream `211-head` | Blood | Idiomatic Rust | Blind `#![no_std]` Rust |
|---|---:|---:|---:|---:|
| `/dev/null` | 59.3 ms | 9.4 ms | 5.18 ms (11.4x) | **4.98 ms (11.9x)** |
| Raw Linux PTY (`n_tty`) | 231.7 ms | 192.4 ms (1.20x) | **182.9 ms (1.27x)** | 183.8 ms (1.26x) |
| `XTerm(398)` (Xvfb, 100×30) | 856.1 ms | 957.3 ms | 811.7 ms (1.05x) | **809.5 ms (1.06x)** |
| `tmux 3.5a` (100×30) | 1813.5 ms | 2100.5 ms | 1777.6 ms (1.02x) | **1760.2 ms (1.03x)** |

Real terminals bottleneck on the kernel `N_TTY` line discipline (~125 MiB/s) and VT100/ANSI/UTF-8 parsing (`xterm` ~25 MiB/s, `tmux` ~11 MiB/s), collapsing 10x–100x producer speedups to **1.02x–1.27x** unless the input is heavily squeezed.

### 6. Compiler iteration speed (1-line edit in formatting engine)

| Command | Blood (`blood`) | Rust (`cargo` on `rust-idiomatic`) | Ratio |
|---|---:|---:|---:|
| Warm no-op `check` | **3.7 ms** | 159.7 ms | **43.2x faster** |
| Warm no-op `test` | **12.3 ms** | 222.3 ms | **18.1x faster** |
| 1-line edit `check` | **123.4 ms** | 732.0 ms | **5.9x faster** |
| 1-line edit `test` | **70.8 ms** | 428.4 ms | **6.1x faster** |
| 1-line edit `build --dev` | 1,283.7 ms | **1,083.3 ms** | 0.84x |
| 1-line edit `build --release` | **480.6 ms** | 6,724.3 ms | **14.0x faster** |

---

## Building

```sh
# Holistic Blood (zero unsafe, std only)
blood test && blood build bhexyl.main --opt 3 --lto thin -o bhexyl-fast
blood build bhexyl.main --opt z --lto full -o bhexyl-z

# Holistic Idiomatic Rust (#![forbid(unsafe_code)])
cd rust-idiomatic && cargo test --release && cargo build --release

# Blind #![no_std] Rust archive (72.7 KiB, 102x peak)
cd rust-nostd && cargo build --release
```

## License

MIT (Blood code); MIT / Apache-2.0 (Rust `hexyl` derivatives).

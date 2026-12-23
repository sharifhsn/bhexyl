# bhexyl

A fast, compact, zero-`unsafe` rewrite of [`hexyl`](https://github.com/sharkdp/hexyl) in the [Blood](https://blood-lang.org/) programming language (`v0.0.19`), alongside a fair pure-Rust backport ([`rust-backport/rhexyl.rs`](rust-backport/rhexyl.rs)) isolating language vs. algorithmic gains.

## Key architectural optimizations

1. **Zero-copy `mmap` (`std.sys.Fs.mmap_ro_fd`)** with `MADV_SEQUENTIAL` for regular files (streaming fallback for stdin/pipes).
2. **Pre-initialized stack row templates (`[u8; 160]` / `[u8; 352]`)** with unrolled constant-offset hex formatting, branchless 4-byte UTF-8 glyph stores, branchless 5-byte ANSI SGR color stores, and AVX2 (`u8x32`) vector copies into the output buffer.
3. **Dual-AVX2 64-byte SIMD squeeze skipping** (`2x std.simd.u8x32`) with adaptive chunk scaling up to 16 MiB for long repeated runs.
4. **Deterministic parallel `mmap` formatting (`std.tasks.par_for_chunks_mut`)** over pre-allocated, lazily faulted reusable worker buffers, using a constant-time 2-row (32-byte) lookback so squeezing is 100% byte-for-byte identical across chunk boundaries.

## Build & test

```sh
blood test
blood check
blood build --release --opt 3 --lto thin -o bhexyl-fast
blood build --release --opt z --lto full -o bhexyl-z
```

## Benchmarks (12-core x86-64 Linux)

### Binary size

| Binary | Notes | Size | vs. `hexyl 0.13.1` |
|---|---|---:|---:|
| Rust `hexyl 0.13.1` (LTO, stripped) | Full CLI (`clap`) | 986.0 KiB | 1.00x |
| `bhexyl-fast` (`--opt 3 --lto thin`) | Full CLI + parallel `PoolTasks` + AVX2 SIMD | 552.3 KiB | 0.56x |
| `bhexyl-z` (`--opt z --lto full`) | Full CLI + parallel `PoolTasks` + AVX2 SIMD | 373 KiB | 0.38x |
| `bhexyl` single-threaded (`--opt z --lto full`) | Full CLI + AVX2 SIMD, no `PoolTasks` | 201 KiB | 0.20x |
| `rhexyl-z` (`rustc -C opt-level=z -C lto=fat`) | Minimal 4-flag Rust backport, zero crates | 342 KiB | 0.35x |

### Producer throughput (`stdout -> /dev/null`, 3-run min)

| Workload | Orig Rust `hexyl` | Backported Rust `rhexyl` | Blood `bhexyl-fast` |
|---|---:|---:|---:|
| 64 MiB text (`--color=never`) | 956.5 ms | 92.6 ms (10.3x) | **36.6 ms (26.1x)** *(27.5x best)* |
| 64 MiB binary (`--color=never`) | 1039.6 ms | 110.4 ms (9.4x) | **60.8 ms (17.1x)** |
| 64 MiB binary (`--color=always`) | 1551.2 ms | **153.0 ms (10.1x)** | 169.8 ms (9.1x) |
| 64 MiB text (`--color=always`) | 1278.1 ms | **147.2 ms (8.7x)** | 162.7 ms (7.9x) |
| 256 MiB zeros (squeeze, `--color=always`) | 119.4 ms | 195.9 ms (0.6x)* | **19.3 ms (6.2x)** |

*\*Safe Rust stdlib has no zero-unsafe `mmap`, so `rhexyl` uses `File::read_to_end`, copying 256 MiB into heap before scanning; Blood's `std.sys.Fs.mmap_ro_fd` is safe and built into `std`.*

### Real terminal & PTY profiling (2 MiB binary, `--color=always`, ~24 MiB ANSI output)

| Output sink | Orig Rust `hexyl` | Backported Rust `rhexyl` | Blood `bhexyl-fast` |
|---|---:|---:|---:|
| `/dev/null` | 49.3 ms | 8.0 ms (6.16x) | 9.4 ms (5.26x) |
| Raw Linux PTY (`n_tty`) | 224.8 ms | 181.7 ms (1.24x) | 192.4 ms (1.17x) |
| `XTerm 398` (Xvfb, 100×30) | 968.0 ms | 966.7 ms (1.00x) | 957.3 ms (1.01x) |
| `tmux 3.5a` (100×30) | 2141.2 ms | 2090.2 ms (1.02x) | 2100.5 ms (1.02x) |

Real terminals bottleneck on the kernel PTY line discipline (~125 MiB/s) and VT100/ANSI/UTF-8 parsing (~11–25 MiB/s), where producer speedups collapse from 6–27x down to 1.01–1.24x — except on squeezed/sparse inputs where skipping repeated runs avoids emitting gigabytes of output altogether.

## License

MIT

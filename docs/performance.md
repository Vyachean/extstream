# Performance baseline

Issue [#30](https://github.com/Vyachean/extstream/issues/30). Measurements are informational, not timing assertions or a security guarantee. Run on Linux as an ordinary user with Rust 1.89.0, Python 3, GNU time, Git and util-linux:

```sh
python3 scripts/benchmark.py
```

The opt-in runner builds the existing library in locked release mode and invokes a measurement-only example on disposable temporary directories. It uses no upstream requests, GNOME session, real extension paths or user registry. No package code is executed. Do not use the example on arbitrary directories; use the wrapper.

- Small package: about 512 KiB expanded, 32 root entries.
- Near-limit package: 31 MiB stored + 96 MiB deflated zero payload, 4096 entries including metadata and entrypoint. Actual compressed and expanded sizes are reported. This is a synthetic limit fixture, not a representative real extension.
- Separate process for validation (including file read/digest), preparation (validation, extraction, sync and fingerprint), read-only fingerprint, and transaction. The transaction is a verified local two-tree replacement with no prior backup; setup creates an adopted synthetic tree. Internal transaction time excludes setup; process wall time and peak RSS include it. It exercises begin, exchange, registry commit, backup rotation and journal removal. No live authorization/remote checks are included.
- Registry: four or 256 synthetic sources; long tags in the large fixture approach the byte cap. Measure one library-level atomic write and ten list/export cycles, excluding network validation and CLI import batching.
- GNU time reports whole-process peak RSS in KiB and wall seconds; internal elapsed values use a monotonic clock in milliseconds. Build, fixture generation and cleanup are not included. Two fresh-directory trials are not controlled cold/warm-cache experiments. Filesystem, CPU, architecture, kernel, compiler and exact Git commit are printed. Compare like environments only.

The dedicated Performance baseline workflow runs when the measurement files change or on manual dispatch. Keep results with the run/commit rather than enforce a flaky timing threshold. Real GNOME 51 host checks run separately in CI; their debug-build timings are not release-mode or network-free measurements. Baseline results pending.

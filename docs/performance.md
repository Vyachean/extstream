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

The dedicated Performance baseline workflow runs when the measurement files change or on manual dispatch. Keep results with the run/commit rather than enforce a flaky timing threshold. Real GNOME 51 host checks run separately in CI; their debug-build timings are not release-mode or network-free measurements.

## Recorded baseline (2026-12-07)

[Performance run 47759557419](https://github.com/Vyachean/extstream/actions/runs/47759557419), PR head `40b49f9083157c8d3aaad9ae9fa338688f3023b6`, tested checkout merge `8454cd0`. Ubuntu 24.04 runner, Linux 7.0.0-1018-aws x86-64, four logical CPUs, Intel Xeon 6975P-C, filesystem type reported by stat as ext2/ext3 (does not identify exact ext variant), Rust 1.89.0. Two trials; ranges below are observed min/max, not percentiles or guaranteed latency.

| Operation | Small (ms) | Near limit (ms) |
| --- | ---: | ---: |
| Validate | 0.544–0.552 | 64.119–65.914 |
| Prepare | 5.555–9.381 | 809.699–929.443 |
| Fingerprint | 0.464–0.470 | 104.558–104.716 |
| Transaction (journal through finish) | 7.585–8.259 | 1380.289–1381.157 |
| Transaction process including setup | 9.566–10.574 | 1621.620–1626.555 |
| Registry atomic write | 0.483–0.745 | 2.457–2.635 |
| Registry read + export ×10 | 0.237 | 10.791–10.973 |

Small archive 265838 bytes / expanded 524435 bytes / 32 entries. Large archive 33021653 bytes / expanded 133169299 bytes / 4096 entries. Registry sizes 1750 and 228024 bytes. Peak RSS across the measured phases: at most 3088 KiB for small and 36296 KiB (~35.4 MiB) for large. Fingerprinting large tree alone used at most 3148 KiB. These results do not justify weakening checks or optimizing the local core; hardware/filesystem differences and a third retained backup may increase cost.

[GNOME 51 job](https://github.com/Vyachean/extstream/actions/runs/47759557300/job/146430906885) on the same PR head: Fedora 45 x86-64 VM, GNOME Shell 51.1, debug binaries. The full host rollback/recovery/abandonment fixture reports 2.76 s and the live GitHub install/update/rollback fixture reports 15.90 s. These composite timings include test setup, multiple commands, filesystem work and (in the live fixture) network; they are not pure session-check measurements. The new informational markers `performance offline_major_ms` and `performance graphical_doctor_wall_seconds` isolate the initial local offline authorization and the complete no-UUID graphical doctor respectively. No wall-time assertions. On [final host job 146433808353](https://github.com/Vyachean/extstream/actions/runs/47760450446/job/146433808353), PR head f925e9b, no-UUID graphical doctor took 36–37 ms (two observations), initial offline_major authorization 101.183 ms (one observation), composite offline fixture 2.27 s and live GitHub fixture 17.26 s. Serial transcript repetitions are not independent trials. No claim about physical Bluefin or ARM64 GNOME latency.

## CI maintenance (#34)

Existing optimizations are already in main: exact-run debug CLI and prepare harness artifacts replace duplicate integration/VM builds; release preparation caches only the pinned cargo-about executable, and actual publication still installs it afresh. On baseline CI 47771179113, integration rebuilt the CLI for 18 s and GNOME rebuilt it for 21 s plus 1 s for the harness. On CI 47858317923, their artifact downloads took 6 s and 2 s respectively. These are individual observed steps, not a controlled end-to-end benchmark. Native preparation 47864733148 had cold cargo-about installs of 92 s (x86_64) and 90 s (aarch64); 47858317835 restored warm caches in 0–1 s with no installation. Total native build jobs were 162/146 s cold and 76/59 s warm. Different revisions and runners prevent a precise causal total-time estimate.

The GNOME job on 47858317923 spent 230 s installing host VM tools (19 MB from a temporarily slow Ubuntu mirror), and 335 s in the VM script including a 94 s download of the pinned 578 MiB Fedora image. Try an exact-key cache of only the pristine public qcow2, rechecking the pinned SHA-256 on every use. A separate copy is resized and booted; the cache never contains credentials, guest output or mutable guest state. Measure cache miss/save and hit/restore plus verification/copy before claiming a net benefit. No cached executable or guest image is used for release publication. Keep full main and ready-PR gates; release preparation includes contrib changes because the timer template is compiled into the binary. Do not skip README, docs, security, workflow or native install/upgrade checks based on path classification. No production changes.

Same-head Fedora cache experiment, CI 47867094703: cold job 146797075586 downloaded and verified the image in 103 s and saved the cache. Warm job 146815791619 restored it in 3 s, verified the digest again, ran the complete GNOME fixture and passed (guest result 0). Different runners and network speeds preclude attributing the entire job time difference to caching. Both full CI and native preparation succeeded.

## Live GitHub request accounting (#51)

[CI 47889103073 / rust job 146874145411](https://github.com/Vyachean/extstream/actions/runs/47889103073/job/146874145411), head cf674be: application middleware counted 17 API requests plus one CDN request, 5577 ms total for discovery and verified download/rechecks; two additional checks consumed 6 API requests in 1846 ms. The quota guard issued no request for simulated insufficient quota. One live sample, not a comparative benchmark; no throughput improvement or server-side rate-limit accounting is inferred. Native preparation passed, while GNOME CI later failed a separate historical-release refusal assertion. Retain the safety checks.

Development #51/#67: extend the existing opt-in live middleware counter to assert the fresh install retrieval/recheck sequence (11 API), unchanged repeat check (3), and exact-pin retry (8). These measure actual API dispatches in the production Checker methods, not the complete interactive host CLI; no count is inferred for GNOME catalog or systemd calls. Timings are informational. Pending delivery requires no GitHub request by call-path inspection. Until CI reports the live counters, the new measurements are unconfirmed.

### Review of shared quota coordination

A persistent anonymous deadline keyed only by the machine would be incorrect after an IP or VPN change; the actual public egress address is not known without additional external traffic. A persistent token-scoped key would require a separate credential-identity and expiry design and must not expose tokens. A cross-process lock alone cannot account for GitHub traffic from other programs or users sharing the same IP, and holding it across interactive consent would block unrelated work. Do not add a global quota cache, lock or daemon in this stage. The operation-local guard and scheduler's existing anonymous retry state remain separate, with a six-request observed reserve for background work. The reserve is best effort, not a guarantee that an installation's full request cost remains available. A new foreground process may therefore attempt a request even during a known background throttle; this limitation is intentional pending a reliable scope design. Explicit foreground authentication does not change the scheduler's credentials.

Review follow-up: preflight complete three-request discovery and pin checks, plus five-request retrieval, at their common entry points. Re-evaluate the observed quota after the first repository response and before the asset request, retaining every mandatory identity and digest check. These checks avoid knowingly incomplete phases; successful request counts are unchanged. Normal local batch-budget exhaustion leaves the source due for a future timer tick without escalating remote-failure backoff. Independently observed remote deadlines still apply. The new boundary tests exercise production methods, but live dispatch counts and full GNOME acceptance remain unconfirmed.

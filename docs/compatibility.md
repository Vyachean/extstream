# Compatibility and evidence

This matrix describes evidence for the development revision, not a released stable 1.0 guarantee. The published v0.1.0 remains read-only. Compatibility follows actual host prerequisites, not a list of named distributions.

| Area | Evidence / limitations |
| --- | --- |
| GNOME | Current stable target GNOME 51; real GNOME 51.1 read-only preview on Bluefin x86-64. Registered Wayland → local TTY → Wayland lifecycle, mutation refusal in graphical sessions, actual install/update/rollback, recovery, adoption and settings invariance passed on a Fedora x86-64 VM. No physical seat/GDM certification. |
| Other GNOME majors | Metadata validation accepts stable majors from 45 when explicitly selected, but older majors are not tested/supported targets. Unverified future versions are not automatically certified. |
| Mutable/atomic desktops | Fedora VM runtime evidence; standard user-owned XDG paths with trusted aliases support the design on mutable/atomic hosts. No package layering, root or distribution-specific installer. Bluefin mutation/timer runtime not established; investigate concrete host risks. |
| Session and host tools | Linux, normal host systemd/logind user/system buses, matching user manager environment; /usr/bin/busctl with JSON support, GNOME Shell, fixed schema compiler and prlimit where required. Actual mutation from local offline TTY only; graphical and ambiguous/untrusted sessions refused. |
| Filesystems | Real ext4 and Btrfs loop-mounted CI fixtures, same-filesystem rename/exchange, fault injection and cross-device refusal. Other filesystems require compatible trusted ownership/permissions, rename/exchange, locks and directory sync; not individually tested. No physical power-loss guarantee. |
| x86-64 | Native locked Rust 1.89 build/tests, archive/version/ELF/notice/assembly checks, real Fedora GNOME lifecycle, published preview Homebrew installation on Bluefin. Final upgrade smoke test still required. |
| ARM64 (aarch64) | Native Linux build and test execution on ARM64 GitHub runners, archive/version/ELF/notice/assembly checks. GNOME session, Homebrew installation/upgrade on ARM64 not yet established; do not advertise ARM64 GNOME runtime compatibility solely from native CI. |
| Linux ABI | Release build ceiling GLIBC_2.35, not a certification of every distribution with that glibc. Kernel/filesystem/session requirements still apply. |
| Background | Opt-in systemd user timer and real notification acknowledgement in Fedora registered Wayland; deterministic weekly due/backoff/dedup tests and accelerated timer. No actual week-long or physical suspend/resume timing evidence; acknowledgement does not mean notification seen. |
| Portable configuration | Real GitHub source roundtrip, cancellation, exact identity tamper and offline refusal, local conflicts, idempotence and unchanged data on failure. Import never installs. |
| Distribution | v0.1.0 published archive/Homebrew evidence; development native archive assembly verified. Clean installation and upgrade of the stable candidate (including Homebrew) still need evidence before stable release. |

Latest completed stage: [CI 47749431454](https://github.com/Vyachean/extstream/actions/runs/47749431454) (10/10) and [native preparation 47749431488](https://github.com/Vyachean/extstream/actions/runs/47749431488) on 05d6f42, squash merged as 6336f65. Full final-revision checks remain mandatory. See [GNOME integration](gnome-integration.md), [CLI contract](cli-contract.md), [security](../SECURITY.md) and [release guide](releasing.md). No independent security audit.

# ProPR Rust executor setup

`.propr/setup.sh` bootstraps Rust for ProPR coding-agent runs whose base image
does not provide a current enough compiler. It installs the official Rustup
installer binary over HTTPS with a 10-second connection timeout, 120-second
request limit and two retries. Rustup distribution requests also have a
120-second timeout. The installer is noninteractive and selects the
stable toolchain with the default component profile. Existing stable toolchains
are reused without `rustup update`; only missing `rustfmt` or `clippy`
components are added.

`.propr/workflow.yml` explicitly runs this script in ProPR's `after_create`
hook, where a failure aborts the attempt. This replaces ProPR v0.9.4's implicit
setup-hook path, which continues after a failure unless strict mode is enabled.
The workflow adds `static.rust-lang.org`, `index.crates.io`, and
`static.crates.io` to the allowlist used when a run is already in restricted
network mode. It does not select or relax network mode, and instance policy can
still override repository allowlist entries. These hosts cover Rustup
distribution and crates.io index and crate downloads.
Before adding components or exposing proxies, the hook checks the selected
stable compiler against the repository's `Cargo.toml` `rust-version`. If the
reused stable toolchain is older than that minimum, setup fails with an
instruction to update stable and rerun the hook; it does not silently update
the toolchain or fall back to system Rust.

The setup hook runs as the unprivileged `node` user in a child Bash process.
Its exports cannot alter the agent process environment, so the hook places
Rustup proxy symlinks in `~/.local/bin`, which is already on the ProPR executor
PATH. If that directory is not present on PATH, it uses `~/bin` only when that
directory is already present. Existing entries are preserved; a conflicting
entry causes setup to fail instead of being replaced. No sudo or global PATH
change is used.

Rustup state lives in `~/.cargo` and `~/.rustup` in the executor's writable
home. The hook deliberately does not use `PROPR_CACHE_DIR`: ProPR v0.9.4's
Docker wrapper defaults it to `/tmp/propr-setup-cache/<agent-type>`, while the
shared worktree mount is read-only, and the cache's persistence across executor
lifetimes is not guaranteed. Rust downloads and installed toolchains therefore
incur a cold bootstrap in a fresh executor; a warm home avoids reinstalling
Rustup and stable. There is no claimed cross-run cache benefit. First setup
downloads Rustup and the current stable toolchain plus the default components,
so time and bandwidth depend on architecture and the current Rust distribution.
The project build may also download Cargo dependencies and compile them; no
cross-run Cargo registry or build-artifact cache is configured here.

After installation the hook starts a separate shell with the original PATH,
checks that `cargo`, `rustc`, and `rustfmt` resolve from the selected user PATH
directory, then checks `cargo +stable --version`, `rustc +stable --version`,
`rustfmt +stable --version`, `cargo +stable fmt --version` and
`cargo +stable clippy --version`. It fails on download, installation,
component, proxy conflict, or verification errors; it does not fall back to
system Rust. The full repository checks remain the responsibility of the task
or CI.

No ProPR task log for the reported Rust 1.63/Cargo 1.65 runs is available in
this repository. The nonfatal implicit-hook behavior is confirmed from ProPR
v0.9.4's documentation and source; it is a plausible explanation for an old
system toolchain surviving a setup failure, but the specific cause of those two
runs is unconfirmed. This ProPR execution cannot be exercised against the
change before it is on the selected base branch; verify the actual
after-create run through issue #121 after merge.

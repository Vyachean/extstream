# Agent guidelines

Read README.md, docs/design.md and SECURITY.md before making implementation changes.

- Preserve the project scope: upstream updates for user-installed GNOME extensions.
- Prefer clear, small Rust modules and synchronous code; do not introduce a daemon, plugin framework or extra abstraction without a concrete requirement.
- Forbid unsafe in first-party Rust. Never run upstream scripts, bypass validation, or require root.
- Do not invent GNOME behavior: verify interfaces against upstream documentation/source and test the intended environment.
- Use deterministic tests with local fixtures for hostile archives, source mismatches and interrupted installations. Do not require live GitHub or a GNOME session for unit tests.
- Once a Cargo project exists, use cargo fmt --check, cargo clippy --all-targets -- -D warnings and cargo test as baseline checks. Report checks that could not run.
- Keep user-facing documentation accurate about implemented versus planned features. Record unresolved security and compatibility issues explicitly.
- Keep changes focused and reviewable. Do not publish releases or change repository settings unless requested.

# Contributing

Extstream is in early planning. Discuss substantial changes in an issue before implementing them, especially changes to source trust, installation, or recovery.

## Development principles

- Keep changes small and focused. Prefer straightforward Rust and a minimal dependency set.
- Follow the [design](docs/design.md); document deviations and trade-offs.
- Add regression tests for bug fixes and tests for new behavior.
- Treat all upstream metadata, archives and local paths as untrusted.
- Do not include credentials, private extension data, or unrelated changes in contributions.
- Once the Rust project exists, run formatting, Clippy and tests before submitting changes.

Contributions are licensed under the project's MIT license. See [SECURITY.md](SECURITY.md) for vulnerability reporting.

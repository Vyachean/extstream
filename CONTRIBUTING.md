# Contributing

Extstream is a maintained 1.x project. Check [GitHub Releases](https://github.com/Vyachean/extstream/releases) for the current published version and read the [user guide](docs/user-guide.md) for product behavior. Discuss substantial changes in an issue before implementing them, especially changes to source trust, installation, or recovery.

## Development principles

- Keep changes small and focused. Prefer straightforward Rust and a minimal dependency set.
- Follow the [design](docs/design.md) and [developer guide](docs/development.md); document deviations and trade-offs.
- Add regression tests for bug fixes and tests for new behavior.
- Treat all upstream metadata, archives and local paths as untrusted.
- Do not include credentials, private extension data, or unrelated changes in contributions.
- Run locked formatting, Clippy, tests and the minimum Rust version checks before submitting changes; follow AGENTS.md for the full review gate.

Contributions are licensed under the project's MIT license. See [SECURITY.md](SECURITY.md) for vulnerability reporting.

# Development

## Design principles

- Rust, with a small and auditable dependency set.
- No root privileges, persistent daemon, central service or telemetry.
- No arbitrary build or installation scripts from upstream repositories.
- Explicit source trust, extension identity and compatibility checks.
- Fail safely and provide clear recovery instructions.
- Keep the update mechanism outside GNOME Shell.

Extstream is not an extension store, source-code build system, or replacement for GNOME's extension settings.

## For extension developers

Publish ordinary GNOME extension ZIPs in GitHub Releases with a consistent asset name and stable UUID. No Extstream-specific integration is needed. See the [extension publishing guide](extension-publishing.md) for requirements, release conventions and compatibility checks.

## Developer commands

The CLI supports local URL validation and GitHub release discovery:

```sh
cargo run --locked -- inspect-source https://github.com/owner/repository
cargo run --locked -- discover https://github.com/owner/repository
```

Discovery lists potential ZIP assets without downloading, verifying or installing them. It uses GitHub's latest stable release endpoint, not a version-ordering policy. A published digest is only a claim until the actual package is checked.

Validate a local archive using an explicitly selected digest, UUID and stable GNOME major version:

```sh
cargo run --locked -- verify-package extension.zip sha256:YOUR_64_HEX_DIGEST extension@example.org 51
```

Validation reads the archive without extracting files or running extension code. It checks SHA-256, ZIP structure, paths and entry types, bounded decompression (32 MiB archive, 128 MiB expanded, 4096 archive entries and 4096 filesystem entries including implicit directories), root metadata and extension.js, UUID and exact stable GNOME major compatibility. A matching digest does not prove publisher authenticity or safe extension behavior. Rust 1.89 is the declared minimum and is tested with the locked Linux dependency graph in CI.

See the [design and scope](design.md), [contribution guidelines](../CONTRIBUTING.md) and [security policy](../SECURITY.md).

The ProPR executor's repository-local Rust bootstrap, cache limits and cold-start behavior are documented in [ProPR executor setup](propr-executor.md).

See the [user guide](user-guide.md), [CLI contract](cli-contract.md), [release guide](releasing.md), [review evidence](review.md) and [performance baseline](performance.md).

# Extstream

**Extensions, straight from the source.**

Extstream is an independent extension updater for GNOME, designed to track and install releases directly from their upstream repositories without relying on a central extension catalog.

> **Status:** Early planning. Extstream is not yet available for installation.

## Why Extstream?

GNOME extensions can be distributed outside the official catalog, but keeping independently distributed extensions up to date often requires manual downloads or project-specific scripts. Extstream aims to provide a single, lightweight, user-controlled alternative.

## Planned experience

- Add a GitHub repository URL and select an extension release asset if needed.
- Track installed extensions and check for compatible upstream releases.
- Receive a single desktop notification when updates are available.
- Review and install updates explicitly, with recovery of the previous extension files.
- Continue using GNOME's existing tools to enable, disable and configure extensions.

The first release will focus on GitHub Releases and user-installed extensions. A CLI is planned first, with a native GTK4/libadwaita interface considered after the core is stable.

## Design principles

- Rust, with a small and auditable dependency set.
- No root privileges, persistent daemon, central service or telemetry.
- No arbitrary build or installation scripts from upstream repositories.
- Explicit source trust, extension identity and compatibility checks.
- Fail safely and provide clear recovery instructions.
- Keep the update mechanism outside GNOME Shell.

Extstream is not an extension store, source-code build system, or replacement for GNOME's extension settings.

## Development

See the [design and roadmap](docs/design.md), [contribution guidelines](CONTRIBUTING.md) and [security policy](SECURITY.md).

## License

[MIT](LICENSE).

Extstream is an independent project and is not affiliated with the GNOME project or GitHub.

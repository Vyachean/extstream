# Publishing a GNOME extension for Extstream

Extstream uses ordinary GNOME extension ZIP packages published in GitHub Releases. No Extstream-specific SDK, manifest, installer, service or source-code layout is required. This guide describes the current GitHub provider and package policy, not a new GNOME packaging standard.

The 1.1 series supports verified installation and updates from eligible GitHub Releases, with GNOME-owned pending delivery for graphical-session updates and a separate offline path for legacy file operations. The v0.1.0 preview was read-only; consult the [compatibility matrix](compatibility.md) for current release evidence and limits. GNOME 51 is the tested target. A successful archive check is not a runtime compatibility or security certification. See [published releases](https://github.com/Vyachean/extstream/releases) for version availability.

## Repository and release requirements

- Use a public GitHub repository and a normal HTTPS repository URL (`https://github.com/OWNER/REPOSITORY`). Keep the repository and owner identity stable; transfers and renames require review.
- Use a unique, stable extension UUID with one `@` and ASCII letters, digits, dots, underscores or hyphens on each side. Extstream does not manage UUIDs listed in the official GNOME extensions catalog or system-installed extensions. Do not change an existing catalog UUID just to circumvent that policy.
- Publish a stable GitHub Release, not merely a Git tag. Drafts and prereleases are not installation candidates. Ensure GitHub's latest stable release is the intended one.
- Attach a ready-to-install, nonempty ZIP asset with a published SHA-256 digest in the GitHub Releases API. GitHub's automatically generated source archives are not substitutes for an uploaded extension package.
- Keep the selected asset name exactly the same between releases, including case. For example, `example.shell-extension.zip`. Multiple ZIP assets are allowed; users select the intended package during registration, and subsequent checks use its exact name.

For automatic version ordering, choose one numeric tag convention and keep it: for example, `v1.2.0`, `v1.2.1`, `v1.3.0`. The current comparator accepts one to three decimal components, with an optional lowercase `v`, but requires the same prefix and component count in both tags. Leading zeroes, suffixes, build metadata and mixed conventions are not automatically ordered. This is a conservative comparison rule, not a full SemVer parser.

Do not overwrite or delete and re-upload published assets, even under the same name. Publish a new, higher version for corrections. A changed release or asset identity is a conflict, not an ordinary update. Keep prior releases available when possible. Release immutability, where available, and meaningful release notes are recommended, not required.

## Package layout

Build the extension before publishing. Bundle the runtime JavaScript, resources, translations and preferences needed by the extension. Extstream does not build projects from source or execute publisher-provided install/update scripts.

A minimal package:

```text
example.shell-extension.zip
  metadata.json
  extension.js
  prefs.js                 (optional)
  stylesheet.css           (optional)
  schemas/
    org.example.extension.gschema.xml
  locale/                  (optional)
  LICENSE
```

The archive must contain `metadata.json` and a nonempty `extension.js` directly at its root, not in a wrapping directory. Only include the optional files and directories your extension needs. Include applicable license notices.

Example metadata:

```json
{
  "uuid": "example@developer.github.io",
  "name": "Example Extension",
  "description": "An independently distributed GNOME extension",
  "shell-version": ["51"],
  "version-name": "1.2.0"
}
```

The required fields are `uuid`, nonblank `name` and `description`, and `shell-version` with an exact string for the intended stable GNOME major. The validator accepts majors 45 and later, but that does not establish Extstream host support for all of them. Only declare versions you actually support. If present, `version` must be numeric and `version-name` a string (null is treated as absent). `version-name` is recommended; Extstream orders releases by their GitHub tags, not by this field.

For GSettings, include the source `*.gschema.xml` files in the root `schemas/` directory, and any required `*.enums.xml` or `*.gschema.override` inputs. In the development installer, the host compiler rebuilds `gschemas.compiled` with strict validation. A compiled-only schema bundle is rejected. Validate schemas in your own build, for example with `glib-compile-schemas --strict schemas/` when the directory contains schemas.

## Package limits

| Item | Current limit |
| --- | --- |
| Compressed archive | 32 MiB |
| Expanded content | 128 MiB |
| ZIP entries | 4,096 |
| Staged files and directories, including implicit parents | 4,096 |
| Root metadata.json | 64 KiB |
| Compression | Stored or Deflate |

Use regular files and directories with safe relative UTF-8 paths. Encrypted entries, symlinks, special file types or permission bits, traversal, absolute paths, duplicate or conflicting paths, and ambiguous ZIP layouts are rejected. Avoid unnecessary development files and dependencies in the release bundle.

## Build and publish checklist

1. Build and test the extension on its declared GNOME versions. Produce a standard extension ZIP (for example using `gnome-extensions pack` with the appropriate project-specific schema, translation and resource options).
2. Give the finished package a stable filename. Check its structure and validate the exact bytes locally.
3. Publish it as a release asset under a new, consistently ordered stable tag. Include release notes describing changes, compatibility and any settings migrations.
4. Verify the actual published asset and its GitHub API digest. Do not replace the uploaded bytes after publication.

Example local validation (run as an ordinary user with Extstream installed):

```sh
asset=example.shell-extension.zip
uuid=example@developer.github.io
major=51

extstream verify-package "$asset" \
  "sha256:$(sha256sum "$asset" | cut -d' ' -f1)" \
  "$uuid" "$major"
```

Run this before publication, using your actual package name, UUID and target major. This checks structure, integrity against the supplied digest and declared compatibility, but does not compile schemas, execute extension code or certify safe runtime behavior.

After publication, inspect the actual repository:

```sh
extstream discover https://github.com/OWNER/REPOSITORY
extstream add https://github.com/OWNER/REPOSITORY 51
```

Review the selected asset, UUID and digest, and decline registration if you only want to test verification without saving a source. Discovery alone does not validate archive contents. Registration verifies the chosen archive and checks catalog absence. For a pinned remote asset, `extstream verify-release` also supports explicit repository, owner, release and asset IDs; see `extstream --help`.

No separate `SHA256SUMS`, `release.json` or installer script is required or used as an alternative to the release asset digest. Such files may be useful for other distribution channels.

## Example and troubleshooting

[Transcode AppSearch releases](https://github.com/Vyachean/gnome-extension-transcode-searchapp/releases) illustrate the stable asset-name convention: `transcode-appsearch.shell-extension.zip` in v0.1.0 and v0.2.1, with the same UUID and GNOME 51 in the source metadata.

| Observation | What to check |
| --- | --- |
| No suitable ZIP | Upload the built package, rather than relying on source archives. |
| Missing digest | Check the asset's GitHub API digest; a separate checksum file is not a substitute. |
| Asset unavailable after an update | Compare the exact filename with the previously selected asset. |
| Version needs review | Check tag prefix, component count and numeric ordering. |
| Incompatible GNOME version | Check the packaged metadata, not only the repository README. |
| Catalog or ownership conflict | Use the official update mechanism where applicable; do not bypass the safety check. |
| Schema validation fails | Include valid source XML and test strict compilation. |

Extstream does not sign or certify extensions. A digest verifies bytes against a publisher's claim, not the trustworthiness of the publisher. File rollback does not undo settings or data migrations; document these and design backward-compatible migrations where feasible.

See the [README](../README.md) for current capabilities and the [security policy](../SECURITY.md) for the trust model.

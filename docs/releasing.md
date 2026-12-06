# Preview release workflow

Extstream is currently a read-only CLI prototype, not an extension installer. Use plain SemVer in Cargo.toml and Cargo.lock, with a matching vMAJOR.MINOR.PATCH Git tag. The first planned preview is 0.1.0. Before any subsequent published release, bump the version and lockfile together in a reviewed PR. No version is automatically incremented for unrelated CI runs.

## Prepare and publish

1. Review and squash merge the logical change. Require all CI jobs green on the exact main commit.
2. Run the **Release preparation** workflow on main with publish unchecked to build and inspect candidates. PRs touching the release inputs also build candidates but cannot publish.
3. Inspect the two native Linux GNU archives, generated notices, build information, SHA256SUMS and generated formula in the release-preview artifact. The native Ubuntu 22.04 builds use Rust 1.89.0 and test a glibc symbol ceiling of 2.35. Actual supported host/ABI testing is still required. The license notices are generated using pinned cargo-about 0.9.3 with the cli feature, plus the full upstream ring license; review actual notices before redistribution. Both native builds in the initial run passed 52 tests and required at most GLIBC_2.34. The ceiling remains 2.35; it is a symbol check, not a guarantee of all host prerequisites.
4. Explicitly dispatch the workflow on main with publish checked. It rebuilds (the output bytes may differ from an earlier preparation run) and checks the exact current main commit's successful push CI, then creates a fresh tag and GitHub prerelease. No overwriting existing tags or assets. A failure after tag creation or draft upload requires inspecting the partial release; do not blindly delete or retag.
5. The final job proposes Formula/extstream.rb in this same repository as a separate PR. No direct push to main. GitHub may disallow Actions-created PRs or require workflow approval; if so, use the generated formula from the release-preview artifact/branch to open a PR manually. Do not relax CI or repository security settings to bypass this. Verify published hashes and actual Homebrew install/test before merging. A release can exist before the tap formula is merged.

No formula with placeholder URLs or hashes is committed. The generator in scripts/release.py requires both exact archive names, validates regular archive members, bounded sizes, executable mode, embedded source commit/version/architecture and ELF machine ID, computes SHA-256 and writes the formula and checksums. It has deterministic unit tests and the workflow checks Ruby syntax. Homebrew runtime tests and upgrade from an earlier published version remain release gates; syntax checking alone does not establish installability. GitHub prerelease marking is not the same as an immutable release setting; tags/assets must not be replaced. No claim of cryptographic signing or immutable releases is made.

## Install once the generated formula is merged

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
brew test vyachean/extstream/extstream
extstream --version
extstream doctor
```

Homebrew 6 trusts the fully qualified formula on install; explicit scoped trust can be given with brew trust --formula vyachean/extstream/extstream. Do not trust an entire tap unnecessarily. Update with brew update and brew upgrade vyachean/extstream/extstream. No separate tap repository, administrator privileges or in-app self-updater. Host GNOME diagnostics require /usr/bin/busctl with JSON support; the Homebrew package does not replace GNOME or systemd. State remains under XDG_STATE_HOME and is not removed by uninstalling the binary.

References: [Homebrew taps](https://docs.brew.sh/Taps), [tap trust](https://docs.brew.sh/Tap-Trust), [formula cookbook](https://docs.brew.sh/Formula-Cookbook), [GitHub runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners), [cargo-about](https://embarkstudios.github.io/cargo-about/cli/generate/index.html).

# Preview release workflow

Extstream is currently a read-only CLI prototype, not an extension installer. Use plain SemVer in Cargo.toml and Cargo.lock, with a matching vMAJOR.MINOR.PATCH Git tag. The first planned preview is 0.1.0. Before any subsequent published release, bump the version and lockfile together in a reviewed PR. No version is automatically incremented for unrelated CI runs.

## Prepare and publish

1. Bump the plain SemVer in Cargo.toml and Cargo.lock together in a reviewed PR (the first unpublished version is 0.1.0). Squash merge only after all required checks, including native release preparation, pass.
2. Successful push CI on main automatically triggers **Release preparation** for that exact tested commit. PR CI, failed CI and other repositories never authorize publication. A stale main commit is skipped. An already published version with all four expected uploaded assets and valid digest metadata is skipped without rebuilding; an orphan tag/draft or an older untagged version fails closed. No manual release trigger or automatic version bump is needed in the normal path.
3. Both native Linux GNU builds run locked tests with Rust 1.89.0 and verify a glibc symbol ceiling of 2.35 (observed 2.34 on both). License notices are generated with pinned cargo-about 0.9.3 and the complete upstream ring license. Both archives, commit/architecture, checksums and formula syntax must pass validation before publication. The main build may differ byte-for-byte from PR preparation.
4. The publish job rechecks current main and successful push CI for the exact source SHA, creates a fresh Git tag and GitHub prerelease, and refuses existing tags or overwriting assets. A failed automatic run can be retried before a tag is created; manual workflow dispatch with publish checked is a recovery option for an unpublished, untagged version on main, not the normal process. A tag without a completed release requires inspecting the partial state rather than blind retagging.
5. The separate Homebrew job downloads the actual published archives, checksums and extstream.rb (also a release asset), regenerates and compares the formula, then proposes Formula/extstream.rb in this same repository as a separate PR. If this job fails after publication, re-run failed jobs in that same workflow run; it can reuse an existing matching branch or PR without overwriting it. If recovery is necessary outside that run, use the published formula and verify its hashes against the released archives. No direct push to main. GitHub may disallow Actions-created PRs or require workflow approval; if so, use the generated formula from the release-preview artifact/branch to open a PR manually. Do not relax CI or repository security settings to bypass this. Verify published hashes and actual Homebrew install/test before merging. A release can exist before the tap formula is merged.

No formula with placeholder URLs or hashes is committed. The generator in scripts/release.py requires both exact archive names, validates regular archive members, bounded sizes, executable mode, embedded source commit/version/architecture and ELF machine ID, computes SHA-256 and writes the formula and checksums. It has deterministic unit tests and the workflow checks Ruby syntax. Homebrew runtime tests and upgrade from an earlier published version remain release gates; syntax checking alone does not establish installability. GitHub prerelease marking is not the same as an immutable release setting; tags/assets must not be replaced. No claim of cryptographic signing or immutable releases is made.

## Install once the generated formula is merged

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
brew test vyachean/extstream/extstream
extstream --version
extstream doctor
```

Homebrew 6 trusts the fully qualified formula on install; explicit scoped trust can be given with brew trust --formula vyachean/extstream/extstream. Do not trust an entire tap unnecessarily. Update with brew update and brew upgrade vyachean/extstream/extstream. No separate tap repository, administrator privileges or in-app self-updater. The generated formula still requires a reviewed PR; automatic publication is not automatic merging of unreviewed package metadata. Host GNOME diagnostics require /usr/bin/busctl with JSON support; the Homebrew package does not replace GNOME or systemd. State remains under XDG_STATE_HOME and is not removed by uninstalling the binary.

References: [Homebrew taps](https://docs.brew.sh/Taps), [tap trust](https://docs.brew.sh/Tap-Trust), [formula cookbook](https://docs.brew.sh/Formula-Cookbook), [GitHub runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners), [cargo-about](https://embarkstudios.github.io/cargo-about/cli/generate/index.html).

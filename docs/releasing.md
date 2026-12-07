# Release workflow

The published v0.1.0 is a read-only preview. The development build includes the offline mutation CLI, background checks and portable configuration. Use plain SemVer in Cargo.toml and Cargo.lock with a matching vMAJOR.MINOR.PATCH tag. A version bump is not publication authorization; publication always requires an explicit workflow dispatch on main.

## Prepare and publish

1. After maintainer approval, bump Cargo.toml and Cargo.lock together in a reviewed PR. Squash merge only after full CI, native release preparation and installation/upgrade checks pass. PR preparation is read-only.
2. Require successful push CI on exact current main. Dispatch **Release preparation** on main with `publish=true`, the exact Cargo version and full tested main commit SHA. Default dispatch is build-only. No automatic publication follows push CI. The plan and publish jobs recheck revision, version and successful CI; stale main, wrong confirmation, orphan tag/draft and older untagged version fail closed or skip without publication. An existing complete release is never rebuilt or overwritten.
3. Both native Linux GNU builds run locked tests with Rust 1.89.0 and enforce a glibc symbol ceiling of 2.35. Generate license notices with pinned cargo-about and the complete upstream ring license. Validate both archives, exact commit/architecture, checksums and formula syntax. On native x86-64 and ARM64 Ubuntu 24.04 runners, test real published v0.1.0 binary replacement and Homebrew clean installation/upgrade from checked artifacts using a disposable local tap. The test rewrites only URLs to checked local archives and uses a test-only formula revision when the candidate's Cargo version is still 0.1.0. It tests actual binary replacement and preservation of a registry written by the preview, not remote publication or an actual 1.0 version upgrade until the version is bumped. The main build may differ byte-for-byte from PR preparation.
4. Publish rechecks current main and successful push CI, requires both installation jobs to pass, creates a fresh tag and release (major 0 is prerelease; major 1 and later stable). Existing tags/assets are never overwritten. Retry only after inspecting partial state; do not blindly retag or delete a release. Stable publication remains a separate maintainer decision.
5. The separate Homebrew job downloads the actual published archives, checksums and extstream.rb (also a release asset), regenerates and compares the formula, then proposes Formula/extstream.rb in this same repository as a separate PR. If this job fails after publication, re-run failed jobs in that same workflow run; it can reuse an existing matching branch or PR without overwriting it. If recovery is necessary outside that run, use the published formula and verify its hashes against the released archives. No direct push to main. GitHub may disallow Actions-created PRs or require workflow approval; if so, use the generated formula from the release-preview artifact/branch to open a PR manually. Do not relax CI or repository security settings to bypass this. Verify published hashes and actual Homebrew install/test before merging. A release can exist before the tap formula is merged.

No formula with placeholder URLs or hashes is committed. The generator in scripts/release.py requires both exact archive names, validates regular archive members, bounded sizes, executable mode, embedded source commit/version/architecture and ELF machine ID, computes SHA-256 and writes the formula and checksums. It has deterministic unit tests and the workflow checks Ruby syntax. Homebrew runtime tests and upgrade from the earlier published version are mandatory preparation gates; syntax checking alone does not establish installability. Actual published-formula download and install must also be checked before merging its separate PR. GitHub prerelease marking is not the same as an immutable release setting; tags/assets must not be replaced. No claim of cryptographic signing or immutable releases is made.

## Install once the generated formula is merged

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
brew test vyachean/extstream/extstream
extstream --version
extstream doctor
```

Homebrew 6 trusts the fully qualified formula on install; explicit scoped trust can be given with brew trust --formula vyachean/extstream/extstream. Do not trust an entire tap unnecessarily. Update with brew update and brew upgrade vyachean/extstream/extstream. No separate tap repository, administrator privileges or in-app self-updater. The generated formula still requires a reviewed PR; explicit publication is not authorization to merge unreviewed package metadata. Host GNOME diagnostics require /usr/bin/busctl with JSON support; the Homebrew package does not replace GNOME or systemd. State remains under XDG_STATE_HOME and is not removed by uninstalling the binary.

References: [Homebrew taps](https://docs.brew.sh/Taps), [tap trust](https://docs.brew.sh/Tap-Trust), [formula cookbook](https://docs.brew.sh/Formula-Cookbook), [GitHub runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners), [cargo-about](https://embarkstudios.github.io/cargo-about/cli/generate/index.html).

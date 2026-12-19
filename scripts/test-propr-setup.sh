#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
setup="$root/.propr/setup.sh"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

make_fixture() {
    local home=$1 mockbin=$2
    mkdir -p "$home/.local/bin" "$mockbin"
    cat >"$mockbin/curl" <<'MOCK_CURL'
#!/usr/bin/env bash
set -euo pipefail
echo curl >>"${TEST_LOG:?}"
[[ "${TEST_CURL_FAIL:-0}" != 1 ]] || exit 28
while (($#)); do
    if [[ $1 == --output ]]; then output=$2; shift 2; else shift; fi
done
cat >"$output" <<'MOCK_INSTALLER'
#!/usr/bin/env bash
set -euo pipefail
bin="${CARGO_HOME:?}/bin"
mkdir -p "$bin"
cat >"$bin/rustup" <<'MOCK_RUSTUP'
#!/usr/bin/env bash
set -euo pipefail
state="${CARGO_HOME:?}/stable-installed"
echo "rustup $*" >>"${TEST_LOG:?}"
case "$*" in
    --version) echo 'rustup 1.28.0' ;;
    'toolchain list') [[ -f $state ]] && echo 'stable-x86_64-unknown-linux-gnu (default)' || : ;;
    'toolchain install stable --profile default') touch "$state" ;;
    'default stable') [[ -f $state ]] ;;
    'component list --toolchain stable --installed')
        [[ -f "${CARGO_HOME}/components-installed" ]] && cat "${CARGO_HOME}/components-installed" || : ;;
    'component add --toolchain stable rustfmt clippy')
        printf '%s\n' rustfmt-x86_64-unknown-linux-gnu clippy-x86_64-unknown-linux-gnu >"${CARGO_HOME}/components-installed" ;;
    'component add --toolchain stable clippy')
        printf '%s\n' rustfmt-x86_64-unknown-linux-gnu clippy-x86_64-unknown-linux-gnu >"${CARGO_HOME}/components-installed" ;;
    'run stable rustc --version') echo "rustc ${TEST_RUSTC_VERSION:-1.90.0} (mock)" ;;
    *) echo "unexpected rustup args: $*" >&2; exit 2 ;;
esac
MOCK_RUSTUP
cat >"$bin/cargo" <<'MOCK_CARGO'
#!/usr/bin/env bash
set -euo pipefail
echo "cargo $*" >>"${TEST_LOG:?}"
tool=${0##*/}
if [[ ${1:-} == +stable ]]; then shift; fi
case "${1:-}" in
    --version)
        case "$tool" in
            rustc) echo 'rustc 1.90.0 (mock)' ;;
            rustfmt) echo 'rustfmt 1.90.0-stable (mock)' ;;
            *) echo 'cargo 1.90.0' ;;
        esac ;;
    fmt) [[ ${2:-} == --version ]] && echo 'rustfmt 1.90.0' ;;
    clippy) [[ ${2:-} == --version ]] && echo 'clippy 0.1.90' ;;
    fetch) [[ ${2:-} == --locked ]] ;;
    *) echo "unexpected cargo args: $*" >&2; exit 2 ;;
esac
MOCK_CARGO
for proxy in rustup cargo rustc rustfmt cargo-fmt clippy-driver cargo-clippy; do
    [[ $proxy == rustup || $proxy == cargo ]] && continue
    cp "$bin/cargo" "$bin/$proxy"
    chmod 0755 "$bin/$proxy"
done
chmod 0755 "$bin/rustup" "$bin/cargo"
MOCK_INSTALLER
chmod 0700 "$output"
MOCK_CURL
    chmod 0755 "$mockbin/curl"
    printf 'preserve me\n' >"$home/.local/bin/unrelated-entry"
}

home="$work/cold-home"
mockbin="$work/mock-bin"
make_fixture "$home" "$mockbin"
export HOME="$home" CARGO_HOME="$home/.cargo" TEST_CURL_FAIL=0
export TEST_LOG="$work/operations.log"
export PATH="$mockbin:$home/.local/bin:/usr/bin:/bin"

bash -n "$setup"
bash -n "$root/scripts/test-propr-setup.sh"
grep -q '^  after_create: bash .propr/setup.sh$' "$root/.propr/workflow.yml"
grep -q '^on_blocker: report$' "$root/.propr/workflow.yml"
bash "$setup"
[[ $(command -v cargo) == "$home/.local/bin/cargo" ]]
[[ $(command -v rustc) == "$home/.local/bin/rustc" ]]
[[ $(command -v rustfmt) == "$home/.local/bin/rustfmt" ]]
[[ -L "$home/.local/bin/cargo" ]]
[[ -L "$home/.local/bin/rustup" ]]
[[ $(cat "$home/.local/bin/unrelated-entry") == 'preserve me' ]]
[[ $(find "$home/.cargo" -maxdepth 1 -name stable-installed | wc -l) == 1 ]]
grep -q '^curl$' "$TEST_LOG"
grep -Fqx 'cargo --version' "$TEST_LOG"
grep -Fqx 'cargo +stable --version' "$TEST_LOG"
grep -Fqx 'cargo fetch --locked' "$TEST_LOG"
grep -q '^rustup component add --toolchain stable rustfmt clippy$' "$TEST_LOG"

# Warm invocation must not install/add/download anything.
awk '$1 == "curl" || $0 ~ /^rustup toolchain install / || $0 ~ /^rustup component add /' "$TEST_LOG" >"$work/warm-before.log"
bash "$setup"
awk '$1 == "curl" || $0 ~ /^rustup toolchain install / || $0 ~ /^rustup component add /' "$TEST_LOG" >"$work/warm-after.log"
cmp "$work/warm-before.log" "$work/warm-after.log"

# A single missing component must add only that component.
single_home="$work/single-home"
single_bin="$work/single-bin"
make_fixture "$single_home" "$single_bin"
export HOME="$single_home" CARGO_HOME="$single_home/.cargo" TEST_LOG="$work/single-seed.log"
mkdir -p "$single_home/.cargo"
"$single_bin/curl" --output "$work/mock-rustup-installer"
chmod 0700 "$work/mock-rustup-installer"
"$work/mock-rustup-installer" -y --no-modify-path --profile default --default-toolchain stable
touch "$single_home/.cargo/stable-installed"
printf '%s\n' rustfmt-x86_64-unknown-linux-gnu >"$single_home/.cargo/components-installed"
export TEST_LOG="$work/single.log"
: >"$TEST_LOG"
export PATH="$single_bin:$single_home/.local/bin:/usr/bin:/bin"
bash "$setup"
grep -q '^rustup component add --toolchain stable clippy$' "$TEST_LOG"
! grep -q '^rustup component add --toolchain stable rustfmt clippy$' "$TEST_LOG"
! grep -q '^curl$' "$TEST_LOG"

# Existing conflicting entries are preserved and setup reports the conflict.
conflict_home="$work/conflict-home"
conflict_bin="$work/conflict-bin"
make_fixture "$conflict_home" "$conflict_bin"
printf 'keep this file\n' >"$conflict_home/.local/bin/rustfmt"
export HOME="$conflict_home" CARGO_HOME="$conflict_home/.cargo" TEST_LOG="$work/conflict.log"
export PATH="$conflict_bin:$conflict_home/.local/bin:/usr/bin:/bin"
if bash "$setup" >"$work/conflict.out" 2>&1; then
    echo 'setup unexpectedly replaced a conflicting PATH entry' >&2
    exit 1
fi
[[ $(cat "$conflict_home/.local/bin/rustfmt") == 'keep this file' ]]
grep -q 'Refusing to replace existing PATH entry' "$work/conflict.out"

# A user Rust directory that appears after system Rust on PATH is not enough;
# the post-hook agent shell must resolve the installed proxies first.
order_home="$work/order-home"
order_bin="$work/order-bin"
make_fixture "$order_home" "$order_bin"
system_bin="$work/mock-system-bin"
mkdir -p "$system_bin"
for tool in cargo rustc rustfmt; do
    cat >"$system_bin/$tool" <<'MOCK_SYSTEM_TOOL'
#!/usr/bin/env bash
set -euo pipefail
echo "unexpected system tool: $0 $*" >&2
exit 99
MOCK_SYSTEM_TOOL
    chmod 0755 "$system_bin/$tool"
done
export HOME="$order_home" CARGO_HOME="$order_home/.cargo" TEST_LOG="$work/order.log"
export PATH="$order_bin:$system_bin:$order_home/.local/bin:/usr/bin:/bin"
if bash "$setup" >"$work/order.out" 2>&1; then
    echo 'setup unexpectedly accepted system Rust ahead of its installed proxies' >&2
    exit 1
fi
grep -q 'Expected cargo from .* on the agent PATH' "$work/order.out"
! grep -q 'unexpected system tool' "$work/order.out"

# Actual Codex hook PATH may contain neither user directory.
fallback_home="$work/fallback-home"
fallback_bin="$work/fallback-bin"
make_fixture "$fallback_home" "$fallback_bin"
export HOME="$fallback_home" CARGO_HOME="$fallback_home/.cargo" TEST_LOG="$work/fallback.log"
export PATH="$fallback_bin:$system_bin:/usr/bin:/bin"
bash "$setup"
[[ $(command -v cargo) == "$system_bin/cargo" ]]
env PATH="$CARGO_HOME/bin:$PATH" bash --noprofile --norc -c '[[ $(command -v cargo) == "$CARGO_HOME/bin/cargo" ]]; cargo --version; rustc --version'
grep -Fqx 'cargo fetch --locked' "$TEST_LOG"

# A stale stable compiler is rejected before component setup or proxy linking.
old_home="$work/old-home"
old_bin="$work/old-bin"
make_fixture "$old_home" "$old_bin"
mkdir -p "$old_home/.cargo"
touch "$old_home/.cargo/stable-installed"
export HOME="$old_home" CARGO_HOME="$old_home/.cargo" TEST_LOG="$work/old.log" TEST_RUSTC_VERSION=1.88.0
export PATH="$old_bin:$old_home/.local/bin:/usr/bin:/bin"
if bash "$setup" >"$work/old.out" 2>&1; then
    echo 'setup unexpectedly accepted stable Rust below Cargo.toml rust-version' >&2
    exit 1
fi
grep -q 'does not meet Cargo.toml rust-version 1.89' "$work/old.out"
grep -q '^rustup run stable rustc --version$' "$TEST_LOG"
! grep -q '^cargo fetch --locked$' "$TEST_LOG"
! grep -q '^rustup component add ' "$TEST_LOG"
[[ ! -e "$old_home/.local/bin/cargo" ]]
unset TEST_RUSTC_VERSION

# A cold installer transport failure must fail instead of reaching system Cargo.
failure_home="$work/failure-home"
failure_bin="$work/failure-bin"
make_fixture "$failure_home" "$failure_bin"
export HOME="$failure_home" CARGO_HOME="$failure_home/.cargo"
export PATH="$failure_bin:$failure_home/.local/bin:/usr/bin:/bin" TEST_CURL_FAIL=1
export TEST_LOG="$work/failure.log"
if bash "$setup"; then
    echo 'setup unexpectedly succeeded after installer download failure' >&2
    exit 1
fi
echo 'ProPR Rust setup fixture checks passed'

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
case "$*" in
    --version) echo 'rustup 1.28.0' ;;
    'toolchain list') [[ -f $state ]] && echo 'stable-x86_64-unknown-linux-gnu (default)' || : ;;
    'toolchain install stable --profile default') touch "$state" ;;
    'default stable') [[ -f $state ]] ;;
    'component list --toolchain stable --installed')
        [[ -f "${CARGO_HOME}/components-installed" ]] && cat "${CARGO_HOME}/components-installed" || : ;;
    'component add --toolchain stable rustfmt clippy')
        printf '%s\n' rustfmt-x86_64-unknown-linux-gnu clippy-x86_64-unknown-linux-gnu >"${CARGO_HOME}/components-installed" ;;
    *) echo "unexpected rustup args: $*" >&2; exit 2 ;;
esac
MOCK_RUSTUP
cat >"$bin/cargo" <<'MOCK_CARGO'
#!/usr/bin/env bash
set -euo pipefail
[[ ${1:-} == +stable ]] || { echo "missing +stable: $*" >&2; exit 2; }
case "${2:-}" in
    --version) echo 'cargo 1.90.0' ;;
    fmt) [[ ${3:-} == --version ]] && echo 'rustfmt 1.90.0' ;;
    clippy) [[ ${3:-} == --version ]] && echo 'clippy 0.1.90' ;;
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
export PATH="$mockbin:$home/.local/bin:/usr/bin:/bin"

bash -n "$setup"
bash "$setup"
[[ -L "$home/.local/bin/cargo" ]]
[[ -L "$home/.local/bin/rustup" ]]
[[ $(cat "$home/.local/bin/unrelated-entry") == 'preserve me' ]]
[[ $(find "$home/.cargo" -maxdepth 1 -name stable-installed | wc -l) == 1 ]]

# Warm invocation must reuse the installed toolchain without downloading again.
rm "$mockbin/curl"
bash "$setup"

# A cold installer transport failure must fail instead of reaching system Cargo.
failure_home="$work/failure-home"
failure_bin="$work/failure-bin"
make_fixture "$failure_home" "$failure_bin"
export HOME="$failure_home" CARGO_HOME="$failure_home/.cargo"
export PATH="$failure_bin:$failure_home/.local/bin:/usr/bin:/bin" TEST_CURL_FAIL=1
if bash "$setup"; then
    echo 'setup unexpectedly succeeded after installer download failure' >&2
    exit 1
fi
echo 'ProPR Rust setup fixture checks passed'

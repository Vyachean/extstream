#!/usr/bin/env bash
set -euo pipefail

# ProPR runs this hook as node in a child shell, so PATH changes must be made
# persistent through the user's existing PATH directories rather than exports.

home=${HOME:?HOME must be set}
cargo_home=${CARGO_HOME:-"$home/.cargo"}
cargo_bin="$cargo_home/bin"
user_bin="$home/.local/bin"
export RUSTUP_HTTP_TIMEOUT=120
# Bound registry/index access during setup as well as the later build. The
# fetch preflight below has an outer wall-clock limit too.
export CARGO_HTTP_TIMEOUT=30
export CARGO_NET_RETRY=2
case ":${PATH:-}:" in
    *":$user_bin:"*) ;;
    *)
        user_bin="$home/bin"
        case ":${PATH:-}:" in
            *":$user_bin:"*) ;;
            *) user_bin="$cargo_bin" ;;
        esac
        ;;
esac

mkdir -p -- "$cargo_bin" "$user_bin"
rustup="$cargo_bin/rustup"

if [[ ! -x "$rustup" ]]; then
    case "$(uname -m)" in
        x86_64) rust_target=x86_64-unknown-linux-gnu ;;
        aarch64|arm64) rust_target=aarch64-unknown-linux-gnu ;;
        *) echo "Unsupported Rust executor architecture: $(uname -m)" >&2; exit 1 ;;
    esac
    installer_url="https://static.rust-lang.org/rustup/dist/$rust_target/rustup-init"
    installer_dir=$(mktemp -d "${TMPDIR:-/tmp}/extstream-rustup.XXXXXX")
    installer="$installer_dir/rustup-init"
    trap 'rm -rf -- "$installer_dir"' EXIT
    curl --fail --silent --show-error --location \
        --proto '=https' --tlsv1.2 \
        --connect-timeout 10 --max-time 120 --retry 2 --retry-delay 2 \
        "$installer_url" --output "$installer"
    chmod 0700 "$installer"
    CARGO_HOME="$cargo_home" "$installer" -y --no-modify-path --profile default --default-toolchain stable
    trap - EXIT
    rm -rf -- "$installer_dir"
fi

# Reuse an installed stable toolchain without updating it. Install stable only
# when absent, and add only missing standard developer components.
toolchains=$("$rustup" toolchain list)
if ! printf '%s\n' "$toolchains" | awk '$1 == "stable" || $1 ~ /^stable-/ { found=1 } END { exit !found }'; then
    "$rustup" toolchain install stable --profile default
fi
"$rustup" default stable
# Do not select an installed stable channel that predates this package's MSRV.
required_rust=$(sed -n 's/^rust-version = "\([0-9][0-9.]*\)"$/\1/p' "$(dirname -- "${BASH_SOURCE[0]}")/../Cargo.toml")
if [[ ! $required_rust =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]]; then
    echo 'Could not read a valid rust-version from Cargo.toml' >&2
    exit 1
fi
rust_version=$("$rustup" run stable rustc --version | awk '{print $2}')
if [[ ! $rust_version =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || \
    [[ $(printf '%s\n%s\n' "$required_rust" "$rust_version" | sort -V | head -n1) != "$required_rust" ]]; then
    echo "Installed stable Rust $rust_version does not meet Cargo.toml rust-version $required_rust; update the stable toolchain and rerun setup" >&2
    exit 1
fi
installed_components=$("$rustup" component list --toolchain stable --installed)
missing=()
for component in rustfmt clippy; do
    if ! printf '%s\n' "$installed_components" | awk -v c="$component" '$1 == c || index($1, c "-") == 1 { found=1 } END { exit !found }'; then
        missing+=("$component")
    fi
done
if ((${#missing[@]})); then
    "$rustup" component add --toolchain stable "${missing[@]}"
fi

# Link only rustup's command proxies. Refuse to replace anything already in
# the user's PATH directory, including unrelated regular files and symlinks.
for proxy in rustup cargo rustc rustfmt cargo-fmt clippy-driver cargo-clippy; do
    source="$cargo_bin/$proxy"
    [[ -x "$source" ]] || continue
    destination="$user_bin/$proxy"
    [[ "$destination" != "$source" ]] || continue
    if [[ -e "$destination" || -L "$destination" ]]; then
        if [[ -L "$destination" && "$(readlink -- "$destination")" == "$source" ]]; then
            continue
        fi
        echo "Refusing to replace existing PATH entry: $destination" >&2
        exit 1
    fi
    ln -s -- "$source" "$destination"
done

# Verify what the agent will see after this hook's shell exits. An explicit
# original PATH also catches accidental reliance on this process's environment.
if [[ "$user_bin" == "$cargo_bin" ]]; then
    echo 'Executor PATH lacks user bin; agent must prepend ${CARGO_HOME:-$HOME/.cargo}/bin before Rust commands' >&2
    export PATH="$cargo_bin:$PATH"
fi
env PATH="$PATH" HOME="$home" CARGO_HOME="$cargo_home" USER_RUST_BIN="$user_bin" bash --noprofile --norc -c '
    set -euo pipefail
    expected_bin=${USER_RUST_BIN:?}
    for tool in cargo rustc rustfmt; do
        resolved=$(command -v "$tool")
        if [[ $resolved != "$expected_bin/$tool" ]]; then
            echo "Expected $tool from $expected_bin on the agent PATH, got $resolved" >&2
            exit 1
        fi
    done
    cargo +stable --version
    rustc +stable --version
    rustfmt +stable --version
    cargo +stable fmt --version
    cargo +stable clippy --version
    # Confirm default toolchain selection, not just explicit +stable access.
    stable_cargo=$(cargo +stable --version | awk "{print \$2}")
    default_cargo=$(cargo --version | awk "{print \$2}")
    stable_rustc=$(rustc +stable --version | awk "{print \$2}")
    default_rustc=$(rustc --version | awk "{print \$2}")
    stable_rustfmt=$(rustfmt +stable --version | awk "{print \$2}" | cut -d- -f1)
    default_rustfmt=$(rustfmt --version | awk "{print \$2}" | cut -d- -f1)
    [[ $default_cargo == "$stable_cargo" && $default_rustc == "$stable_rustc" && $default_rustfmt == "$stable_rustfmt" ]] || {
        echo "Default Rust selection differs from stable (cargo $default_cargo/$stable_cargo, rustc $default_rustc/$stable_rustc, rustfmt $default_rustfmt/$stable_rustfmt)" >&2
        exit 1
    }
    echo "Default Rust versions: cargo $default_cargo, rustc $default_rustc, rustfmt $default_rustfmt"
    # Ensure every locked dependency is reachable before handing off to the
    # agent. Cargo HTTP timeouts/retries above and this wall limit bound it.
    timeout 180 cargo fetch --locked
'

#!/usr/bin/env bash
# CI-only: populate a cache with the pristine, pinned public Fedora image.
# No guest files, credentials, mutable disk or runner binaries are cached.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
umask 077
cache="${1:?Pass a private image cache directory}"
mkdir -p "$cache"
image=Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2
base=https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images
digest=50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0
verify() {
    printf '%s  %s\n' "$digest" "$1" | sha256sum -c - >&2
}
if [[ -e "$cache/$image" || -L "$cache/$image" ]]; then
    test -f "$cache/$image" && test ! -L "$cache/$image"
    verify "$cache/$image"
    echo 'Verified cached Fedora base image' >&2
else
    tmp="$(mktemp "$cache/.download.XXXXXX")"
    trap 'rm -f -- "$tmp"' EXIT
    curl --fail --location --retry 3 --proto '=https' --proto-redir '=https' --max-time 300 \
        "$base/$image" -o "$tmp"
    verify "$tmp"
    mv -- "$tmp" "$cache/$image"
    echo 'Downloaded and verified Fedora base image' >&2
fi
printf '%s\n' "$cache/$image"

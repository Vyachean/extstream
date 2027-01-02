#!/usr/bin/env bash
set -euo pipefail
if [[ $# != 2 ]]; then
    echo 'Usage: render-dev-fixture.sh ABSOLUTE-EXTSTREAM OUTPUT-DIR' >&2
    exit 2
fi
binary=$(realpath -e -- "$1")
[[ "$binary" == "$1" && -f "$binary" && -x "$binary" && ! -L "$1" ]] || {
    echo 'Executable must be a canonical, regular absolute executable path.' >&2
    exit 1
}
out=$2
mkdir -p -- "$out"
for file in metadata.json extension.js prefs.js preferences-ui.js preferences-ui-composition.js preferences-ui-controls.js preferences-ui-lifecycle.js preferences-window-lifecycle.js preferences-refresh.js preferences-source-list.js preferences-source-flow.js preferences-source-review.js preferences-operation.js preferences-presentation.js preferences-overview.js preferences-add-view.js preferences-install-flow.js preferences-source-view.js client.js client-io.js client-flags.js client-process.js client-trust.js client-errors.js client-operations.js client-sources.js client-json.js client-views.js client-review.js poll.js; do
    install -m 0644 "$(dirname "$0")/$file" "$out/$file"
done
manifest="$(dirname "$0")/../Cargo.toml"
version=$(sed -n 's/^version = "\([0-9]*\)\.\([0-9]*\)\.\([0-9]*\)"$/\1.\2.\3/p' "$manifest" | head -n1)
[[ -n "$version" ]] || { echo 'Could not read Cargo version.' >&2; exit 1; }
IFS=. read -r major minor patch <<<"$version"
(( major <= 999 && minor < 1000 && patch < 1000 )) || { echo 'Version exceeds deterministic metadata bounds.' >&2; exit 1; }
numeric=$((major * 1000000 + minor * 1000 + patch))
python3 - "$out/metadata.json" "$version" "$numeric" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["version-name"] = sys.argv[2]
data["version"] = int(sys.argv[3])
path.write_text(json.dumps(data, indent=2) + "\n")
PY
printf 'export const executablePath = %s;\n' "$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$binary")" > "$out/config.js"

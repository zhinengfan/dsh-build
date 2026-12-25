#!/bin/sh
# Replay the reviewed dsh-build changes against the published ratatui-core crate.
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ] || { [ "$#" -eq 2 ] && [ "$2" != "--check" ]; }; then
    echo "usage: $0 <ratatui-core-0.1.2 source directory> [--check]" >&2
    exit 2
fi
source_dir=$(cd "$1" && pwd)
crate_dir=$(cd "$(dirname "$0")/.." && pwd)
provenance="$crate_dir/provenance"
patch="$provenance/ratatui-core-0.1.2-terminal.patch"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
(cd "$source_dir" && shasum -a 256 -c "$provenance/ratatui-core-0.1.2-upstream.sha256")
python3 "$provenance/prepare-terminal.py" "$source_dir" "$tmp"
(
    cd "$tmp"
    git apply --check "$patch"
    git apply "$patch"
    shasum -a 256 -c "$provenance/terminal-output.sha256"
)

while read -r digest path; do
    if [ "${2:-}" = "--check" ]; then
        cmp "$tmp/$path" "$crate_dir/$path"
    else
        mkdir -p "$crate_dir/$(dirname "$path")"
        cp "$tmp/$path" "$crate_dir/$path"
    fi
done < "$provenance/terminal-output.sha256"

echo "Terminal replay verified (${2:---install})."

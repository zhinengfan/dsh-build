#!/usr/bin/env bash
set -eu

compiler="$1"
shift
root="$(cd "$(dirname "$0")/.." && pwd -P)"
sysroot="$("$compiler" --print sysroot)"
exec "$compiler" "$@" \
  --remap-path-prefix="$sysroot=/rust" \
  --remap-path-prefix="$root=/dsh-build" \
  --remap-path-prefix="${CARGO_HOME:-$HOME/.cargo}=/cargo"

#!/usr/bin/env bash
set -euo pipefail

plugin="$(cd "$(dirname "$0")/.." && pwd -P)"
root="$(cd "$plugin/../.." && pwd -P)"
crate="$root/crates/dsh-build-tui"
fail() { echo "$*" >&2; exit 1; }

mode=${1:-}
case "$mode" in
  debug) flags=(--lib --features napi-tests); output="$plugin/.test-dist/tui.node" ;;
  release) flags=(--release --lib); output= ;;
  *) fail "usage: $0 debug|release [--key key] [--target triple] [--output file.node]" ;;
esac
shift
node_key=$(node -p 'process.platform + "-" + process.arch +
  (process.platform === "linux" && process.report.getReport().header.glibcVersionRuntime ? "-gnu" : "")')
key=$node_key
target=${CARGO_BUILD_TARGET:-}
while (( $# )); do
  case "$1" in
    --key) key=${2:?missing key} ;;
    --target) target=${2:?missing triple} ;;
    --output) [[ $mode == release ]] || fail "Only release accepts --output"; output=${2:?missing output} ;;
    *) fail "Unknown option: $1" ;;
  esac
  shift 2
done

read -r triple minimum < <(python3 -B "$root/tools/native_targets.py" "$key")
host=$(rustc -vV | sed -n 's/^host: //p')
[[ $key == "$node_key" && $host == "$triple" ]] ||
  fail "Expected $key ($triple), got Node $node_key and Rust $host"
[[ ${target:-$host} == "$host" ]] || fail "Cannot build --target $target on $host"
output=${output:-"$plugin/native/dsh_build_tui.$key.node"}
directory=$(dirname "$output")
[[ $output == *.node && ! -d $output && ! -L $output && ! -L $directory ]] || fail "Invalid binding path: $output"
if [[ ${output##*/} == dsh_build_tui.* && ${output##*/} != "dsh_build_tui.$key.node" ]]; then
  fail "Binding filename does not match $key"
fi
if [[ $key == darwin-* ]]; then
  ext=dylib
  if [[ $key == darwin-x64 ]]; then export MACOSX_DEPLOYMENT_TARGET=$minimum; fi
else
  ext=so
fi

export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$crate/target"}
if [[ $CARGO_TARGET_DIR != /* ]]; then CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR"; fi
if [[ -n $target ]]; then flags+=(--target "$target"); fi
artifact="$CARGO_TARGET_DIR/${target:+$target/}$mode/libdsh_build_tui.$ext"
(cd "$crate" && cargo build --locked "${flags[@]}" --message-format=json-render-diagnostics) |
  python3 -B -c '
import json, sys
from pathlib import Path
path, mode = Path(sys.argv[1]), sys.argv[2]
matches = [item for item in map(json.loads, sys.stdin)
           if item["reason"] == "compiler-artifact" and item["target"]["name"] == "dsh_build_tui"
           and path.resolve() in (Path(name).resolve() for name in item["filenames"])]
if path.is_symlink() or len(matches) != 1 or ("napi-tests" in matches[0]["features"]) != (mode == "debug"):
    raise SystemExit(f"Cargo did not produce the expected {mode} binding at {path}")
' "$artifact" "$mode"

mkdir -p "$directory"
stage=$(mktemp -d "$output.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
binding="$stage/${output##*/}"
cp "$artifact" "$binding"
chmod 755 "$binding"
if [[ $ext == dylib ]]; then
  arch=${host%%-*}
  [[ $(lipo -archs "$binding") == "${arch/aarch64/arm64}" ]] || fail "Unexpected Mach-O architecture"
  otool -l "$binding" | awk -v min="$minimum" '
    $1 == "minos" && $2 == min { ok = 1 }
    $2 == "LC_RPATH" { exit 1 }
    END { if (!ok) exit 1 }' || fail "Unexpected Mach-O deployment target or rpath"
  otool -L "$binding" | awk '
    NR == 2 && $1 != "@rpath/libdsh_build_tui.dylib" { exit 1 }
    NR > 2 && $1 !~ /^\/(usr\/lib|System\/Library\/Frameworks)\// { exit 1 }
    END { if (NR < 3) exit 1 }' || fail "Unexpected Mach-O install name or dependency"
  codesign -f -s - "$binding"
  codesign --verify --strict "$binding"
  cdhash=$(codesign -dv --verbose=4 "$binding" 2>&1 | sed -n 's/^CDHash=//p')
  [[ -n $cdhash ]] || fail "Missing CDHash"
elif command -v readelf >/dev/null; then
  readelf -d "$binding" | grep 'FLAGS_1.*NODELETE' >/dev/null || fail "Cannot verify GNU NODELETE"
elif [[ $mode == release ]]; then
  fail "Linux release builds require readelf"
fi
sha=$(node -p 'require("crypto").hash("sha256", require("fs").readFileSync(process.argv[1]))' "$binding")
if [[ $mode == release && -n ${DSH_NATIVE_GRAPHS:-} ]]; then
  graph="$DSH_NATIVE_GRAPHS/$key.json"
  [[ ! -L $DSH_NATIVE_GRAPHS && ! -L $graph && ! -d $graph ]] || fail "Invalid graph path: $graph"
  mkdir -p "$DSH_NATIVE_GRAPHS"
  python3 -B "$plugin/scripts/pack-notices.py" --graph "$key" "$binding" > "$stage/graph.json"
  mv -f "$stage/graph.json" "$graph"
fi
mv -f "$binding" "$output"
if [[ $ext == dylib ]]; then echo "CDHash=$cdhash"; fi
echo "sha256=$sha"

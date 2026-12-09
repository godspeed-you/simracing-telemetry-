#!/usr/bin/env bash
# Smoke test of a release binary on synthetic data only (no recordings).
#
#   scripts/smoke-release.sh PATH/TO/simtel[.exe] EXPECTED_VERSION
#
# Exercises every store/replay command once, including two concurrent
# imports, and prints the deterministic virtual-clock trace hash, which must
# be identical on every platform. Works on Linux and in Git Bash on Windows.
set -euo pipefail
bin=$1 want=$2
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
st="$work/store"
step() { echo "smoke: $*"; }

v=$("$bin" --version)
[ "$v" = "simtel $want" ] || { echo "version mismatch: '$v' != 'simtel $want'"; exit 1; }
step "version ok ($v)"

"$bin" synth-ld --out "$work/s.ld" >/dev/null
# Two importers at once on a fresh store: one imports, one finds it present.
"$bin" import "$work/s.ld" --store "$st" --json >"$work/i1.json" &
p1=$!
"$bin" import "$work/s.ld" --store "$st" --json >"$work/i2.json"
wait "$p1"
outcomes=$(cat "$work/i1.json" "$work/i2.json" | grep -o '"outcome": *"[a-z_]*"' | sort | tr -d ' ' | tr '\n' ' ')
[ "$outcomes" = '"outcome":"already_present" "outcome":"imported" ' ] || { echo "unexpected outcomes: $outcomes"; exit 1; }
step "concurrent import ok"

id=s-7a91e36555856997
"$bin" list --store "$st" --json | grep -q "\"$id\"" || { echo "list misses $id"; exit 1; }
"$bin" inspect "$id" --store "$st" >/dev/null
"$bin" verify "$id" --store "$st" >/dev/null
"$bin" export "$id" --out "$work/export" --store "$st" >/dev/null
[ -s "$work/export/manifest.json" ] && [ -s "$work/export/data.stdata" ] || { echo "export incomplete"; exit 1; }
"$bin" doctor --deep --store "$st" >/dev/null
step "list/inspect/verify/export/doctor ok"

h1=$("$bin" replay "$id" --store "$st" --speed 10 --virtual-clock --gap 1:2 --at pause@3 --at resume@4 --json | grep -o '"trace_sha256": *"[0-9a-f]*"')
h2=$("$bin" replay "$id" --store "$st" --speed 10 --virtual-clock --gap 1:2 --at pause@3 --at resume@4 --json | grep -o '"trace_sha256": *"[0-9a-f]*"')
[ -n "$h1" ] && [ "$h1" = "$h2" ] || { echo "replay not deterministic: $h1 / $h2"; exit 1; }
step "replay deterministic: $h1"
step "PASS"

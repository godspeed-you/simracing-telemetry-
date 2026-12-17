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

# --- SPEC-002: embedded dashboard, HTTP API and WebSocket from an empty
# directory, offline (no frontend sources, no Node runtime, loopback only).
case "$bin" in /*|?:*) abs_bin=$bin ;; *) abs_bin="$PWD/$bin" ;; esac
if command -v python3 >/dev/null 2>&1 && python3 -c 'import sys' >/dev/null 2>&1; then py=python3; else py=python; fi
here=$(cd "$(dirname "$0")" && pwd)
empty="$work/empty"
mkdir -p "$empty"
( cd "$empty" && exec "$abs_bin" serve --store "$st" --bind 127.0.0.1:0 --session "$id" --autoplay --json ) >"$work/serve.out" 2>"$work/serve.err" &
spid=$!
trap 'kill "$spid" 2>/dev/null || true; rm -rf -- "$work"' EXIT
for _ in $(seq 1 50); do [ -s "$work/serve.out" ] && break; sleep 0.2; done
addr=$(grep -o '"addr": *"[^"]*"' "$work/serve.out" | head -n1 | sed 's/.*"\([^"]*\)"$/\1/')
[ -n "$addr" ] || { echo "serve did not start"; cat "$work/serve.err"; exit 1; }
grep -q '"dashboard_embedded": *true' "$work/serve.out" || { echo "dashboard not embedded"; exit 1; }
base="http://$addr"
curl -fsS "$base/api/v1/health" | grep -q '"ok"' || { echo "health failed"; exit 1; }
page=$(curl -fsS -D "$work/h.txt" "$base/")
echo "$page" | grep -q '<div id="app">' || { echo "index.html missing"; exit 1; }
grep -qi "^content-security-policy: default-src 'self'" "$work/h.txt" || { echo "CSP header missing"; exit 1; }
asset=$(echo "$page" | grep -o '/assets/[^"]*\.js' | head -n1)
curl -fsS -o /dev/null "$base$asset" || { echo "asset $asset not served"; exit 1; }
if echo "$page" | grep -Eq 'https?://'; then echo "index.html references an external URL"; exit 1; fi
# Protocol 2 with v1 compatibility (SPEC-003B, ADR-0007).
curl -fsS "$base/api/v1/capabilities" | grep -q '"protocols":\[2,1\]' || { echo "capabilities failed"; exit 1; }
curl -fsS "$base/api/v2/capabilities" >/dev/null || { echo "v2 capabilities failed"; exit 1; }
code=$(curl -s -o /dev/null -w '%{http_code}' -H 'Host: evil.example' "$base/api/v1/health")
[ "$code" = 403 ] || { echo "foreign Host not rejected ($code)"; exit 1; }
"$py" "$here/ws-smoke.py" "$addr" 1
"$py" "$here/ws-smoke.py" "$addr" 2
kill "$spid" 2>/dev/null || true
wait "$spid" 2>/dev/null || true
step "serve: embedded UI, API, Host check and WebSocket ok"
step "PASS (serve)"

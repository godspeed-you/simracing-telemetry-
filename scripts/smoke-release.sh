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

# --- SPEC-005A: the native path of this exact binary with the SYNTHETIC game
# (on Windows through real named mappings and the read-only Win32 reader).
# This proves the application path; it is not evidence about the real game.
json() { "$py" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$1" "$2"; }
"$bin" acevo-abi --json >"$work/abi.json"
[ "$(json "$work/abi.json" 'len(d[0]["channels"])')" -ge 6 ] || { echo "acevo-abi: no channels"; exit 1; }
"$bin" raw-record --acevo-synthetic "start=0.5,pause=2-3" --out "$work/n.straw" --hz 200 --seconds 5 >"$work/rec.json" 2>"$work/rec.err" \
  || { echo "raw-record failed"; cat "$work/rec.err" "$work/rec.json"; exit 1; }
[ "$(json "$work/rec.json" 'd["recording"]["lost_observations"]')" = 0 ] || { echo "raw-record lost observations"; cat "$work/rec.json"; exit 1; }
step "raw-record: $(json "$work/rec.json" '"ticks %d, overruns %d, tick p50/p99/max %d/%d/%d us" % (d["acquisition"]["ticks"], d["acquisition"]["overruns"], d["tick_interval"]["p50_us"], d["tick_interval"]["p99_us"], d["tick_interval"]["max_us"])')"
"$bin" raw-inspect "$work/n.straw" --json >"$work/insp.json" || { echo "raw-inspect reports an issue"; exit 1; }
[ "$(json "$work/insp.json" '(d["format_version"], d["complete"], d["issue"], d["monotonic"])')" = "(2, True, None, True)" ] \
  || { echo "raw-inspect: unexpected report"; cat "$work/insp.json"; exit 1; }
"$bin" raw-decode "$work/n.straw" --json >"$work/dec1.json"
"$bin" raw-decode "$work/n.straw" --json >"$work/dec2.json"
t1=$(json "$work/dec1.json" 'd["decode_trace_sha256"]'); t2=$(json "$work/dec2.json" 'd["decode_trace_sha256"]')
[ "$t1" = "$t2" ] && [ "$t1" != "[]" ] || { echo "raw decoding not deterministic or empty: $t1 / $t2"; exit 1; }
[ "$(json "$work/dec1.json" '(d["compat"]["result"], len(d["sessions"]), d["sessions"][0]["synthetic"], d["decode_stats"]["stale_periods"] >= 1)')" = "('supported', 1, True, True)" ] \
  || { echo "raw-decode: unexpected result"; exit 1; }
# an untested game build is refused unless accepted explicitly
"$bin" raw-record --acevo-synthetic "build=9.9.9" --out "$work/u.straw" --hz 100 --seconds 2 >/dev/null 2>&1
"$bin" raw-decode "$work/u.straw" --json >"$work/u1.json"
"$bin" raw-decode "$work/u.straw" --json --accept-untested-build >"$work/u2.json"
[ "$(json "$work/u1.json" '(d["compat"]["result"], len(d["sessions"]))')" = "('untested_build', 0)" ] || { echo "untested build was decoded"; exit 1; }
[ "$(json "$work/u2.json" 'len(d["sessions"])')" = 1 ] || { echo "--accept-untested-build did not decode"; exit 1; }
"$bin" import "$work/n.straw" --store "$st" --json >"$work/ni.json"
nid=$(json "$work/ni.json" 'd["sessions"][0]["session_id"]')
[ "$(json "$work/ni.json" '(d["sessions"][0]["outcome"], d["sessions"][0]["source_kind"])')" = "('imported', 'native_raw')" ] || { echo "native import failed"; exit 1; }
"$bin" verify "$nid" --store "$st" >/dev/null
n1=$("$bin" replay "$nid" --store "$st" --speed 10 --virtual-clock --json | grep -o '"trace_sha256": *"[0-9a-f]*"')
n2=$("$bin" replay "$nid" --store "$st" --speed 10 --virtual-clock --json | grep -o '"trace_sha256": *"[0-9a-f]*"')
[ -n "$n1" ] && [ "$n1" = "$n2" ] || { echo "native replay not deterministic"; exit 1; }
step "native raw: record, verify, deterministic decode ($t1), untested build refused, import + deterministic replay ok"

# Live server on the synthetic game: starts before the game, reaches `live`,
# streams, records, and refuses replay control.
( cd "$empty" && exec "$abs_bin" serve --store "$work/live-store" --bind 127.0.0.1:0 --source acevo \
    --acevo-synthetic "start=1.5" --record "$work/liverec" --json ) >"$work/live.out" 2>"$work/live.err" &
lpid=$!
trap 'kill "$spid" "$lpid" 2>/dev/null || true; rm -rf -- "$work"' EXIT
for _ in $(seq 1 50); do [ -s "$work/live.out" ] && break; sleep 0.2; done
laddr=$(grep -o '"addr": *"[^"]*"' "$work/live.out" | head -n1 | sed 's/.*"\([^"]*\)"$/\1/')
[ -n "$laddr" ] || { echo "live serve did not start"; cat "$work/live.err"; exit 1; }
lbase="http://$laddr"
curl -fsS "$lbase/api/v1/replay/state" >"$work/s0.json"
[ "$(json "$work/s0.json" '(d["mode"], d["source"]["kind"], d["source"]["synthetic"])')" = "('live', 'acevo', True)" ] || { echo "not a live server"; cat "$work/s0.json"; exit 1; }
state=""
for _ in $(seq 1 75); do
  curl -fsS "$lbase/api/v1/replay/state" >"$work/s1.json"
  state=$(json "$work/s1.json" 'd["source"]["state"]')
  [ "$state" = live ] && break
  sleep 0.2
done
[ "$state" = live ] || { echo "live source did not become live ($state)"; cat "$work/s1.json" "$work/live.err"; exit 1; }
curl -fsS "$lbase/api/v1/capabilities" | grep -q '"native_sources":\["acevo"\]' || { echo "capabilities do not list acevo"; exit 1; }
"$py" "$here/ws-smoke.py" "$laddr" 1
"$py" "$here/ws-smoke.py" "$laddr" 2
sleep 1
curl -fsS "$lbase/api/v1/diagnostics" >"$work/diag.json"
[ "$(json "$work/diag.json" '(d["live"]["event_queue"]["dropped_samples"], d["live"]["recording"]["lost_observations"], d["live"]["decode"]["samples"] > 1000)')" = "(0, 0, True)" ] \
  || { echo "live diagnostics: unexpected"; cat "$work/diag.json"; exit 1; }
step "live: $(json "$work/diag.json" '"ticks %d, tick p50/p99/max %d/%d/%d us, samples %d" % (d["live"]["acquisition"]["ticks"], d["live"]["acquisition"]["tick_interval"]["p50_us"], d["live"]["acquisition"]["tick_interval"]["p99_us"], d["live"]["acquisition"]["tick_interval"]["max_us"], d["live"]["decode"]["samples"])')"
kill "$lpid" 2>/dev/null || true
wait "$lpid" 2>/dev/null || true
# A killed server leaves a recording whose complete frames all verify.
lrec=$(ls "$work"/liverec/acevo-*.straw | head -n1)
"$bin" raw-inspect "$lrec" --json >"$work/linsp.json" || { echo "live recording has an integrity issue"; cat "$work/linsp.json"; exit 1; }
[ "$(json "$work/linsp.json" 'd["frames"] > 500')" = True ] || { echo "live recording is empty"; exit 1; }
step "live server: waiting -> live, stream, recording (complete=$(json "$work/linsp.json" 'd["complete"]')) ok"
step "PASS (native, synthetic game)"

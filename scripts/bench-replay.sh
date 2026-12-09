#!/usr/bin/env bash
# Paced replay benchmark (SPEC-001 F06). Linux only (reads /proc).
#
#   scripts/bench-replay.sh SIMTEL STORE SESSION SPEED OUTDIR [extra replay args...]
#
# Runs `simtel replay` under /usr/bin/time -v, samples the process RSS every
# second into OUTDIR/rss.csv and writes the replay summary to
# OUTDIR/summary.json. OUTDIR must be outside the repository when the store
# contains private recordings.
set -euo pipefail
export LC_ALL=C
simtel=$1 store=$2 session=$3 speed=$4 out=$5
shift 5
mkdir -p "$out"
echo "elapsed_s,vmrss_kib,vmhwm_kib,threads" > "$out/rss.csv"
/usr/bin/time -v -o "$out/time.txt" \
  "$simtel" replay "$session" --store "$store" --speed "$speed" --json "$@" \
  > "$out/summary.json" &
tpid=$!
# The child of /usr/bin/time is the simtel process.
pid=""
for _ in $(seq 1 50); do
  pid=$(pgrep -P "$tpid" || true)
  [ -n "$pid" ] && break
  sleep 0.1
done
start=$(date +%s.%N)
while [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; do
  st=/proc/$pid/status
  if [ -r "$st" ]; then
    rss=$(awk '/^VmRSS/{print $2}' "$st" || true)
    hwm=$(awk '/^VmHWM/{print $2}' "$st" || true)
    thr=$(awk '/^Threads/{print $2}' "$st" || true)
    now=$(date +%s.%N)
    el=$(awk -v a="$start" -v b="$now" 'BEGIN { printf "%.1f", b - a }')
    if [ -n "$rss" ]; then
      echo "$el,$rss,$hwm,$thr" >> "$out/rss.csv"
    fi
  fi
  sleep 1
done
rc=0
wait "$tpid" || rc=$?
echo "exit=$rc" >> "$out/time.txt"
exit "$rc"

# Product definition
Status: proposed baseline | 2026-12-09

## Vision
Local-first sim racing telemetry and coaching platform: turn recorded and live driving data into actionable, reproducible feedback. First target: Assetto Corsa EVO, BMW M4 GT3 Evo, Nürburgring Tourist layout. Primary live client is a tablet mounted at the rig, connected over Wi-Fi; desktop is the detailed analysis client. No cloud, account or LLM required.

## Workflows
- Driver: open a bookmarked LAN URL, pair the tablet once with a four-digit PIN shown by the server, select reference lap, drive; see speed, gear, delta, pedal comparisons and a track map at a glance. No interaction required while moving. (The map needs a position source: current MoTeC recordings have none, native AC EVO positions are SPEC-005.)
- Engineer: inspect synchronized traces, tyres, suspension, braking and grip; freeze and zoom after a run.
- Analyst: import recordings, select multiple laps, align by distance, inspect corner losses and compare setups; export results with provenance.
- Coach: identify repeated, measurable differences, propose one test at a time, track improvement and consistency across sessions.

## Priorities
P0: reliable data, offline replay, responsive UI, reference comparison, track map, simple and bounded tablet pairing, local storage, low game overhead. P1: native live capture, unattended startup, vehicle dynamics. P2: setup A/B tests, training history, optional voice feedback. Multi-sim architecture now, additional simulator implementations later.

## Non-goals
Game modification, automated driving, input injection, anti-cheat bypass, cloud analytics, public leaderboard, automatic setup writes, claims of optimal setup from observational data alone. No replay-file reverse engineering required for first release.

## Success measures
A real MoTeC session can be imported and replayed end-to-end on Linux; a tablet can display it without scrolling in Drive mode; multiple laps align reproducibly; unknown channels visibly remain unavailable; Windows capture and live latency are measured before v0.1.0; users can identify where time was gained/lost without guessing. See individual gates for quantitative targets.

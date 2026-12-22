# SPEC-005 — Native AC Evo integration (v0.1.0)
Status: overarching native contract for v0.1.0. Since 2026-12-22 it is delivered in three separately authorized parts: `SPEC-005A.md` (v0.0.4: native acquisition, decoder, raw replay, live dashboard; gates A-N01 to A-N06), SPEC-005B (v0.0.5: validated position, timing, maps, reference integration) and SPEC-005C (v0.1.0: Windows lifecycle, physical tablet, WLAN, gaming performance). The split removes nothing: every requirement and gate below (N01-N06) remains required before v0.1.0. Only SPEC-005A is authorized.

Verify installed game/build and official or otherwise provenance-documented shared-memory ABI. Read only; identify region namespaces, update counters, units, alignment, consistency, actual sample cadence; reject incompatible schemas safely. Test user-session vs service session 0 access with ordinary privileges. Prefer standalone/user autostart if service unnecessary; if service required implement least-privilege collector IPC with ACLs, bounded message validation and lifecycle. Explicit installer/uninstaller/firewall changes, no game modification. Capture all supported raw regions with timestamps, sequence and metadata, compress with checksums, preserve gaps. Replay raw fixtures through same decoder. Collect main menu, loading, pits, full timed laps, invalid lap, pause/resume, reset, game restart; setup change where available. Compare selected values to game UI or MoTeC export. Store recordings locally, never push private data.

Tablet: actual browser/OS/model and CSS viewport recorded; test landscape Drive, Engineer, reconnect, 30/60 Hz, Wi-Fi jitter. Measure sample-to-render latency with synchronized clocks or documented measurement method and uncertainty; target p95 <=100 ms on stable LAN, typical 20–60 ms aspirational. No guarantee. Bound stale data and reconnect after disconnect. Gaming PC benchmark: paired baseline vs recorder/server under same settings, repeated runs, frame time median/p95/p99, CPU/RSS, disk, sample gaps; target <=1% relative average FPS loss and no material p99 regression, define test noise and report inconclusive results rather than pass. Resource targets idle <=30 MiB, active <=100 MiB RSS initially aspirational; document tradeoffs if exceeded. Source capture 100–333 Hz if actual ABI supports it; record measured rates rather than assuming.

## Gates (all required before v0.1.0, except optional service)
- N01: real ABI report, channel inventory, cadence and sign/unit validation with cross-check; unsupported channels explicit.
- N02: raw capture/replay round trip with real fixtures; session transitions, invalid laps, reconnect, version mismatch tested.
- N03: real tablet display, measured latency and cadence; if target missed, fix or owner accepts documented deviation.
- N04: paired game performance evidence; no silent data loss; target deviation explicitly accepted by owner.
- N05: unattended user startup, shutdown, restart, config and LAN security verified. Service optional; if shipped, session/IPC/install/uninstall tested.
- N06: release binary, reproducible build instructions, checksums, license/dependency inventory, operating guide, final acceptance record. Owner approves release.

## Planned recordings for reference and dynamics validation (owner decision 6, SPEC-003B)

Added after SPEC-003B; a plan, not a gate. The SPEC-003A corpus is one
car family on one layout without independent timing or position, so these
recordings are planned for the rig sessions:

- **Closed circuits:** at least two circuits other than the Nordschleife
  Touristenfahrten layout (one short, one with long constant-radius arcs),
  several complete laps each, plus out/in laps and a session with a reset.
- **Vehicles:** at least three cars of different classes on the same
  circuit, so car identity, compatibility refusal and per-car references
  can be checked.
- **Controlled manoeuvres** (TELEMETRY-SEMANTICS §8): stationary, pit
  limiter, full steering lock both ways, known gear changes, sustained
  one-direction corners, kerb strike on one wheel, explicit ABS/TC state
  changes.
- **Independent references:** in-game lap timing and, where the native
  ABI provides it, world position, recorded in the same session as the
  MoTeC export, so that interval classes can become `verified` and
  alignment error can be measured against position (SPEC-003 R03
  consistency targets do not replace this).
- **Synchronized capture:** native raw recording (`simtel raw-record`)
  and the MoTeC export of the same runs, for unit/sign verification.

## Native positions and track map (from SPEC-003B CR-018, 2026-12-17)

The v0.0.3 track map (ADR-0010, `docs/TRACK-MAP.md`) works on synthetic
geometry and positions only and reports real MoTeC recordings as
unavailable. A native position provider may be enabled only after these
are investigated and validated on the owner's installed game version (the
field names are investigation targets from unofficial sources, not
compatibility guarantees):

- availability and semantics of `car_coordinates` and `npos`;
- player, opponent and focused-vehicle identification; active vehicle
  count;
- coordinate axes, orientation, units and scale; heading representation;
- native track and layout identity (Touristenfahrten vs closed-circuit
  Nordschleife, GP, combined);
- position update frequency, freshness and consistency between vehicles;
- respawns, teleportation, reverse driving, pit lane, paused sessions,
  replays;
- tourist-layout timing and geometry and closed-circuit layouts.

Automatic geometry learning (provider interface prepared in v0.0.3):
collect a valid trajectory on an unknown layout, keep partial geometry
while exploring, detect discontinuities, separate pit lane and other
sections where possible, simplify without materially distorting the
shape, record provenance (`learned`, never "verified centreline"), store
locally, reuse and refine with further valid trajectories, and version or
invalidate on layout identity or geometry changes. No bundled proprietary
track assets and no Internet dependency.

Also deferred here from SPEC-003B: physical tablet and Wi-Fi latency
validation of the map and pairing screen, Windows Service operation of the
local pairing rearm, and full native Windows resource validation (the
CR-015 CI stress is synthetic and short).

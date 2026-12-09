# SPEC-005 — Native AC Evo integration (v0.1.0)
Status: blocked until gaming PC available. Depends on prior gates.

Verify installed game/build and official or otherwise provenance-documented shared-memory ABI. Read only; identify region namespaces, update counters, units, alignment, consistency, actual sample cadence; reject incompatible schemas safely. Test user-session vs service session 0 access with ordinary privileges. Prefer standalone/user autostart if service unnecessary; if service required implement least-privilege collector IPC with ACLs, bounded message validation and lifecycle. Explicit installer/uninstaller/firewall changes, no game modification. Capture all supported raw regions with timestamps, sequence and metadata, compress with checksums, preserve gaps. Replay raw fixtures through same decoder. Collect main menu, loading, pits, full timed laps, invalid lap, pause/resume, reset, game restart; setup change where available. Compare selected values to game UI or MoTeC export. Store recordings locally, never push private data.

Tablet: actual browser/OS/model and CSS viewport recorded; test landscape Drive, Engineer, reconnect, 30/60 Hz, Wi-Fi jitter. Measure sample-to-render latency with synchronized clocks or documented measurement method and uncertainty; target p95 <=100 ms on stable LAN, typical 20–60 ms aspirational. No guarantee. Bound stale data and reconnect after disconnect. Gaming PC benchmark: paired baseline vs recorder/server under same settings, repeated runs, frame time median/p95/p99, CPU/RSS, disk, sample gaps; target <=1% relative average FPS loss and no material p99 regression, define test noise and report inconclusive results rather than pass. Resource targets idle <=30 MiB, active <=100 MiB RSS initially aspirational; document tradeoffs if exceeded. Source capture 100–333 Hz if actual ABI supports it; record measured rates rather than assuming.

## Gates (all required before v0.1.0, except optional service)
- N01: real ABI report, channel inventory, cadence and sign/unit validation with cross-check; unsupported channels explicit.
- N02: raw capture/replay round trip with real fixtures; session transitions, invalid laps, reconnect, version mismatch tested.
- N03: real tablet display, measured latency and cadence; if target missed, fix or owner accepts documented deviation.
- N04: paired game performance evidence; no silent data loss; target deviation explicitly accepted by owner.
- N05: unattended user startup, shutdown, restart, config and LAN security verified. Service optional; if shipped, session/IPC/install/uninstall tested.
- N06: release binary, reproducible build instructions, checksums, license/dependency inventory, operating guide, final acceptance record. Owner approves release.

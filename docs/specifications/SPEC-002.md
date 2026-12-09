# SPEC-002 — Server & Dashboard (v0.0.2)
Status: planned; depends on SPEC-001.

Implement embedded web server and replay-backed live dashboard. HTTP catalog, WS schema/control/samples, version negotiation, reconnect, bounded fanout and stale state per ARCHITECTURE. Configurable port and display rate 30/60 Hz; local bind by default, authenticated LAN opt-in. No dependency on game. Read-only browser by default; reference selection local to client. Local CLI controls replay. Serve assets without internet.

Drive view: gear, RPM, speed, pedals, session status, delta placeholder until SPEC-003; no fake data. Engineer view: synchronized speed/pedals/steer/G and wheel channels where available; last 10–20 s, pause/freeze, visible gap markers. Analysis shell: session/lap browser. Responsive CSS, no scrolling in Drive at logical 800x480 landscape, desktop 1920x1080 and 2560x1440 use available space, high-DPI canvas, touch targets >=44 CSS px where practical, no hover-only actions. Avoid persistent crosshair artifacts; reset on pointer leave. Configurable widget visibility, saved local layout, keyboard access and color-independent labels.

## Gates
- S01: embedded release binary works offline on Linux and Windows CI; API/protocol documented and tested.
- S02: 30/60 Hz replay stream, multiple clients, slow/disconnected client does not stall source; queue bounds tested. Report actual frame cadence, throughput and p95 end-to-end delay on test host; no claim about rig Wi-Fi.
- S03: Playwright screenshots/tests at 800x480, 1280x800, 1920x1080, 2560x1440 CSS viewports; no overflow/overlap in Drive, touch and pointer leave tested. Physical tablet acceptance deferred.
- S04: missing/stale channels, reconnect, schema changes, replay/paused labels correct; no invented values.
- S05: LAN auth/origin/host tests; no remote writes by default; offline assets verified.
- S06: 30 minute bounded replay soak, report browser memory, server CPU/RSS and dropped display frames; no unbounded growth. Target 60 FPS on capable browser, not guaranteed.

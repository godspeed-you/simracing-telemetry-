# Roadmap
Proposed scope; no dates promised. Linux-first. Revised 2026-12-22 (owner decision with SPEC-005A): the gaming PC is available again, so native acquisition (SPEC-005, split into 005A/005B/005C) now precedes dynamics and coaching (SPEC-004, to be split into 004A/004B). Each milestone and each release is authorized separately.

| Milestone | Outcome | Gate |
|---|---|---|
| v0.0.1 | Foundation, LD import, storage, replay; prepared native recorder if evidence supports it | SPEC-001 Linux + Windows CI; native gate explicitly deferred |
| v0.0.2 | Web server, responsive live replay dashboard | SPEC-002 browser + stream tests |
| v0.0.3 | Reference engine, offline comparison, four-digit PIN pairing, simulator-independent track map foundation (synthetic positions; real recordings unavailable) — released (pre-release) | SPEC-003 R01-R12 (R03 PARTIAL, EX-001) |
| v0.0.4 | Native AC EVO acquisition, versioned decoder, raw replay and live dashboard (core channels; no native map, lap times or setup advice) | SPEC-005A A-N01 to A-N06; owner-operated rig evidence required |
| v0.0.5 | Validated native position, timing, maps and reference integration | SPEC-005B (not yet specified or authorized) |
| v0.1.0 | Production-ready Windows lifecycle, physical tablet, WLAN and gaming-performance validation | SPEC-005C (not yet specified or authorized); SPEC-005 N01-N06 all passed |
| later | Driver analysis and coaching | SPEC-004A (from SPEC-004; after native validation) |
| later | Vehicle dynamics, balance and setup recommendations | SPEC-004B (from SPEC-004; after native validation) |
| v0.2+ | Setup A/B validation, longitudinal coaching, additional adapters | New specs after evidence |

Pre-releases may be tagged only with clear replay-only status and passed applicable gates. No v0.1.0 until real game and tablet tests pass. Windows CI compilation is not native AC Evo validation. No requirement to complete all milestones during absence. Start with SPEC-001 only. Project license: Apache-2.0 (owner decision at bootstrap, see `docs/RECONCILIATION.md`).

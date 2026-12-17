# Roadmap
Proposed scope; no dates promised. Linux-first, native rig verification deferred.

| Milestone | Outcome | Gate |
|---|---|---|
| v0.0.1 | Foundation, LD import, storage, replay; prepared native recorder if evidence supports it | SPEC-001 Linux + Windows CI; native gate explicitly deferred |
| v0.0.2 | Web server, responsive live replay dashboard | SPEC-002 browser + stream tests |
| v0.0.3 | Reference engine, offline comparison, four-digit PIN pairing, simulator-independent track map foundation (synthetic positions; real recordings unavailable) — candidate on `spec-003/reference-engine`, awaiting review | SPEC-003 R01-R12 |
| v0.0.4 | Dynamics and coaching indicators | SPEC-004 capability-aware analysis |
| v0.1.0 | Real ACE live integration at rig, native positions and learned track geometry for the map | SPEC-005 all native gates passed |
| v0.2+ | Setup A/B validation, longitudinal coaching, additional adapters | New specs after evidence |

Pre-releases may be tagged only with clear replay-only status and passed applicable gates. No v0.1.0 until real game and tablet tests pass. Windows CI compilation is not native AC Evo validation. No requirement to complete all milestones during absence. Start with SPEC-001 only. Project license: Apache-2.0 (owner decision at bootstrap, see `docs/RECONCILIATION.md`).

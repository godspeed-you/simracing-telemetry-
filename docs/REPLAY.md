# Replay engine (SPEC-001 req. 5)

Crate `telemetry-replay`. A replay runs on its own thread and yields
`SourceEvent`s through `ReplayHandle`, which implements the same
`TelemetrySource` contract as a live adapter.

## Ordering and clocks

* Samples of all channels are merged in `(t_ns, channel, sample index)` order.
  Equal timestamps are ordered by channel index.
* `RealClock` paces in wall time. `VirtualClock` jumps to each deadline
  without waiting, so a whole session replays in seconds with the same event
  sequence as a paced run.
* Speeds `0.01`..`1000` or unpaced. Batches are at most `batch_max` samples
  and paced batches are at least `min_wait` apart, which bounds the wakeup
  rate.

## Queues

| Queue | Bound | When full |
|---|---|---|
| Output (`queue_capacity`, CLI `--queue`, default 64 events) | events | the engine blocks; a slow consumer slows the replay, memory does not grow |
| Control (`control_capacity`, default 32 messages, valid 1..=65536) | messages | `ReplayController::try_send` returns `ControlError::Full(control)` |

## Control semantics

* **Explicit backpressure, no silent coalescing.** A full control queue
  rejects the new control and gives it back to the caller. The caller decides
  to retry (`send_timeout`), drop it or coalesce (e.g. keep only its latest
  seek). Rejections are counted in `ReplayStats::controls_rejected_full`.
* **FIFO.** Accepted controls are applied in the order they were accepted,
  between output events. Scripted controls (`--at`) are applied when the
  replay clock reaches their time, before controls from the queue.
* **Bounded pending work.** While the engine is blocked on a full output
  queue it takes no controls, so its own pending list never exceeds the
  control capacity plus the scripted controls that are due
  (`ReplayStats::pending_controls_peak`).
* **Cancel always works.** `ReplayController::cancel()` (also
  `try_send(Control::Cancel)`) sets an atomic flag and wakes the engine
  through a separate channel. It never blocks and never fails, even when both
  queues are full. Cancellation takes priority: queued controls are discarded
  and the stream ends with `Ended { reason: Cancelled }`.
* **No deadlock on shutdown.** `ReplayHandle::shutdown()` and `Drop` cancel,
  drain the output queue until the engine thread exits, and join it. A
  controller clone that outlives the handle gets `ControlError::Closed`.
* **Pause** blocks the engine on the control queue (no busy wait). Pause
  while paused and resume while running are no-ops. Seek while paused moves
  the position and emits `Seeked`; samples resume from there.

## Determinism

With `VirtualClock` the event sequence and `TraceHasher` hash depend only on
the session and the configuration, including scripted controls and injected
faults. A control sent through the controller takes effect where the engine
picks it up, which depends on thread timing. It is deterministic only while
the engine is waiting for controls, for example while paused. The tests use
exactly that (`tests/control_queue.rs`).

Tests: `crates/telemetry-replay/tests/replay.rs` (ordering, pacing, pause,
seek, loop, gaps, disconnect, cancel, backpressure, determinism) and
`tests/control_queue.rs` (100,000-message flood bounded by the capacity,
cancel with both queues full and while paused, shutdown and drop under
flood, `send_timeout` release, FIFO pause/seek/speed/resume across 5 runs
with an identical hash, capacity validation).

The bounded control queue did not change replay output. The real-data
virtual-clock trace hash before and after the change is identical (see
`docs/evidence/SPEC-001.md`).

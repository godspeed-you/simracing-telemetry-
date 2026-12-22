# SPEC-003A research code

**Research only.** Nothing in this directory is part of the product, is
built by the workspace, or is shipped in a release. The product must not
import it. SPEC-003B re-implements chosen algorithms in Rust with its own
tests (`docs/design/REFERENCE-ENGINE-PROPOSAL.md`).

Results and conclusions: `docs/research/` and `docs/evidence/SPEC-003A.md`.

## Layout

| Path | Purpose |
|---|---|
| `ld-dump/` | Rust tool (outside the workspace) that decodes the private LD/LDX files with `telemetry-motec` into a private dump (raw f32 channels + `meta.json`). Output must stay outside Git |
| `simref/` | Python research library: corpus access, distance, geometry, events, lap classification, overlap, alignment, metrics, synthetic model, evaluation, test fixtures |
| `experiments/` | one script per investigation; `run_all.py` runs them all |
| `tests/` | deterministic unit tests on synthetic data only (no private data needed) |
| `acevo/analyze.py` | SPEC-005A ABI research on native raw captures: internal consistency of a capture and comparison with the MoTeC export of the same run (pedal-event alignment). Reads the private CSV export of `simtel raw-decode --dump-fields` and a private `ld-dump`; prints JSON. Not covered by the CI tests (it needs private data); results are in `docs/evidence/SPEC-005A.md` as aggregates only |
| `requirements.txt` | pinned research dependencies |

## Dependencies

Python 3.12 with `numpy==2.4.6` (BSD-3-Clause) and `matplotlib==3.10.9`
(PSF-based Matplotlib licence, BSD-compatible; only for figures). No SciPy.
Both are permissive and are not runtime dependencies of the product.
Install them in a user site or virtual environment, never system-wide:

```
python3 -m pip install --user -r research/requirements.txt
```

Run Python from this repository without `-I` (isolated mode hides the user
site).

## Reproduce

Synthetic parts and tests (no private data):

```
cd research && python3 -m unittest discover -s tests -v
python3 research/experiments/run_all.py --synthetic-only
```

Real-data parts need the private dump:

```
CARGO_TARGET_DIR=target/research cargo build --release --offline -j 4 \
    --manifest-path research/ld-dump/Cargo.toml
target/research/release/ld-dump <extracted MoTeC directory> <private dump directory>
SIMREF_DUMP=<private dump directory> SIMREF_PRIVATE_OUT=<private output directory> \
    python3 research/experiments/run_all.py
```

`SIMREF_DUMP` defaults to `~/git/.simracing-inputs/spec003a/dump` and
`SIMREF_PRIVATE_OUT` to `~/git/.simracing-inputs/spec003a/out`. Both are
outside the repository.

## Privacy rules for this directory

- Real-data experiment output is written in two forms: detailed JSON and
  figures in the private output directory, and **aggregated** JSON in
  `docs/research/results/`. Committed output identifies recordings only by
  the SHA-256 prefix already published in `docs/data/MOTEC-INVENTORY.md`.
- Never commit the dump, file names, paths, header dates/times, driver or
  comment fields, raw samples, or real-data plots.
- Figures in `docs/research/figures/` are synthetic only.

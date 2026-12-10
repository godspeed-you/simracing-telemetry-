# Duplicates and overlapping recordings (SPEC-003A, Investigation B)

Status: research result, 2026-12-11. Not a product contract.
Reproduce: `research/experiments/a_b_corpus.py` (corpus) and
`research/tests/test_research.py` class `Overlap` (synthetic cases).
Code: `research/simref/overlap.py`. Originals are only read, never modified.

## 1. Classification model

Pairwise relations, strongest first. Every rule is exact and deterministic.

| Kind | Rule |
|---|---|
| `identical-file` | same SHA-256 of the LD bytes |
| `identical-data` | same channel set (name, unit, rate) and every channel bit-identical (raw f32 bits) and same length; file bytes differ (metadata) |
| `prefix` | same channel set; every channel of A is a bit-identical prefix of the same channel of B (A shorter). Typical for successive exports of one session |
| `partial-overlap` | a dynamic run of at least 10 s (600 SPEED samples) is bit-identical in both recordings at some offset. Candidates come from 64-bit hashes of 1 s SPEED windows; every candidate is **verified sample by sample** and extended in both directions |
| `distinct` | none of the above |

Guards against false positives:
- Windows whose SPEED range is below 0.5 m/s (standstill, constant speed)
  are not used as overlap evidence: unrelated sessions share them.
- Hash equality is only a candidate; a collision is rejected by the
  sample-by-sample comparison.
- `prefix` and `identical-data` compare all channels, not just SPEED.

Families are the connected components of all non-`distinct` relations
(union-find). Within a family the longest recording is the representative
for driving-time and lap statistics. Nothing is merged, hidden or deleted.

## 2. Corpus result (42 non-empty recordings)

| Relation | Pairs |
|---|---|
| distinct | 821 |
| prefix | 38 |
| identical-data | 2 |
| identical-file | 0 |
| partial-overlap (non-zero offset) | 0 |

Families with more than one member (SHA-256 prefixes as in the inventory):

| Family | Members (shortest → longest) | Relation |
|---|---|---|
| F1 | 748d… ⊂ 61898… ⊂ 4dfb… ⊂ 52c8… ⊂ 1b72… ⊂ 7408… ⊂ 6690… | prefix chain of 7 exports |
| F2 | 627c… ⊂ ba72… ⊂ f51b… ⊂ ecc5… ⊂ ab63… ⊂ 8f5e… | prefix chain of 6 exports |
| F3 | ca6c… ⊂ 6e57… | prefix |
| F4 | 48ab… ⊂ 80b6… | prefix |
| F5 | 11a8… ≡ 5ac4… | identical data, different file bytes |
| F6 | 6fef… ≡ d19e… | identical data, different file bytes |

21 recordings are singletons, so there are **27 unique-driving recordings**.
Total recorded duration 19,840.4 s; unique driving 9,979.9 s (50.3 %).
Counting every file would double the driving time and multiply laps.

The previous SPEC-002 rule (same car and same first lap boundaries →
"possible overlap") is a subset of `prefix`. It misses identical-data pairs
without markers and cannot tell prefix from partial overlap.

## 3. Reliable statistics

| Statistic | Reliable? | Condition |
|---|---|---|
| Unique driving time | yes, within this model | sum over family representatives |
| Number of sessions | yes, as "unique-driving recordings" | one per family |
| Laps | yes, per class (Investigation A) | count intervals of representatives only |
| Driving time per car/layout | yes | layout from folder (no file-internal layout identity) |
| Re-recorded driving that is not bit-identical | **no** | see false negatives |

## 4. False positives and false negatives (tested)

Synthetic tests in `research/tests/test_research.py`:

| Case | Expected | Test |
|---|---|---|
| same file twice | identical-file | `test_identical_file` |
| same samples, different header | identical-data | `test_identical_data_with_different_metadata` |
| successive export (truncation) | prefix, short ⊂ long | `test_prefix_successive_export` |
| identical first half, different continuation | partial-overlap at offset 0, **not** prefix | `test_identical_leading_samples_but_different_continuation_is_not_prefix` |
| 20 s of driving copied at another offset | partial-overlap, offset and length exact | `test_partial_overlap_at_offset` |
| 30 s shared standstill (false-positive guard) | distinct | `test_shared_standstill_is_not_overlap` |
| every window hash collides (false-positive guard) | distinct | `test_hash_collision_is_rejected_by_verification` |
| only 5 s shared (known false negative) | distinct, below the 10 s minimum | `test_known_false_negative_short_overlap` |
| same driving, values differ by 1 ulp (known false negative) | distinct, exact matching only | `test_known_false_negative_reencoded_values` |
| families | union of non-distinct relations | `test_families_union` |

Known false-negative classes by design: overlaps shorter than 10 s,
re-encoded or resampled copies (different float bits), copies with a
different channel set and no identical SPEED run, and the same lap driven
twice (that is not duplication). Known false-positive class: two genuinely
different recordings with a bit-identical dynamic SPEED run of 10 s or more.
That is implausible for real driving at 60 Hz float32 resolution but not
impossible for synthetic or replayed input; the owner override in SPEC-003B
covers it.

## 5. Recommendation for SPEC-003B

- Implement the five relation kinds with the same thresholds, as a versioned
  rule (`overlap-1`), stored per pair with the verified run length and offset.
- Keep an owner override per family (split, merge, choose representative).
- Statistics, PB candidates and reference lists use family representatives;
  every view says so.
- Cost: all 861 pairs of this corpus run in about 6 s in Python including
  I/O (`a_b_corpus.py`, think3); a Rust implementation should hash each
  recording once at import and compare hashes incrementally.

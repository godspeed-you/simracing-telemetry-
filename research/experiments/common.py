"""Shared paths for experiments. Real-data outputs go to a private directory
outside Git; committed outputs contain synthetic data or aggregated,
anonymised results only (recordings are named by the SHA-256 prefix already
published in docs/data/MOTEC-INVENTORY.md)."""

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
RESEARCH = os.path.dirname(HERE)
REPO = os.path.dirname(RESEARCH)
sys.path.insert(0, RESEARCH)

PRIVATE_OUT = os.environ.get("SIMREF_PRIVATE_OUT",
                             os.path.expanduser("~/git/.simracing-inputs/spec003a/out"))
PUBLIC_RESULTS = os.path.join(REPO, "docs", "research", "results")
PUBLIC_FIGURES = os.path.join(REPO, "docs", "research", "figures")


def write_json(path: str, obj) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        json.dump(obj, f, indent=1, sort_keys=True, default=float)
        f.write("\n")


def private(name: str) -> str:
    os.makedirs(PRIVATE_OUT, exist_ok=True)
    return os.path.join(PRIVATE_OUT, name)


def public(name: str) -> str:
    os.makedirs(PUBLIC_RESULTS, exist_ok=True)
    return os.path.join(PUBLIC_RESULTS, name)

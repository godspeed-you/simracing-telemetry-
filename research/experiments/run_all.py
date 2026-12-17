"""Run every SPEC-003A experiment in order (needs the private dump for the
real-data parts; pass --synthetic-only to skip them).

    python3 research/experiments/run_all.py [--synthetic-only]
"""

import subprocess
import sys
import time
import os

HERE = os.path.dirname(os.path.abspath(__file__))
SYNTH = ["d_align_synth.py"]
REAL = ["a_b_corpus.py", "d_align_real.py"]
MIXED = [("c_distance.py", "--no-real"), ("e_metrics.py", "--no-real"), ("g_performance.py", "--synthetic-only")]


def main():
    synthetic_only = "--synthetic-only" in sys.argv
    jobs = [[s] for s in SYNTH]
    if synthetic_only:
        jobs += [[s, flag] for s, flag in MIXED]
    else:
        jobs += [[s] for s in REAL] + [[s] for s, _ in MIXED] + [["f_semantics.py"]]
    for job in jobs:
        t0 = time.perf_counter()
        r = subprocess.run([sys.executable, os.path.join(HERE, job[0]), *job[1:]], cwd=HERE)
        print(f"== {' '.join(job)}: exit {r.returncode}, {time.perf_counter() - t0:.1f} s", flush=True)
        if r.returncode:
            sys.exit(r.returncode)


if __name__ == "__main__":
    main()

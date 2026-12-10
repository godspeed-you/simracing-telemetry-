#!/usr/bin/env python3
"""Copy e2e screenshots into the evidence folder (SPEC-002 CR-008).

    python3 scripts/curate-screenshots.py web/test-results/screens docs/evidence/screenshots/spec-002

Only `*_synthetic.png` files (synthetic fixtures) are taken; real-data
screenshots are written elsewhere by the private real-data spec and are never
read here. Names become `<state>_<W>x<H>_dpr<N>.png` (the browser suffix is
dropped; all curated shots are Chromium). Every PNG is re-encoded losslessly
(Pillow, `optimize=True`, maximum zlib level): pixels are compared after the
write and the script fails if any differ. Existing PNGs in the destination
are replaced, so the folder always matches one test run.
"""

import pathlib
import re
import sys

from PIL import Image, ImageChops

NAME = re.compile(r"^(?P<state>.+)_(?P<w>\d+)x(?P<h>\d+)_dpr(?P<dpr>\d+)_chromium_synthetic\.png$")


def main() -> int:
    src, dst = (pathlib.Path(a) for a in sys.argv[1:3])
    dst.mkdir(parents=True, exist_ok=True)
    picked = []
    for p in sorted(src.glob("*.png")):
        m = NAME.match(p.name)
        if m:
            picked.append((p, f"{m['state']}_{m['w']}x{m['h']}_dpr{m['dpr']}.png"))
    if not picked:
        print("no synthetic Chromium screenshots found", file=sys.stderr)
        return 1
    for old in dst.glob("*.png"):
        old.unlink()
    before = after = 0
    for p, name in picked:
        out = dst / name
        with Image.open(p) as im:
            im.load()
            # Drop ancillary chunks (text, time); keep the pixels exactly.
            clean = Image.frombytes(im.mode, im.size, im.tobytes())
            clean.save(out, optimize=True, compress_level=9)
        with Image.open(p) as a, Image.open(out) as b:
            if a.size != b.size or ImageChops.difference(a.convert("RGBA"), b.convert("RGBA")).getbbox():
                print(f"pixel mismatch after re-encoding {name}", file=sys.stderr)
                return 1
        before += p.stat().st_size
        after += out.stat().st_size
    print(f"{len(picked)} screenshots, {before / 1e6:.2f} MB -> {after / 1e6:.2f} MB (lossless)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

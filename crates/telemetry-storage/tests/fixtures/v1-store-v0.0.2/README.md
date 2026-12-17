# Catalog v1 fixture (synthetic)

A real catalog-version-1 store written by the **released v0.0.2 binary**
(`simtel-v0.0.2-x86_64-unknown-linux-gnu`, `simtel` SHA-256
`b99127d4e7585dacded4ed61e33591ea63447c33ebd50be0a6857989531ab7f4`) from
the deterministic SYNTHETIC fixture only:

```sh
simtel synth-ld --out in/synthetic.ld
simtel import in/synthetic.ld --store v1store --layout "Synthetic Loop" --simulator synthetic
# WAL checkpointed by closing; -wal/-shm files are not part of the fixture
```

| File | SHA-256 |
|---|---|
| `catalog.sqlite` | `f1ad94f4fdee2c7c6298b339ea0155d0705b671dd342c8d18a76fff2fece0a71` |
| `sessions/s-7a91e36555856997.stdata` | `e5a129929dfc91f56c5357528c6a81fa6b6610384a6f90793896f7f01a54e899` |

Contents: one session `s-7a91e36555856997` (Synthetic Car / Synthetic
Venue, 12 s, 25 channels, 3 uncertain LDX laps), source file names
`synthetic.ld`/`synthetic.ldx`, user-asserted layout `Synthetic Loop` and
simulator `synthetic`. No recording, path, user name or host data
(audited with `/usr/bin/grep -a`). Tests copy the directory to a
temporary store and never modify it in place.

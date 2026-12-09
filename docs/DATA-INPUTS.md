# Input data handoff

> Update 2026-12-09: the archive was found at an owner-supplied external path on think3 and inventoried. See `docs/data/MOTEC-INVENTORY.md` for the verified contents. The text below is the original pre-inventory note.

Archive inspected via libarchive directory listing on 2026-12-09; actual telemetry channels were not decoded. Contains `.ld` and `.ldx` under car/layout folders. Examples: BMW M4 GT3 Evo / NurburgringTouristenfahrten, Ferrari 296 GT3, Dallara EXP, Ferrari 488 Challenge Evo, Daytona SP3, SF25, Porsche 992 GT3 R Rennsport. Some BMW LD files are only 21,008 bytes; do not assume they contain valid laps. December 5 BMW files include larger recordings (e.g. 7,720,528 and 9,985,856 bytes). Use inventory to select nonempty data. The separate `ACEVO_261208-104604_T_spectator_Nurburgring.rpy` is a game replay, not an LD telemetry source; exclude until format/support investigated separately.

Copy `MoTec.7z` (~208 MiB as shown by ls -lh) to `data/input/` on think3 or pass its external path. No data included in spec ZIP. For example `mkdir -p data/input` then transfer using your normal SCP/rsync path. Agent must report if absent and keep actual-import acceptance open. Do not commit raw recordings or metadata with personal information. `.gitignore` is a starting point, not a substitute for checking staged contents.

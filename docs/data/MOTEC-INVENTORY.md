# MoTeC archive inventory (owner data, SPEC-001 req. 1 / F02)

Generated with `simtel inventory` (release build, in-process 7z reader,
nothing extracted). Raw data stays outside Git. Recordings are identified by
SHA-256 prefix only: their file names embed session dates and times, which are
personal activity metadata.

## Archive

| Property | Value |
|---|---|
| Archive | `MoTec.7z`, 217,437,272 bytes |
| SHA-256 | `c9cdbe3c3b7e2b90caa016877a4830009bfca8a22cd5f646c0aef01888fa56b1` |
| Entries | 124: 16 directories, 66 `.ld`, 42 `.ldx`; 0 rejected (no traversal, links or oversize) |
| Declared uncompressed size | 618,034,588 bytes |
| Location on think3 | owner-supplied external path (not in the repository) |
| Inventory run | 22.1 s wall, 529 MiB peak RSS (2 threads) |
| Not present | no `.rpy` and no nested archives in this archive |

## Recordings

| Car | Layout (from folder) | LD files | non-empty | with LDX | total duration | laps (all uncertain) |
|---|---|---|---|---|---|---|
| BMW M4 GT3 Evo | NurburgringTouristenfahrten | 50 | 38 | 38 | 19,550.4 s | 65 |
| Dallara EXP | NurburgringGp Strecke | 1 | 0 | 0 | 0 | 0 |
| Ferrari 296 GT3 | NurburgringTouristenfahrten | 8 | 3 | 3 | 171.9 s | 0 |
| Ferrari 488 Challenge Evo | NurburgringGp Strecke | 1 | 0 | 0 | 0 | 0 |
| Ferrari 488 Challenge Evo | NurburgringTouristenfahrten | 1 | 0 | 0 | 0 | 0 |
| Ferrari Daytona SP3 | NurburgringGp Strecke | 1 | 0 | 0 | 0 | 0 |
| Ferrari SF25 | NurburgringGp Strecke | 2 | 0 | 0 | 0 | 0 |
| Porsche 992 GT3 R Rennsport | NurburgringTouristenfahrten | 2 | 1 | 1 | 118.0 s | 0 |

## Findings

* **Empty recordings.** 24 of 66 LD files (20,512 to 21,752 bytes) contain
  channel headers but **no samples**. They import as empty sessions with an
  explicit note, and the inventory reports them as `empty`.
* **Header fields.** Every file reports device `ADL v420` with the same serial,
  and `venue` and `event` are the literal string `empty`. The car is in the
  vehicle field. The track and layout exist only in the folder name; the
  importer does not infer them (`layout unknown`). The driver and comment
  fields are empty.
* **Simulator.** The files do not identify the simulator. It is recorded as
  unknown unless the owner overrides it at import.
* **Channel sets differ per car.** There are 66, 74, 78 (54 files) and 84
  channels; 89 distinct names overall. Sampling rates are 20, 60, 100 and
  200 Hz. Every channel is f32 with identity conversion. No unsupported
  datatypes.
* **Unknown units.** After unit table `units-2`, these units stay unknown on
  purpose and are kept as source values: `..` (ABS, TC, DRS, LAP_BEACON,
  ERS_CHARGING, ERS_MAX_CHARGE, ERS_MAX_DEPLOY, WHEEL_SR_*) and `no` (GEAR).
  Pressure in `psi` carries the gauge-vs-absolute caveat.
* **LDX.** 42 sidecars, all parsed. Fifteen contain beacon markers with `Time`,
  and laps were derived from them. The time unit was inferred as µs by the
  range check (unverified). The other 27 have no timed markers, so no laps.
  Marker times have 6 significant digits (see `docs/formats/MOTEC-LD.md`).
* **Lap plausibility.** Derived "laps" range from about 43 s to 530 s on the
  Touristenfahrten layout, so not every beacon interval is a full lap. All laps
  are `Uncertain` and none is a PB candidate. Per TELEMETRY.md, Touristenfahrten
  is treated as point-to-point until verified.
* **Successive snapshots.** Several BMW recordings share identical leading lap
  sequences with growing durations. They look like successive exports of the
  same session, but this is unverified. Analysis must not double count them.
* **Positional data.** None. No GPS, distance or track-position channel was
  found (see the channel list), so distance-based alignment needs another
  approach in SPEC-003, such as integrating `SPEED`. Any such approach must be
  validated.
* **In-data lap timing.** Every file has a `LAP_BEACON` channel (100 Hz, unit
  `..`). Its semantics are unverified and it is **not** used for lap
  derivation yet. It is a candidate for cross-checking the LDX markers.

## Representative fixture (F02, F06)

Longest BMW recording: SHA-256
`8f5e94f2564d4b489c1b029fcec825ed2a852bd4bee238122cd3c28a718a474f`,
75,977,148 bytes, 2,293.36 s, 78 channels, 18,989,035 samples, 8 uncertain laps,
LDX parsed. Session id `s-8f5e94f2564d4b48`.

## Channel union

| Channel | Unit(s) | Rate(s) Hz | Recordings |
|---|---|---|---|
| `ABS` | `..` | 20 | 66 |
| `AERO_BALANCE` | `%` | 60 | 66 |
| `AERO_HEIGHT0` | `mm` | 60 | 63 |
| `AERO_HEIGHT1` | `mm` | 60 | 63 |
| `AERO_HEIGHT2` | `mm` | 60 | 63 |
| `AERO_HEIGHT3` | `mm` | 60 | 63 |
| `AIR_TEMP` | `C` | 20 | 66 |
| `BRAKE` | `%` | 60 | 66 |
| `BRAKE_TEMP_LF` | `C` | 20 | 66 |
| `BRAKE_TEMP_LR` | `C` | 20 | 66 |
| `BRAKE_TEMP_RF` | `C` | 20 | 66 |
| `BRAKE_TEMP_RR` | `C` | 20 | 66 |
| `BRAKE_TORQUE_LF` | `Nm` | 60 | 66 |
| `BRAKE_TORQUE_LR` | `Nm` | 60 | 66 |
| `BRAKE_TORQUE_RF` | `Nm` | 60 | 66 |
| `BRAKE_TORQUE_RR` | `Nm` | 60 | 66 |
| `BUMPSTOPDN_TRAVEL_LF` | `mm` | 200 | 57 |
| `BUMPSTOPDN_TRAVEL_LR` | `mm` | 200 | 57 |
| `BUMPSTOPDN_TRAVEL_RF` | `mm` | 200 | 57 |
| `BUMPSTOPDN_TRAVEL_RR` | `mm` | 200 | 57 |
| `BUMPSTOPUP_TRAVEL_LF` | `mm` | 100, 200 | 66 |
| `BUMPSTOPUP_TRAVEL_LR` | `mm` | 100, 200 | 66 |
| `BUMPSTOPUP_TRAVEL_RF` | `mm` | 100, 200 | 66 |
| `BUMPSTOPUP_TRAVEL_RR` | `mm` | 100, 200 | 66 |
| `CLUTCH` | `%` | 60 | 66 |
| `C_SURF_TEMP_LF` | `C` | 60, 100 | 66 |
| `C_SURF_TEMP_LR` | `C` | 60, 100 | 66 |
| `C_SURF_TEMP_RF` | `C` | 60, 100 | 66 |
| `C_SURF_TEMP_RR` | `C` | 60, 100 | 66 |
| `DRS` | `..` | 20 | 2 |
| `ERS_CHARGE` | `%` | 20 | 2 |
| `ERS_CHARGING` | `..` | 60 | 2 |
| `ERS_CURRENT_CHARGE` | `kJ` | 60 | 2 |
| `ERS_INPUT` | `%` | 60 | 2 |
| `ERS_MAX_CHARGE` | `..` | 20 | 2 |
| `ERS_MAX_DEPLOY` | `..` | 20 | 2 |
| `ERS_POWER` | `W` | 60 | 2 |
| `FUEL` | `L` | 20 | 66 |
| `GEAR` | `no` | 20 | 66 |
| `G_LAT` | `m/s2` | 20 | 66 |
| `G_LON` | `m/s2` | 20 | 66 |
| `LAP_BEACON` | `..` | 100 | 66 |
| `LSD_LOCKING_TORQUE` | `N` | 60 | 9 |
| `LSD_PRELOAD` | `N` | 60 | 57 |
| `L_SURF_TEMP_LF` | `C` | 60, 100 | 66 |
| `L_SURF_TEMP_LR` | `C` | 60, 100 | 66 |
| `L_SURF_TEMP_RF` | `C` | 60, 100 | 66 |
| `L_SURF_TEMP_RR` | `C` | 60, 100 | 66 |
| `MGUH_POWER` | `W` | 60 | 2 |
| `MGUK_POWER` | `W` | 60 | 2 |
| `ROAD_TEMP` | `C` | 20 | 66 |
| `ROTY` | `rad/s` | 20 | 66 |
| `RPMS` | `1/min` | 60 | 66 |
| `R_SURF_TEMP_LF` | `C` | 60, 100 | 66 |
| `R_SURF_TEMP_LR` | `C` | 60, 100 | 66 |
| `R_SURF_TEMP_RF` | `C` | 60, 100 | 66 |
| `R_SURF_TEMP_RR` | `C` | 60, 100 | 66 |
| `SPEED` | `m/s` | 60 | 66 |
| `STEERANGLE` | `deg` | 60 | 66 |
| `SUS_TRAVEL_LF` | `mm` | 200 | 66 |
| `SUS_TRAVEL_LR` | `mm` | 200 | 66 |
| `SUS_TRAVEL_RF` | `mm` | 200 | 66 |
| `SUS_TRAVEL_RR` | `mm` | 200 | 66 |
| `TC` | `..` | 20 | 66 |
| `THROTTLE` | `%` | 60 | 66 |
| `TYRE_PRESS_LF` | `psi` | 20 | 66 |
| `TYRE_PRESS_LR` | `psi` | 20 | 66 |
| `TYRE_PRESS_RF` | `psi` | 20 | 66 |
| `TYRE_PRESS_RR` | `psi` | 20 | 66 |
| `TYRE_TAIR_LF` | `C` | 20 | 66 |
| `TYRE_TAIR_LR` | `C` | 20 | 66 |
| `TYRE_TAIR_RF` | `C` | 20 | 66 |
| `TYRE_TAIR_RR` | `C` | 20 | 66 |
| `WHEEL_ANG_SPEED_LF` | `rad/s` | 200 | 57 |
| `WHEEL_ANG_SPEED_LR` | `rad/s` | 200 | 57 |
| `WHEEL_ANG_SPEED_RF` | `rad/s` | 200 | 57 |
| `WHEEL_ANG_SPEED_RR` | `rad/s` | 200 | 57 |
| `WHEEL_GROUND_SPEED_LF` | `m/s` | 200 | 57 |
| `WHEEL_GROUND_SPEED_LR` | `m/s` | 200 | 57 |
| `WHEEL_GROUND_SPEED_RF` | `m/s` | 200 | 57 |
| `WHEEL_GROUND_SPEED_RR` | `m/s` | 200 | 57 |
| `WHEEL_SPEED_LF` | `m/s` | 100, 200 | 66 |
| `WHEEL_SPEED_LR` | `m/s` | 100, 200 | 66 |
| `WHEEL_SPEED_RF` | `m/s` | 100, 200 | 66 |
| `WHEEL_SPEED_RR` | `m/s` | 100, 200 | 66 |
| `WHEEL_SR_LF` | `..` | 100, 200 | 66 |
| `WHEEL_SR_LR` | `..` | 100, 200 | 66 |
| `WHEEL_SR_RF` | `..` | 100, 200 | 66 |
| `WHEEL_SR_RR` | `..` | 100, 200 | 66 |

## Per-recording summary

| sha256 (prefix) | Car | Layout (path) | Size B | Status | Duration s | Ch | LDX | Laps (all uncertain) |
|---|---|---|---|---|---|---|---|---|
| `8f5e94f2564d4b48` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 75977148 | ok | 2293.36 | 78 | parsed | 8 |
| `6690a7b58720a0f3` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 59855012 | ok | 1806.58 | 78 | parsed | 8 |
| `7408367128dd6235` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 56418132 | ok | 1702.81 | 78 | parsed | 7 |
| `ab638dd66b8babf6` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 50640072 | ok | 1528.35 | 78 | parsed | 6 |
| `1b72ec5e4dbbaff4` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 42150100 | ok | 1272.01 | 78 | parsed | 6 |
| `52c87631e28945d4` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 39489184 | ok | 1191.67 | 78 | parsed | 5 |
| `4dfb62d98a9f75fc` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 36363160 | ok | 1097.29 | 78 | parsed | 4 |
| `ecc5bb3e1d8db8b2` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 27087124 | ok | 817.21 | 78 | parsed | 4 |
| `f51b47d214ca54c4` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 24157484 | ok | 728.75 | 78 | parsed | 3 |
| `90f5c3a2a2642c9e` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21600684 | ok | 651.55 | 78 | parsed | 0 |
| `6e572d0a5b67d2f1` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 9985856 | ok | 593.24 | 66 | parsed | 3 |
| `61898ad6e9b197b4` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 19581092 | ok | 590.58 | 78 | parsed | 3 |
| `1a37c1025ddf64e0` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 7808924 | ok | 463.65 | 66 | parsed | 2 |
| `ca6c2daf22dbf75b` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 7720528 | ok | 458.39 | 66 | parsed | 2 |
| `68392a1abfac3716` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 15201284 | ok | 458.33 | 78 | parsed | 0 |
| `35cb63cf6f93a6d7` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 14818296 | ok | 446.77 | 78 | parsed | 0 |
| `9042784e474325c2` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 7382188 | ok | 438.25 | 66 | parsed | 0 |
| `ac0468911771ad30` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 10220764 | ok | 307.96 | 78 | parsed | 0 |
| `18fe9b150b3fb3c0` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 8595160 | ok | 258.88 | 78 | parsed | 0 |
| `f9c5eefc0d523142` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 8412824 | ok | 253.37 | 78 | parsed | 0 |
| `9ff8c88cc7f74d4d` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 8336124 | ok | 251.06 | 78 | parsed | 0 |
| `80b6838573d21c66` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 3502440 | ok | 207.31 | 66 | parsed | 2 |
| `ba72fdd433eca201` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 6602228 | ok | 198.71 | 78 | parsed | 2 |
| `0487d61991bbefd7` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 6147168 | ok | 184.97 | 78 | parsed | 0 |
| `ea5277c919c19bce` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 5863376 | ok | 176.40 | 78 | parsed | 0 |
| `1417f34a8aad940e` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 5603384 | ok | 168.54 | 78 | parsed | 0 |
| `1ed724c356a3e57a` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 2816984 | ok | 166.50 | 66 | parsed | 0 |
| `d30493ab9c08f43b` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 4652528 | ok | 139.84 | 78 | parsed | 0 |
| `49ea5fec6c6d4718` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 3587444 | ok | 107.68 | 78 | parsed | 0 |
| `7427e8dcc2341f60` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 2998156 | ok | 89.89 | 78 | parsed | 0 |
| `20f9b5f03b1af3a9` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 1507636 | ok | 88.58 | 66 | parsed | 0 |
| `11a84298e10a4151` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 2796124 | ok | 83.78 | 78 | parsed | 0 |
| `5ac406da39b36539` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 2796124 | ok | 83.78 | 78 | parsed | 0 |
| `a93d7bcb6be863e9` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 2525496 | ok | 75.61 | 78 | parsed | 0 |
| `627c1cebb0302c52` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 2075404 | ok | 62.02 | 78 | parsed | 0 |
| `f54e75b3921c5c82` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 862964 | ok | 50.20 | 66 | parsed | 0 |
| `748d68fb7692a9a5` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 1443624 | ok | 42.95 | 78 | parsed | 0 |
| `48ab486512eabedb` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 247372 | ok | 13.56 | 66 | parsed | 0 |
| `02aed4af05c52aaf` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `138c7aa0ba2677db` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `16ad9b559314dc07` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `464422fc1ce70659` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `482a83c7fa765fe5` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `8a8b5f7513aeb668` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `983a587711e139de` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `a062e560a91af22b` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `a0ed59483d69ffde` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `b047f518397f773b` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `bf1646b7ad1ed098` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `cb7901d26308c10b` | BMW M4 GT3 Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `0c6c790dc6827ce0` | Dallara EXP | NurburgringGp Strecke | 21008 | empty | 0.00 | 78 | none | 0 |
| `6fef427364438428` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 2419788 | ok | 72.42 | 78 | parsed | 0 |
| `d19ead3df0e2a3f4` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 2419788 | ok | 72.42 | 78 | parsed | 0 |
| `d699ab658886f5a8` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 917520 | ok | 27.07 | 78 | parsed | 0 |
| `14229d7a3a6b45ae` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `40ad7cbf9973eb38` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `9e81f60ef45ab55c` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `b188b16d136e2b5e` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `f7428288a4e82b6a` | Ferrari 296 GT3 | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `37957d09e489bd8b` | Ferrari 488 Challenge Evo | NurburgringGp Strecke | 21008 | empty | 0.00 | 78 | none | 0 |
| `6af5ceab6957c09c` | Ferrari 488 Challenge Evo | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |
| `63fa9b11cb305405` | Ferrari Daytona SP3 | NurburgringGp Strecke | 20512 | empty | 0.00 | 74 | none | 0 |
| `641e18a4ca02a5ff` | Ferrari SF25 | NurburgringGp Strecke | 21752 | empty | 0.00 | 84 | none | 0 |
| `db0025e12d4d2ee2` | Ferrari SF25 | NurburgringGp Strecke | 21752 | empty | 0.00 | 84 | none | 0 |
| `f6f386421c0c053a` | Porsche 992 GT3 R Rennsport | NurburgringTouristenfahrten | 3929280 | ok | 118.00 | 78 | parsed | 0 |
| `f4353483c580cc3e` | Porsche 992 GT3 R Rennsport | NurburgringTouristenfahrten | 21008 | empty | 0.00 | 78 | none | 0 |

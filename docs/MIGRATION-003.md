# Migrating a v0.0.2 store to v0.0.3 (catalog version 2)

v0.0.3 adds catalog tables for recording relations, layout identity,
references, the shared comparison selection and a derived cache
(`docs/STORAGE.md`, ADR-0005). Raw telemetry is not rewritten.

## What happens without migrating

* `simtel serve`, `list`, `inspect`, `verify`, `export` and `replay` keep
  working on a v0.0.2 store (read-only compatibility mode). The dashboard
  shows "store_not_migrated" where reference features would appear.
* Every writing command (`import`, `analyze`, `reference …`) refuses with
  "store catalog version 1 must be migrated … run `simtel migrate`".

## Migrate

```sh
# stop every simtel process that uses the store (serve, import, ...)
simtel migrate --backup /path/to/backups      # one transaction, idempotent
simtel analyze                                 # index relations and interval facts
simtel intervals                               # review classes and reasons
```

* `--backup DIR` writes `catalog-v1-<unix time>.sqlite` (a consistent copy
  of the v1 catalog) before anything changes. Keep it until you are sure
  you will stay on v0.0.3.
* Layouts you asserted at import (`--layout`) become `import-flag`
  evidence. Sessions imported without `--layout` have no layout identity
  until you re-import from `<car>/<layout>/file.ld` folders with
  `--layout-from-folder` (identical files are recognised; only the folder
  names are added as evidence) or assign one with
  `simtel layout assign SESSION SLUG`. Without a layout no interval is
  `consistent` and no reference can be created (fail closed).
* Migration is safe to re-run (`already current`). If it is interrupted
  (crash, power loss, disk full) the store stays at version 1; run it
  again.

## Roll back to v0.0.2

There is no downgrade command. The v0.0.2 binary refuses a version-2
store and does not modify it. To go back:

1. Stop every simtel process.
2. Copy the backup over `catalog.sqlite` in the store directory and
   delete `catalog.sqlite-wal`, `catalog.sqlite-shm` and the `derived/`
   directory if present.
3. Sessions imported after the migration are not in the old catalog;
   their data files are removed by v0.0.2's recovery as orphans the next
   time a writer opens the store, so re-import them with v0.0.2 if needed.

References, layout assignments, family overrides and the selection made
with v0.0.3 are not representable in v0.0.2 and are lost by a rollback.

# Releasing

A GitHub release is created automatically when a version tag is pushed
(`.github/workflows/release.yml`). Nothing is published by any other
workflow. Pushing a tag is the owner's release decision.

## Before tagging

1. The milestone is accepted by the owner, and the release branch is merged
   into `main` without rewriting history. CI on `main` is green.
2. `version` in the workspace `Cargo.toml` is the version being released
   (e.g. `0.0.2`).
3. `docs/releases/v<version>.md` exists.
   - Its first line is `# <release title>`; it becomes the release title.
   - The draft banner is removed ("Draft for owner acceptance …",
     "has not been tagged or released"). The workflow refuses notes that
     still carry it.
4. The release notes and STATE/HISTORY describe the release accurately.

## Tag and push

```sh
git switch main && git pull --ff-only
git tag -a v0.0.2 -m "v0.0.2"
git push origin v0.0.2
```

## What the workflow does

| Job | Permissions | Purpose |
|---|---|---|
| `check` | read | The tag equals `v` + the `Cargo.toml` version; the tagged commit is on `main`; the notes exist and have no draft banner. Versions `0.x` and versions with a suffix (`-rc.1`) are marked as pre-releases. |
| `ci` | read | The complete `ci.yml` (fmt, clippy, tests on Linux and Windows, rustdoc, cargo-deny, web checks, e2e) and the packaging jobs: clean native release builds with the dashboard embedded, `scripts/smoke-release.sh` on the exact binary, third-party notices, archives. |
| `assemble` | read | Checks the downloaded archives against the hashes recorded by the packaging jobs and writes `SHA256SUMS`. |
| `publish` | **contents: write** | Fails if the release already exists, so nothing is overwritten. Creates the release from the tag with the notes file, the two archives and `SHA256SUMS`. Then downloads the published assets again and checks `SHA256SUMS`. |

Assets: `simtel-v<version>-x86_64-unknown-linux-gnu.tar.gz`,
`simtel-v<version>-x86_64-pc-windows-msvc.zip`, `SHA256SUMS`. Each archive
contains the binary, `LICENSE`, `README.md`, `RELEASE-NOTES.md` and
`THIRD-PARTY-LICENSES.txt`.

## Dry run

A push to a `spec-*/**` branch that changes `release.yml` runs `check`, `ci`
and `assemble` and skips `publish`. The `check` job prints what would be
released, including whether the notes still carry the draft banner.

## If something fails

- **`check` fails:** nothing was built or published. Fix the cause on
  `main`, delete the tag (`git push --delete origin vX.Y.Z`,
  `git tag -d vX.Y.Z`) and tag again.
- **`ci` or `assemble` fails:** nothing was published. You can re-run failed
  jobs; if a code change is needed, re-tag as above.
- **`publish` fails after creating the release:** the release exists. Inspect
  it on GitHub. A re-run refuses to modify it, so delete the release
  deliberately first if it must be recreated.

v0.0.1 was published by hand before this workflow existed. Its assets were
built by the same `ci.yml` packaging jobs.

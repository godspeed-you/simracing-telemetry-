# ADR-0009: Four-digit PIN pairing (CR-017)

Status: accepted for the SPEC-003B final phase, 2026-12-17. Amends
ADR-0004 §4 (pairing). Session tokens, cookies, CSRF, roles, Host/Origin
checks and TLS of ADR-0004 are unchanged.

## Context

The v0.0.2 pairing codes have 128 bits (26 base32 characters). The owner
finds them cumbersome for the primary deployment: one gaming PC serving a
tablet on a trusted private home network. A four-digit PIN has only
10,000 values, so its security must come from a strictly bounded online
workflow, not from entropy. The PIN only creates a session; every request
after pairing still carries the 256-bit session token.

## Threat model

* In scope: a device on the same network guessing PINs online (one or many
  devices, changing IP addresses, restarting browsers, concurrent
  requests), replay of an observed PIN after use, a viewer trying operator
  routes, cross-site requests from a browser on the network.
* Assumed: the network is private and its members are not hostile by
  default, but a private address does **not** prove trust. Plain HTTP does
  **not** protect the PIN, the session cookie or telemetry against a
  passive observer; TLS (`--tls-cert/--tls-key`) or a trusted network is
  required for that.
* Out of scope: an attacker with local access to the server's user
  account (they can read the admin file and the store anyway).

## Decisions

### 1. Modes and binding policy

* `--pairing pin` (default) or `--pairing code` (the v0.0.2 128-bit codes).
* PIN mode is the default for loopback and explicit private-LAN binds.
  Binds that need `--allow-non-private-bind` or `--allow-wildcard-bind`
  require `--pairing code`; an explicit `--pairing pin` there is a
  configuration error, and the default for those binds is `code`.
* Who must pair is unchanged: in LAN mode every browser (viewer PIN); with
  `--browser-control` the operator (operator PIN), also on loopback.
  Loopback viewers stay anonymous.

### 2. PINs

* Two PINs per pairing window, generated from the OS CSPRNG by rejection
  sampling (uniform over `0000`-`9999`, leading zeroes kept), viewer and
  operator always distinct; no default or fixed PIN exists.
* The entered PIN selects the role; the client never chooses it. Both PINs
  are compared in constant time without early exit; a rejected PIN never
  reveals which role it was compared against.
* **Single use:** a PIN creates exactly one session and is then consumed.
  Check, consumption and failure accounting happen in one critical section
  (one mutex), so concurrent requests cannot consume a PIN twice.
* **Window:** pairing opens for 5 minutes (`--pairing-window`, 1-30 min)
  at startup and at every rearm. Expired, consumed and replaced PINs are
  invalid.

### 3. Failed attempts

* Per client (IP address): at most 3 failed attempts per window; further
  attempts from that address are refused without being evaluated.
* Global, shared by all clients and both roles: after **5 failed attempts
  in the window, pairing locks** until a local rearm. The counter lives in
  server memory and is keyed to the window, not to a client, so new
  addresses or browsers cannot reset it. Nothing reopens pairing
  automatically.
* Probability that an online attacker pairs during one window: at most
  5 guesses against 2 valid PINs, ≤ 5 · 2 / 10,000 = 0.1 %; each rearm
  starts a new window with new PINs.
* Trade-off (reverses ADR-0004 §4, "a correct code always pairs"): anyone
  on the network can lock pairing with five wrong guesses. The owner then
  rearms locally. Existing sessions are never affected by expiry, lockout
  or rearm. High-entropy mode keeps the v0.0.2 behaviour (correct code
  always pairs; wrong guesses throttled).

### 4. Rearming (local only)

* Interactive: typing `pair` (or `p`) and Enter in the `simtel serve`
  terminal prints a new pair of PINs.
* Local command: `simtel pairing rearm --store DIR` (and `pairing status`).
  The server binds a separate admin listener to `127.0.0.1:0` (never the
  main bind address) and writes `DIR/serve-admin.json` (that address and
  a 256-bit admin token; removed at shutdown). The command reads the file
  and sends the token to `/local/pairing/rearm` on that listener with the
  header `X-Simtel-Admin`. The listener accepts a request only if `Host`
  equals its own `127.0.0.1:port` (amendment 1), the token matches
  (constant-time comparison of SHA-256 hashes) and neither an `Origin` nor
  a `Cookie` header is present (no browser can call it; a session cookie
  never substitutes for the token). There is no unauthenticated rearm route
  and no rearm route on the main listener. The same mechanism serves a
  future background process or Windows Service.
* Rearming creates new PINs, resets the window and both failure counters
  and invalidates the previous PINs.

### 5. What is never stored or logged

PINs are not put in URLs, browser storage, telemetry, diagnostics or
logs; the server keeps only their SHA-256 and prints them once on its
terminal (and to the local rearm command). The `--json` startup event
contains them only because it is the owner's terminal output; it must not
be redirected to shared logs (documented).

### 6. Pairing screen

A dedicated screen with four digit positions, an on-screen keypad and
physical keyboard input, backspace, automatic submission at the fourth
digit and distinct messages for wrong PIN, expired, locked/unavailable and
rate limited. `GET /api/v1/auth/status` (unauthenticated, read-only)
reports the pairing mode and whether pairing is open, expired or locked,
never the PINs, attempt details per client or roles. High-entropy mode
keeps the text input.

## Alternatives considered

* Six-digit or alphanumeric short codes: still guessable without bounds;
  the bound is what matters, and the owner asked for four digits.
* Lockout per client only: distributed guessing from many addresses would
  defeat it.
* Remote rearm by an operator session: convenient, but a stolen or
  forgotten operator tablet could reopen pairing; rejected for this
  milestone.

## Consequences

Pairing a second tablet needs a local rearm. A hostile device can deny new
pairings (not existing sessions) until the owner rearms. Deployments
outside a private network must use high-entropy codes and should use TLS.

## Amendment 1 (2026-12-17, CR-019): token file protection and Host check

Review finding: on Windows the token file inherited the ACL of the store
directory, so owner-only access was not guaranteed for an arbitrary
store location; the admin listener had no Host check.

* **Windows:** the token file is created by `CreateFileW` with an explicit
  security descriptor `D:P(A;;FA;;;OW)(A;;FA;;;SY)`: a *protected* DACL (no
  entries inherited from the store directory) granting full access to the
  file's owner (OWNER RIGHTS) and SYSTEM only. The descriptor is part of
  the creation, so the file never exists with the directory's ACL; the
  temporary file is renamed into place, which keeps its own DACL. Windows
  CI reads the descriptor back in a directory whose inherited ACL grants
  Everyone read access (`windows_admin_file_has_owner_only_protected_dacl`;
  negative control: a normally created file there inherits Everyone).
  Administrators can still take ownership of any file; they are outside
  this threat model. If the elevated user's default owner is the
  Administrators group, the owner entry applies to that group, which
  again contains only privileged users.
* **Unix:** the file is created with mode 0600 (`O_EXCL`, no symlink
  following); the CLI refuses an admin file that is not a regular file or
  is group- or world-accessible.
* **Fallback:** if the owner-only file cannot be created, the admin
  listener is not started (startup warning) and pairing can be started
  again only from the server terminal.
* **Host check:** `Host` must equal the listener's `127.0.0.1:port`, which
  the CLI sends verbatim; `localhost:port` and foreign names are refused.
  This adds to, and does not replace, the token boundary.
* **Trusted local filesystem assumptions:** the local administrator and
  SYSTEM are trusted; other local users are not and cannot read the token.
  Another local user who can *write* to the store directory can still
  delete or replace the announced file (the CLI then fails, or talks to a
  listener that does not have the real token and learns nothing from it);
  such a store location should not be shared. The store, private
  recordings and the token file are protected by the operating system's
  account separation, not by the application.

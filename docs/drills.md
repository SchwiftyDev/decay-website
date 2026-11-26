# Hardening drills

These are the drills A8 names. Each is a command with an expected observation, so a drill is a measurement rather than a
rehearsal. Run them before a release that touches credentials, sessions, presence or analytics.

## 1. Planted-token drill

A secret is placed in every credential type and in an audit payload. No sink may contain it afterwards.

```sh
cargo test -p decay-web --test redaction
cargo test -p decay-web --lib telemetry::audit
```

Expected: the credential test fails if any `Debug` output contains the planted value, and the audit test fails if the
payload hash was computed over an unscrubbed value. The audit chain test also proves a tampered payload breaks
verification.

## 2. Revoked-device drill

A device is approved, used once, revoked, and used again.

```sh
cargo test -p decay-web --lib f10_a_revoked_device_fails_the_next_call
```

Expected: the same refresh token resolves the account before revocation and resolves nothing on the very next call.
Reuse of a spent token also revokes the whole chain (`f10_...reuse...`).

## 3. Small-cell drill

A three-player day must not become a public cell, and the complement must be hidden as well.

```sh
cargo test -p decay-web --lib f12_a_small_day_is_suppressed_with_a_complement
```

Expected: the three-player cell and the largest cell are both `None`; the remaining cells still read.

## 4. Restore drill

A backup is verified by restoring it, never by taking it. Both modes use the machine's cluster
(`data/pgsql` as the `decaypgtest` service) and neither installs anything.

```sh
python scripts/restore_drill.py --check     # F15 row 16
python scripts/restore_drill.py --closure   # F15 row 21
```

`--check` takes a fresh `pg_dump -Fc`, creates a scratch database on the same cluster, restores into it with
`pg_restore --exit-on-error`, and compares the manifest §14 names — table set, exact per-table row counts, schema
version and a digest over sampled content hashes — between the live database and the restored copy. Tables the
live origin writes during the drill are named and excluded, and more than a fifth of them moving refuses the run.
It then deletes one row in the scratch copy and requires the digest to change; a manifest that cannot notice a
lost row is not a manifest.

`--closure` restores the same way and walks `asset_dependency` from every published experience with a recursive
CTE, resolving each reached asset to a version whose content object exists, then compares the whole reached set
between the two databases. It then deletes one edge in the scratch copy and requires a node to leave the closure.

Expected: `PASS restore_drill` twice, with the digest printed on both sides and the severed row/edge named. A live
database with no published experience makes `--closure` report `EMPTY` and exit 3 — it will not pass over nothing;
seeding writes a three-asset chain into the scratch copy only and says so in its output.

Dated and sized against a real backup, and pre-account by design (P10): per the policy, the first drill with real
account data is performed by the owner once accounts open. Until then this runs on the development cluster.

## 5. `/data` contract

The three files an operator edits — `data/config/production.toml`, `data/env/decay.env`, `data/migrations/*.sql`'s
database — each fail only at startup, in production, after a restart. This lane runs the code that reads them.

```sh
python scripts/data_contract.py --check
```

Expected: `PASS data_contract: an injected unknown DECAY_ key is refused by name, so the allowlist has teeth`, then
`PASS data_contract: production.toml validates with N env key(s) ..., M of M migration(s) applied, newest backup ...`.

The second line is `decay-web --config data/config/production.toml check` — the real binary, the real allowlist, every
network-free invariant — run with the real env file loaded. The first line is the same command with one unknown
`DECAY_*` key injected, which must refuse by name; without that, a clean run would say nothing about the allowlist.
No value from either file is ever printed: the env file is read for its key names and handed to the child's
environment, and a failure quotes the binary's own message, which names keys and never contents.

It needs a built `website/target/{release,debug}/decay-web.exe` and the cluster running (`data.bat start` or the
`decaypgtest` service).

## 6. Surface-state fixtures

Row 11's ledger is closed: 240 states captured, 240 static with a reason, 6 by-design and none pending. `scripts/seed_fixture.py` is what produced most of the captured ones: an
account with zero, one or twelve friends, follows and experiences, plus the session cookie that renders it, on a
database whose name says `fixture`.

```sh
data/pgsql/bin/psql.exe -h 127.0.0.1 -p 55434 -U decay -d postgres -c "CREATE DATABASE decay_fixture_states"
DECAY_DATABASE_URL=postgres://decay@127.0.0.1:55434/decay_fixture_states \
  website/target/debug/decay-web.exe --config data/config/production.toml migrate
```

Then the origin, in development and against the scratch database. The edge key is unset on purpose: the
signature check is what the signed edge adds, and a local origin that enforces it answers every page with
`404 request refused: not signed by the edge`.

```sh
unset DECAY_EDGE_HMAC_KEY
DECAY_ENVIRONMENT=development DECAY_DATABASE_URL=postgres://decay@127.0.0.1:55434/decay_fixture_states \
  DECAY_SERVER_BIND=127.0.0.1:8099 DECAY_ADMIN_BIND=127.0.0.1:9099 \
  website/target/debug/decay-web.exe --config data/config/production.toml serve
```

```sh
cd website
out=$(python scripts/seed_fixture.py --url postgres://.../decay_fixture_states --state full)
cookie=$(printf '%s' "$out" | python -c "import sys,json;print(json.load(sys.stdin)['cookie'])")
python scripts/surface_states.py --capture friends full --base http://127.0.0.1:8099 --host d8.ie --cookie "$cookie"
```

Expected: `captured /friends full at HTTP 200 (18534 bytes, ..., csrf masked)`, and a ladder across the three
data states — 13,468 / 13,844 / 18,534 bytes for empty / one / full — which is the fixture changing the render
rather than three copies of one page. `--state empty|one|full` seeds; `--clean` removes the rows by `fixture`
prefix.

The captures mask the CSRF token before they are written or hashed. A rendered page carries a fresh token per
request, so two captures of the same account differ in exactly that attribute and nothing else; hashing the raw
body would give every recapture a new hash, make comparison impossible and write a live session token into
`docs/`. With the token masked, the same account in the same state hashes identically twice over — measured
`952b7cacd341` both times — and the capture is still the page as rendered, one attribute excepted.

The same walk covers more than one surface: `--surface friends,settings,catalog` walks each of them, and
`--states empty,one,full` skips the unauthorised state for a public page, which has none. `--clean-each` clears
the fixtures before every state, which is what makes `/catalog`'s empty state empty — the catalogue is global,
so a left-over account's published experiences would otherwise fill it in all three states. Nine surfaces are
captured today (`/home`, `/friends`, `/friends/requests`, `/settings`, `/catalog`, `/experiences`, `/character`,
`/search`, `/discover/favourites`); `/transactions` and `/store` answer 404 and `/users/me`, `/recent`,
`/listings` answer a 308 canonical redirect, so they need a capture rule for a redirect rather than a page.

The `refused` state is produced separately, because it is not a page: it is the answer to a POST without a
valid token. `--refused-posts friends/request,friends/accept,users/follow` sends each action a body its
extractor accepts and a forged token, and expects **403**. A redirect here is a failure, not a pass: the crate
used to answer a CSRF failure with a 302 to the page it came from, which is indistinguishable from success for
a client that does not follow the hop, and `http::csrf::require` — the guard that documents 403 — had no call
sites. Eight branches in four files now return 403 (three `/friends` writes, two catalogue, two character, one
follow) and eight mutating routes record `refused` as measured.

Routes that only redirect are captured as redirects. `/users/me` is a 308 to the account's own profile and
`/listings`, `/recent`, `/exchange`, `/discover/popular` are 308s to `/catalog` variants; `--allow-redirect`
records the 3xx with its `Location` in the row's reason, and `--check` accepts a recorded 3xx only when that
Location was recorded with it.

`--listener origin|admin` is needed for the two paths both listeners serve: `/healthz` and `/readyz` exist on the
public origin and on the admin listener under the same surface name, and capture refuses to guess. The admin
base is its own port (`http://127.0.0.1:9099`), so its three routes are captured with `--listener admin`.

One captured row is a snapshot on purpose: `/metrics` renders a counter table, so its body moves with traffic
(2,220 / 2,219 / 2,216 bytes across empty/one/full) and the three hashes differ. That is the page's one state,
recorded as measured rather than replaced with a stable value it does not have.

A parameterised surface is registered as a pattern and requested with a value:

```sh
python scripts/surface_states.py --capture 'users/{id}/{username}' one \
  --request-path /users/848/fixturesfb40 --base http://127.0.0.1:8099 --host d8.ie
```

The row's reason records the concrete path, because `/users/848` and `/users/851` are different pages. On Windows,
an empty value makes Git Bash rewrite `"/users/$num"` into a drive path that 308s — a redirect capture that passes
every check with the wrong subject. Capture refuses any such path, and refuses a path no route serves.

A surface that is deliberately not a page is `by-design`, with the code that proves it, and `--probe` re-measures it:

```sh
python scripts/surface_states.py --by-design 'games/{id}' --http 404 --reason 'no game page until D10'
python scripts/surface_states.py --probe --base http://127.0.0.1:8099 --host d8.ie
```

If the page is implemented the probe fails, which is the point: the claim is falsifiable rather than a label.

A refused capture needs a body the `Form` extractor accepts, or the 422 comes from extraction and the CSRF check is
never reached — the capture would then record a validation refusal as the state. The bodies live in
`fixture_walk.py`'s `POST_BODIES` and were read from each handler's struct, not guessed:

```sh
python scripts/fixture_walk.py --url "$URL" --states refused --surface friends \
  --refused-posts settings/delete,settings/security,auth/device,welcome,...
```

All nineteen mutating surfaces answer **403** on a forged token. Two are worth knowing before they surprise you:
`/auth/device` answers 403 with a rendered refusal *page* (12,876 bytes, not the 74-byte error body), and
`/v1/presence` answers **503** in a development lane because no shard key is configured — that is its error state,
captured with `--method PUT`.

The `/v1` JSON API takes `--json`: a form body is refused by the extractor with 415, which measures the extractor and
not the surface. Two things then bite. First, a cookie is not its credential — `/v1/publish/ticket` and
`/v1/upload/reserve` answer 401 even with a valid session, because they want a bearer token. Second, six routes need a
body the extractor accepts before any credential is looked at, and the field names differ from the HTML forms: the
editor posts `body=uuid@version` to `/character`, while `/v1/character` takes **`look`**. Read the struct.

```sh
python scripts/surface_states.py --capture v1/character unauthorised --base http://127.0.0.1:8099 --host d8.ie \
  --post --json --body '{"look":"fixture"}'
python scripts/surface_states.py --capture v1/editor/device empty --base http://127.0.0.1:8099 --host d8.ie \
  --post --json --body '{"name":"drill","platform":"windows"}'
```

A result worth expecting: `/v1/me/presence` hashes identically for empty, one and full, because presence lives in the
shard and not the account. If those three ever differ, something is writing account state into the presence response.

Two conventions the capture script learned from being wrong:

- A surface served by **two listeners** on one path (`/healthz`, `/readyz`) needs `--listener`, and its capture file
  carries the listener too. `--check` refuses any run where the file count and the captured-row count disagree, which
  is how the collision was found.
- A surface that answers an anonymous visitor with a **sign-in page at 200** (`/character`, `/discover/favourites`)
  is captured with `--anonymous-page`. The flag records the 200 and says so in the row; the check then requires that
  sentence, so the exemption cannot quietly apply to a page that merely answered 200 by accident.
- `--open` is the third case: no authentication at all, so the anonymous request *is* the page. Assets, `/robots.txt`,
  the catalogue and both listeners' health probes answer 200; so, measured, do `/home`, `/login` and `/welcome`.
- `--static PATH STATE "reason"` records one state with the reason it cannot exist — a GET-only surface has no CSRF
  token to forge, a device endpoint has no chain, publish and upload answer 503 without storage. Per state, not per
  surface: `/friends` has data states and no refusal, `/friends/request` the reverse. `--write` preserves the claim and
  its reason, because `fixture` in the manifest must name a path and the audits enforce that.

Fault injection matches **exact** paths. A parameterised surface needs its concrete member in `DECAY_FAULT_PATHS`
(`/catalog/<uuid>`, not `/catalog/{id}`), and a template in the list silently matches nothing while every other entry
works.

The character states are written through the product: GET `/character`, read `csrf_token` from the form, POST a look
pinned to a real asset. It answers 303 to `/character?saved=1` and creates the `avatar`/`avatar_revision`/`avatar_look`
rows. A repeat with identical fields is idempotent — the revision stays 1 — so a full history needs different bytes.

The editor API needs a device chain, and one can be minted without any privileged shortcut:

```sh
python scripts/device_chain.py --url "$DATABASE_URL" --base http://127.0.0.1:8099 --host d8.ie --state one
```

It starts an authorization, opens `/auth/device?user_code=…` for the CSRF token, approves with the session, and
exchanges the device code once — printing the codes, the refresh token, the chain and the session cookie. `--no-poll`
stops before the exchange, so the token endpoint's approved state can be captured separately. Two things to know: a
repeat with the same look is idempotent, and `/v1/play/exchange` answers **403 mismatch** when the code was minted by a
different account than the chain — correct behaviour that looks like a broken capture if the two are not kept together.

The captured responses double as the page-contract corpus:

```sh
python scripts/page_contract.py
```

It checks every capture that is a document (JSON, text and the empty bodies of 303/308/401 states are skipped by
kind, and counted in the output) for one `<h1>`, one `<main>` landmark, `alt` text, named form controls, discernible
link text, unique ids, resolvable `aria-*` references, no inline handlers and no positive `tabindex`. Re-capture a
surface and the gate judges the new bytes; it is why a template change that drops a heading fails the fast gate even
though the static edge tree is untouched.

The browser gates are a drill, not part of `build.bat audits`, because they need a live origin and a database.
`browser.bat` starts and stops both sides of that for the run — see *One command: the drill* below.

It drives Chrome over CDP with no Node dependency; `vendor/axe-core.min.js` (4.10.2) is the only external file.
Three things to know before running it. `--welcome` is not in the page set because it 303s an anonymous visitor to
`/login`, so a screenshot gate would baseline the wrong page. A `Tab` key must be dispatched as `keyDown`, not
`rawKeyDown`. And the harness owns exactly one browser at a time: it sweeps stale `decay-chrome-*` profiles, kills by
profile name on exit, and caps the renderer heap — early versions leaked a tree per failed run and froze a machine,
which is why the sweep exists.

The signed-in pages need the fixture's session passed as a header, not as a browser cookie — `__Host-` cookies are
refused on an `http://` origin:

```sh
j=$(python scripts/seed_fixture.py --url "$DATABASE_URL" --state one)
ck=$(printf '%s' "$j" | python -c 'import sys,json; print(json.load(sys.stdin)["cookie"])')
python scripts/browser_gate.py --keyboard --axe --cookie "$ck" --base http://d8.ie:8099
```

That set is `/friends`, `/friends/requests`, `/settings`, `/character` and `/users/me`, which follows its 308 to the
canonical profile.

Visual baselines now cover both sets, keyed `auth_` for the signed-in one because `/character` is a sign-in page
without a session and an editor with one. They are comparable because the fixture is deterministic: every id, handle
and experience slug is derived from the state name, `created_at` comes from a fixed epoch so "joined …" never moves,
and re-seeding the same state reproduces the same rows. Recording merges rather than rewrites, so recording one set
does not delete the other's baselines.

## One command: the drill

```
website\browser.bat                 REM verify
website\browser.bat --record        REM re-record the visual baselines
```

This starts its own development origin on a free port against the fixture database, cleans the fixture, runs all
five lanes over the anonymous pages, seeds `one`, runs the same five lanes over the signed-in pages, then stops the
origin and cleans up — including when a lane fails. `python scripts/browser_drill.py` is the same thing without the
wrapper.

All five lanes run over every HTML page the register captured for the state — **8 anonymous, 12 signed-in**,
including `/auth/device`, `/settings` and `/friends/requests`, which the hand-written page lists had never walked.
Perf and visual used to stay on a curated 13, so the drill said "20 pages across five lanes" while two of the lanes
judged thirteen; they now take the register's pages too. A path is not one page — `/home` with a session renders a
different document — so perf and visual key their recorded rows by an `auth_` prefix, exactly as the baselines
already did. Each run owns its own prefix: recording the signed-in set cannot delete an anonymous ceiling, and a
page that leaves the set has its row pruned rather than kept forever (the record run printed `auth_/users/me pruned`
when `/users/me` stopped being an HTML capture, because it is a 308 to the profile).

`--from-register` refuses paths with a placeholder (`/catalog/{id}`). Their captured address embeds the id of the
seed that was loaded at capture time, so replaying it against another seed is a 404 — measured: the anonymous set
failed on `/catalog/c45f…` with an empty document until those rows were excluded.

It needs two things and names both when they are missing: a built `target/debug/decay-web.exe` and the fixture
PostgreSQL on `127.0.0.1:55434`.

## Publishing an experience

An experience is a row in `experience` plus the `storage_object` rows that name its documents — the
same two tables the publish path writes for a document-only publication. `scripts/publish_experience.py`
writes them from a manifest, idempotently: the experience id is a uuid5 of its handle and every
document's hash is a sha256 of `handle/name`, so a second run writes nothing.

```
python scripts/publish_experience.py --url postgres://decay@127.0.0.1:55434/decay_test
python scripts/publish_experience.py --url postgres://decay@127.0.0.1:55434/decay_test --apply
python scripts/publish_experience.py --url postgres://decay@127.0.0.1:55434/decay_test --check
```

The built-in manifest is the platform's first game, `natural-disaster-survival`, owned by **user number
1, `@decay`**: one arena per round, hazards on a timer, a lobby that carries the same players into the
next round. Four documents — the cooked bundle, the two spatial documents and the launcher manifest —
2,372,608 bytes. Measured, the platform published it once and `--check` then printed:

```
PASS publish_experience: /experiences/natural-disaster-survival is live at /experiences
PASS publish_experience: the experience is visible, published, and its documents are stored
```

The script refuses a document outside the store's 1..4,194,304-byte object limit, and refuses a user
number no account holds. It needs `data/pgsql/bin/psql.exe` and the cluster; it opens no socket to the
site. **One thing it does not do:** it does not write bytes. Object storage is not configured on this
machine, so the experience is a real published row whose documents are named by hash and size — which
is exactly what the page and the launch form read — and a launcher would fetch the bytes from the store.

## Search, and what the home page opens with

`/search` no longer renders the catalog's handler. It answers one list over games, catalog items and
accounts, ranked by where the query lands in each name, each result linking to the page that owns it.
Measured on the live tree: `q=nat` returns the game, `q=survival` returns the game, and `q=decay`
returns the account and the game its owner published — the creator's handle is part of how a thing is
found, not a separate kind of search. Nothing is partitioned into a tab per type: the catalog keeps
its kind filter, because browsing by kind is a different question from *where is this thing*.

The home page now opens with the games rail, above the support card and the personal rails, and shows
it to a signed-out visitor too — a published game is public, and a visitor deciding whether to sign up
should see the product rather than a sign-in prompt. With nothing published the rail is one sentence
naming the next step, and the fixture drill exercises exactly that state.

## The CI gate (row L7)

`check.bat` is what `.github/workflows/gate.yml` runs on `windows-latest`: the same formatting, CSS audit, `cargo
check --all-targets`, clippy at `-D warnings` and workspace suite this document describes. Three things are pinned,
because "it passed on the runner" is worthless if the runner resolved different tools:

- `env: RUSTC_VERSION` names the compiler the gate was verified against (`1.94.1`), the toolchain step installs
exactly it, and a fingerprint step re-asserts `rustc --version` against that value and fails if the image resolved
anything else;
- every action is pinned to a release tag or a commit — `@main` and `@latest` are refused;
- Python is pinned to an exact minor (`3.12`), and MSYS2 supplies the mingw-w64 gcc the `windows-gnu` host needs.

`scripts/ci_contract.py` is the local half and runs inside `check.bat`: it reads the workflow and refuses a
branch-pinned action, a toolchain that disagrees with `RUSTC_VERSION`, a job with no `timeout-minutes`, a `run:`
step naming a script this tree does not have, and a workflow that never runs `check.bat`. Measured:

```
PASS ci_contract: 1 workflow(s) pinned, each runs check.bat, and every path they name exists (rust 1.94.1; local channel stable)
```

The local channel says `stable` because that is the toolchain this machine uses; the workflow is what pins the version,
and the contract compares the workflow against itself so the two cannot drift apart. **The workflow itself has not run
on GitHub yet** — that first green run is the one piece of L7 this repository cannot measure from here, and it is
recorded as a claim rather than a measurement.

## The surface inventory joins the register

`python scripts/surfaces.py` now derives its `fixture` column from `docs/gates/surface-states.tsv` instead of being
authored beside it. The table said `pending:F12` on 71 of its 81 rows while the register held 240 captures proving
those same surfaces: two tables, one claiming the evidence did not exist and the other holding it, both green. The
column now names the file that proves the surface — its most informative capture, or the register itself when the
surface is static by nature — and `--write` refreshes it; a `pending:` claim next to a capture is a failure, not an
absence.

The five browser lanes are counted per surface rather than per kind. One surface naming a lane made the kind
"present", which read as if the lane judged the site rather than one page of it. Today's numbers are the honest ones:

```
fixtures: 81 derived, 0 pending
browser lanes: keyboard_walk 12/81, axe 12/81, layout_contract 12/81, perf_lane 12/81, visual_diff 12/81
PASS surfaces: 81 surface(s) each in one family with an owner and a class; 6 of 6 gate kinds present
```

`browser_gate:<lane>` is how a row names one lane of a five-lane script, and a suffix that is not a lane fails the
audit.

**The anonymous baselines are recorded with a clean fixture, on purpose.** `/catalog`, `/search` and `/experiences`
list catalogue rows, so a seeded asset changes their pixels even though nobody is signed in. Measured: recording them
while a fixture existed made four pages differ by 2.6–6 % on the next clean run. The drill cleans first, so the
anonymous set is evidence about the product with no data, which is the condition that can be reproduced anywhere.

## Rebuilding while the origin runs

`cargo build` fails with `cannot open output file ...decay_web-*.exe: Permission denied` while an origin is running.
That is not a broken toolchain: rustc hardlinks `target/debug/deps/decay_web-<hash>.exe` to `target/debug/decay-web.exe`,
and Windows will not relink a file an image is mapped from. Stop the origin, build, start it again. Deleting the deps
exe by hand is the wrong fix — it is the running binary's other name.

## Re-capturing the register's fixture states

```
python scripts/surface_states.py --refresh-fixtures --base http://d8.ie:8099 --host d8.ie
```

This seeds `empty`, `one` and `full` in turn and re-captures every row whose document carries the fixture's own rows,
substituting the new seed's ids into parameterised paths (`/users/{id}/{username}`, `/catalog/{id}`, and the
`{handle}` pages). Measured: **240 captures byte-identical across two independent refresh runs**.

Three things are masked before hashing, for the same reason the CSRF token always was. `/settings/export` stamps
`exported_at`, and its sessions carry real `issued_at`/`expires_at` because a session has to live in the future. And
every document links `/static/<sha256>/…`, so one CSS edit used to stale all 240 captures at once — the hash names
bytes that `check_pages.py` already pins, so it is masked to `<hash>`. The account's own `created_at` is fixed data
and stays unmasked.

Adding a mask only helps captures taken after it exists, so `--renormalise` rewrites the ones on disk through the
current rules and re-records their hashes. It is idempotent and needs no origin: measured, `0 of 240` on a second
run.

A run retries its remaining rows for up to three rounds, because a 429 in the middle of the sweep is the limiter.
Measured coverage: 101 of the 128 data-state rows are re-taken; the 27 that are not are named — `/`, `/assets/{hash}`,
`/discovery/{section}`, `/metrics` and the `/v1` JSON endpoints, which are addressed by bodies or tickets the row does
not store.

The refresh paces itself at 250 ms per capture because the origin rate-limits a burst — sixty back-to-back captures
earned HTTP 429 on `/login` and `/search`, which is the limiter working. A row captured before the method was recorded
cannot be replayed (the four device-flow rows) and is named in the summary rather than counted as refreshed.

## Layout contract

`--layout` measures geometry on the live page at five conditions: 1280, 640 (a 1280 window at 200 % zoom), **390**,
320, and 1280 with the root font at 200 %. No horizontal overflow at the first four (WCAG 1.4.10), controls at least
24x24 — and **44x44 at 390**, the phone case WCAG 2.5.5 has in mind — and at 200 % text no content the page cannot
scroll to (WCAG 1.4.4 — a scrolling page loses nothing; a clipping one does).

The 44 px condition found two real defects. Every control in the header, the search field and the forms was 40 px
(the `--size-tap` token), with the search buttons and inputs measured at 38–42 px because a border sat inside that
box, and the settings section tabs were pinned at 36 px by a literal `min-block-size: 2.25rem`. Below 30 rem the
token now carries 2.75 rem, form controls take `min-block-size` from it, and `.settings-option` uses it instead of
the literal — so the phone layout is 44 px without changing the desktop one.

An element inside a rail with `overflow-x: auto|scroll` is reachable by scrolling that rail, so it is not counted as
overflow; that is what the carousels are.

```
python scripts/browser_gate.py --layout --base http://d8.ie:8099
python scripts/browser_gate.py --layout --cookie "$CK" --base http://d8.ie:8099
```

## Performance budgets

`--perf` records a ceiling per page in `docs/gates/browser_budget.tsv` and fails a page that exceeds it. Seven
columns: TTFB, DOM-ready, load, FCP, **LCP**, **CLS** and the longest long task. A ceiling is twice the observed
median with a floor for the quick pages, because writing the measurement itself would fail the next run on ordinary
jitter and teach everyone to ignore the lane.

LCP, CLS and long tasks are **observer-only**: `performance.getEntriesByType('largest-contentful-paint')` returns an
empty array, so the first version recorded LCP as 0 on every page and its ceiling was a floor that nothing could
exceed — three budgets that could not fail. The lane now uses a `PerformanceObserver` with `buffered: true` and takes
the latest LCP candidate, the sum of shifts that were not the result of an input, and the worst long task. Measured
after the fix: LCP 29–36 ms anonymous, 47–82 ms signed in; CLS 0.000; no long task on any page.

A row written before those columns existed is not silently treated as passing: the lane says its ceiling predates the
budget and asks for a re-record.

Two things about it are easy to get wrong and are written down because both were. Overflow is the widest element's
right edge, not `scrollWidth`: a page with `overflow-x: hidden` reports no growth while content still runs off the
edge. And a defect cannot be planted with a `style` attribute — the Content-Security-Policy is `style-src 'self'`, so
markup styles are dropped and a "5000px" div silently lays out at the container width. The `wide-block` and
`tiny-button` defects assign `el.style` in JavaScript, which the policy does not block.

A `1x1` clipped heading is the visually-hidden pattern, not a clip, and the check skips any heading whose box is
that small. A checkbox or radio smaller than 24 is measured against its label's box, whether the label wraps it or
points at it with `for=`.

A frame is judged only when it has stopped moving: `capture_page` takes a shot, waits 200 ms and takes another, and repeats up to three times, so the comparison sees a settled page rather than whichever frame the compositor had ready. Measured cause: the signed-in `/character` differed from its baseline by a 3.2 % block in one drill out of two and matched it in six isolated captures of the same page — the page was right and the shot was early.

The comparison is by pixels, not by hash. Two renders of one page differ by a channel value or two when text lands
on a different subpixel boundary; an exact hash calls that a regression. The rule is: no pixel may differ by more
than 9/255 and at most 0.1 % of the page may differ. A deliberately painted red square fails, and a corrupted
baseline image still fails the manifest check even when the manifest is edited to agree — both were tested.

The `error` state needs a switch, because nothing in the product fails on demand. `DECAY_FAULT_PATHS` lists exact
paths that answer 503 through the same error path a real failure uses; it is read only outside production, and a
production configuration that sets it refuses to load:

```sh
DECAY_ENVIRONMENT=production DECAY_FAULT_PATHS=/home website/target/debug/decay-web.exe \
  --config data/config/production.toml check   # exit 1: production refuses fault_paths
MSYS_NO_PATHCONV=1 DECAY_ENVIRONMENT=development DECAY_FAULT_PATHS=/catalog,/friends ... serve
```

`MSYS_NO_PATHCONV=1` is not optional on Windows: Git Bash rewrites the first path in the list into a local path,
so `/catalog` silently does not match while every other entry does — a partial result that looks like success.

Two guards, each of which caught a real mistake. The seeder refuses a database whose *path* does not contain
`fixture`: its first version matched the url with a regex that read `decay@127.0.0.1:55434` as the database name,
so the guard would have let a seeder pointed at the real database add twelve fake friends to it. And the capture
client no longer follows redirects: the unauthorised state *is* a 303 to `/login`, and following it recorded the
login page's 200 as the surface — the same class of mistake as recording the edge's 404 refusal as `/home`'s
empty state.

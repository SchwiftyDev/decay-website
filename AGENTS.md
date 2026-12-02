# Website working rules

This directory is the Decay website project. It is separate from the Decay engine in
`../decay/`, and it is the repository that is published as `decay-website` under whatever account `origin` names. That
account is per machine, not a fact in the tree: `tools/github_switch.py` at the workspace root writes both
repositories' remotes and the local commit identity when it changes.

The working rules at the workspace root still apply, especially: never rewrite a file from a
read window, never commit generated files or backups, and use the owner's identity with no AI
attribution. This file adds the rules that are specific to this project.

## Read first

1. `../plans/Website/MASTER-PLAN.md` is the target-state plan. When code and plan disagree, the
   code and its evidence win until the plan is updated deliberately.
2. `knowledge.md` records non-obvious traps. Add to it in the same change that discovers one.
3. `spec/requirements.toml`, `spec/budgets.toml` and `spec/open-decisions.md` are constraints,
   not suggestions. Do not raise a budget or silently waive a requirement.

## Hosting decision

Cloudflare is the edge provider and static product host. It is not, by itself, a host for the
current Rust/Axum origin.

The public surface is the product shell, not an engine advertisement. Keep the top bar, left rail,
rails, cards and product empty states. Do not restore `/engine`, `/download`, `/press` or
`/security`, and do not replace the shell with a landing page.

- The production origin is the long-lived `decay-web` process with its public and admin
  listeners and its Postgres database. Cloudflare sits in front of it for DNS, TLS, WAF, caching,
  rate limiting and static fallback.
- The static product shell is a real Cloudflare Pages project. It is captured from the existing
  Rust templates, with generic preview cards and product empty states. Do not present preview
  cards as real published experiences, balances or player counts, and do not add account UI or
  download links that do not resolve.
- Cloudflare Workers is not a drop-in runtime for this Axum application. Do not port the web
  app to Workers as an incidental deployment change. If that is ever wanted, it is a planned
  architecture change with its own design and tests.
- Cloudflare Containers is the path to running the existing binary on Cloudflare, but it needs
  Docker locally, a Workers paid plan and a container configuration. It is not enabled in this
  checkout yet.

### Account facts

- Cloudflare account: the owner's account (verified through the API)
- Account ID: `1b350116b48c07287b027af86fb3802e`
- Workers subdomain: `kennyrobert2007-g1`
- Live product shell: `https://decay-website.pages.dev/` (`decay-website`, production branch `main`)
- R2 S3 endpoint: `https://1b350116b48c07287b027af86fb3802e.r2.cloudflarestorage.com`
- R2 is enabled. Buckets: `decay-public`, `decay-private`, `decay-backups`; all Standard storage,
  `r2.dev` public access disabled.
- DNS: the zone `d8.ie` is in this account and active on Cloudflare's nameservers (`elaine`, `tate`), so the
  registry delegation is finished. The apex and `www` are proxied `CNAME`s to `decay-website.pages.dev` and the
  Pages project lists both as custom domains: `https://d8.ie/` serves the product shell. The dynamic
  prefixes are Worker routes on `decay-router` (`scripts/sync_worker_routes.py --apply`), so `/login`, `/home`,
  `/v1/*` and the rest reach the origin while the static tree stays on Pages; `d8.ie/status` and `d8.ie/run` are
  the `decay-watch` monitor. `d8.ie/*` is deliberately not routed to the Worker: it would 404 every static page.
- Email: the Email Routing records are published (three `MX` routes, `v=spf1 include:_spf.mx.cloudflare.net ~all`,
  DKIM `cf2024-1._domainkey`, DMARC `p=none`), but Email Routing has no verified destination address yet, so
  `hello@d8.ie` does not deliver until one is added and confirmed in the owner's inbox.
- R2 is pay-as-you-go at a `$0` fixed price, not a hard-capped free plan. Stay within the monthly
  free allowance: 10 GB-month Standard storage, 1M Class A operations, 10M Class B operations.
  Do not enable Infrequent Access (it is billed from the first byte), Workers Paid, Containers,
  Images, Stream or other paid products. R2 has no hard spend cap; the guardrail is the object
  layout, lifecycle rules and a quota check before uploads are opened.

### Credentials

Cloudflare credentials are in `.env.cloudflare` at the project root. That file is ignored by
Git. On Windows, restrict it to the current account with `icacls`; POSIX mode bits are not a
reliable access control on this filesystem. It contains:

- `CLOUDFLARE_API_TOKEN`
- `CLOUDFLARE_ACCOUNT_ID`
- `R2_ACCESS_KEY_ID`
- `R2_SECRET_ACCESS_KEY`
- `R2_ENDPOINT`

Never copy those values into a committed file, a log, a screenshot or an issue. Never put them in
this file. If a credential is exposed, rotate it in Cloudflare and update the ignored file.

The API token is already present in a chat transcript, so treat it as exposed. Rotate it when the
deployment is stable, then update `.env.cloudflare`.

## Cloudflare commands

```sh
cd website
set -a; . ./.env.cloudflare; set +a

# Verify the token and account without printing the token.
curl -sS -H "Authorization: Bearer $CLOUDFLARE_API_TOKEN" \
  "https://api.cloudflare.com/client/v4/accounts/$CLOUDFLARE_ACCOUNT_ID/tokens/verify"

# Run the local gate only.
python scripts/cloudflare_guard.py --local

# Ship the origin and the static tree in one verified step.
ship.bat

# Deploy the product shell alone, through the zero-spend gate.
scripts/deploy_pages.sh

# Inspect the project.
npx wrangler pages project list
```

The Pages project is `decay-website`. Its `*.pages.dev` hostname is the private product host, not
a launch. Do not call `wrangler pages deploy` directly; the wrapper refuses an empty-R2 failure.
Do not flip `robots.txt` to allow indexing, add a canonical production origin or announce a
download until the Phase 1/2 launch gates in the master plan have evidence.

## Production origin

`config/production.example.toml` is the shape of the origin configuration. It is deliberately
incomplete:

- `base_url` is a placeholder and must become the real HTTPS origin.
- `trusted_proxies` must contain Cloudflare's published egress ranges when the origin is behind
  Cloudflare; do not use `0.0.0.0/0`.
- `server.admin_bind` must stay on loopback and the admin origin must not share the public
  session cookie.
- `DECAY_DATABASE_URL` and `DECAY_CSRF_KEY` are environment-only. The server never reads
  `.env` implicitly.
- The static tree is loaded relative to the process working directory. Run the binary from the
  repository root.

Do not point a public hostname at an origin until the origin has a real database, a CSRF key,
TLS, the Cloudflare proxy ranges and the deploy gate's evidence.

### Shipping a new origin binary

The service runs `target/release/decay-origin.exe` in place, so a rebuild **is** the install: there is no copy step, and
`../data/bin/` holds only the tunnel client. From this repository:

```bat
cargo build --release --workspace
cd .. && data\data.bat restart
```

`data.bat restart` stops the origin, starts Postgres, applies migrations, starts the tunnel and the origin, and prints
the verdicts that matter (`service decayorigin RUNNING, local /healthz http 200`, `https://d8.ie/login http 200`).
Verify the *image*, not only that the service answers:

```bat
powershell -NoProfile -Command "Get-Process decay-origin | Select Id,StartTime,Path"
```

Publicly, `d8.ie/` answers `308` to `/login` - that is correct, and `/login` and `/home` are the pages that must be
`200`. Credentials: `../data/README.md` lists every file the deployment owns; `../data/config/providers.toml` holds the
Cloudflare and R2 keys and the derived `../data/env/*.env` rows are read only by the loopback publisher (the publish
worker caps an object at 4 MiB, so a game binary cannot travel through it).

## Local Postgres (integration tests)

`cargo test -p decay-web` skips the database tests unless `TEST_POSTGRES_URL` is set. A disposable
cluster can be run without installing Postgres system-wide:

```sh
bash scripts/local_postgres.sh
export TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55434/decay_test
cargo test -p decay-web
bash scripts/local_postgres.sh --stop
```

The script downloads the official portable Windows build into `tmp/edb/`, creates `tmp/pgtestdata/`,
and registers a loopback-only local service (`decaypglocal`, port 55435) because PostgreSQL refuses
to run from an elevated shell. `--stop` unregisters it. The directory and the service are
disposable. The machine's real cluster is `E:\Projects\idk\data\pgdata` (service `decaypgtest`,
port 55434), driven by `data/data.bat`; this script must never register over it. The test variable
must not start with `DECAY_`: the server rejects any `DECAY_` variable that is not in its
allowlist.

## Change discipline

- Public pages are static-cacheable and indexable only at launch. Authenticated pages are
  `no-store`.
- No third-party browser requests. No inline scripts or inline event handlers.
- No web-owned balances, inventory or player state. The website is a client of platform truth.
- A route added without a route-matrix row, cache policy and test is not finished.
- A gate that cannot be made to fail is a decoration. Add the planted failure before trusting the
  green result.
- Record evidence under `tmp/evidence/`; `tmp/` is ignored.

## A client build is not part of this deploy

Shipping the origin binary (`cargo build --release --workspace`, restart `decayorigin`) changes what d8.ie *serves*. It
does not change the client a player runs: the Play button hands a `decay://join` link to the installed launcher, which
starts `%LOCALAPPDATA%\Decay\decaygame.exe`. A client update is cooked, signed with `data/secrets/release-seed.txt` and
installed with `decaylauncher setup` - the recipe is in `decay/AGENTS.md` and `data/README.md`.

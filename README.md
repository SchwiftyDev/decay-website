# Decay website

The product site for Decay: a server-rendered Rust/Axum origin, its PostgreSQL schema, the Cloudflare Worker and the
static tree in front of it, and the Python drills that measure the whole path. Edition 2024, MSRV 1.88.

The site is a product surface, not an engine advertisement: a shell with a top bar, left rail, market, catalogue, game
pages, profiles, creator settings and a `/docs/agent` page. Public pages are rendered from the database and published
to R2 as content-addressed objects behind a manifest, so the edge answers them while the origin is down; anything with a
query string, anything unrendered, `/login`, `/settings` and `/v1/*` go to the origin.

## Repository layout

```
crates/decay-web/           the site library and the `decay-web` binary (routes, templates, data, i18n, site_capture)
crates/decay-origin-service/  the Windows service host: install/uninstall/status/serve/panel
crates/decay-publish/        the loopback publish worker: object store, R2 writer, /site/{key}
crates/decay-provision/      reconciles Cloudflare against deploy/cloudflare/topology.toml
crates/decay-mcp/            stdio MCP adapter over the document host (no key of its own)
crates/xtask/                repository maintenance commands
migrations/                  embedded SQL, applied by `decay-web migrate`
deploy/cloudflare/worker/    the edge router Worker (product pages first, origin second) and its tests
deploy/cloudflare/watch/     the five-minute status writer behind d8.ie/status
deploy/cloudflare/edge/      the rendered fallback shell and its assets
deploy/cloudflare/topology.toml  DNS, routes, buckets, custom domains and secret bindings the account should have
pages/                       the Pages project's static tree
scripts/                     deployment, drills, guards and the claims checker
spec/                        requirements, budgets and accepted decisions - constraints, not suggestions
docs/                        website directives and design notes
```

## Run locally

From this directory:

```bat
host.bat
```

That opens the single-run server in a new window. To run it in the current terminal instead:

```bat
cargo run -p decay-web -- serve
```

Auto-restart while editing: `host-dev.bat` (or `scripts\host-dev.bat` directly). `cargo-watch` rebuilds and restarts on
changes under `crates/`, `config/` and `static/`.

- Public: `http://127.0.0.1:8080`
- Admin: `http://127.0.0.1:9000` (development config; the production service uses `9001`)

If startup fails because the address is in use, stop the existing `decay-web` process first.

## Configuration

The default config is `config/development.toml`. It is intentionally strict: unknown keys and unknown `DECAY_*`
environment variables are rejected. Override it with `--config <path>` or `DECAY_CONFIG`.

Postgres is optional in development and required in production. See `.env.example` for the supported environment
variables. Secrets are environment-only; the server never reads `.env` implicitly.

```bat
cargo run -p decay-web -- check      :: validate configuration without starting listeners
cargo run -p decay-web -- migrate    :: apply the embedded migrations
cargo run -p decay-web -- render --site --out tmp/capture   :: render the whole public tree from the database
cargo run -p decay-web -- render --market empty --out tmp/capture   :: the fallback shell, no database needed
```

The environment allowlist lives in `crates/decay-web/src/config.rs::apply_env`. A `DECAY_*` variable that is not listed
there fails start-up with "unknown environment variable"; add the variable there in the same change that documents it.

## How this runs in production

The origin is the Windows service `decayorigin` (`decay-origin.exe`), AutoStart, depending on the database service
`decaypgtest`. It is configured by `../data/config/production.toml`, reads `../data/env/decay.env`, writes JSON log
lines to `../data/logs/origin.log`, and listens on `127.0.0.1:8080` (public) and `127.0.0.1:9001` (admin, loopback
only). Cloudflare Tunnel exposes it as `d8.ie`; `decay-router` and `decay-watch` are the Workers, and `static.d8.ie`
is the R2 custom domain that serves page CSS, fonts, thumbnails and document objects.

`../data/README.md` is the authoritative description of the services, the operator page, backups and restore. The
short version of the secrets: provider accounts and keys are entered once in `../data/config/providers.toml` and
derived into `.env.cloudflare` (deploy scripts) and `../data/env/r2-publish.env` (the publish worker); the origin's own
secrets are in `../data/env/decay.env`. The publish worker is started and supervised by the origin and is the only
process holding an R2 write key.

## Deployment

```bat
ship.bat             :: build the origin, restart only that service, rebuild and publish the edge tree, check d8.ie
ship.bat origin      :: one half
ship.bat static      :: one half
ship.bat status      :: check the live site without changing anything
```

A failed build puts the previous binary back, so the dynamic pages keep answering. The Worker deploys separately:

```bat
cd deploy/cloudflare/worker
npx --yes wrangler@4 deploy
```

with `CLOUDFLARE_API_TOKEN`/`CLOUDFLARE_ACCOUNT_ID` sourced from `.env.cloudflare`. Rendered pages are published by
`python scripts/deploy_edge.py --check` (render and verify), `--apply` (objects first, map last) and `--live` (ask
`https://d8.ie` for the public paths). The origin re-renders itself every minute and immediately after a publish, a
rollback or a rename.

`ship.bat` is the only supported way to move the origin. Do not point a new hostname at it without a database, a CSRF
key, TLS, Cloudflare's proxy ranges in `trusted_proxies`, and the deploy gate's evidence.

## Checks and drills

- `build.bat` - `cargo build --workspace`
- `test.bat` - `cargo test --workspace` (database tests need `TEST_POSTGRES_URL`; a disposable cluster is
  `bash scripts/local_postgres.sh`, then `export TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55435/decay_test`)
- `check.bat` - format check, `cargo check`, Clippy with warnings denied
- `node --test deploy/cloudflare/worker/test/index.test.js` - the Worker's own tests against a real rendered capture
- `scripts/check_claims.py` - verifies every measured claim has a log whose header names the phase and revision
- drills: `edge_offline_drill.py` (public paths with the origin stopped), `site_publish_drill.py` (publish to the public
  page), `account_lifecycle_drill.py`, `publish_origin_drill.py` (ticket, reserve, upload, commit), `rollback_drill.py`,
  `rename_drill.py`, `mcp_drill.py`, `restore_drill.py`

A drill owns its fixture database wherever it can, so it never mutates the live rows. Any drill that does touch live
state restores it in a `finally` and says so in its docstring.

## Workspace

- `spec/` - requirements, budgets and design constraints. Do not raise a budget or waive a requirement in passing.
- `docs/website-directives.md` - the design rules the shell follows.
- `spec/open-decisions.md` - decisions that are still open, with the reason each one is not settled.
- `knowledge.md` - non-obvious traps from earlier work (toolchain paths, asset reloading, local visual checks). Add to it
  in the same change that discovers one.

When code and a document disagree, the code and its evidence win until the document is updated deliberately.

# Cloudflare deployment

Cloudflare is the edge for the Decay website: DNS, TLS, WAF, caching and the static product shell.
The Rust/Axum origin is a separate long-lived process with Postgres.

## What exists now

- Account ID: `1b350116b48c07287b027af86fb3802e`
- Workers subdomain: `kennyrobert2007-g1`
- Pages project: `decay-website` (production branch `main`)
- Live product shell: `https://decay-website.pages.dev/`
- Static copy pages: `deploy/cloudflare/edge/`
- The static tree holds no product catalogue. `/catalog`, `/search`, `/character`, `/friends`, `/listings`,
  `/recent` and `/discover` are proxied to the origin; the old fabricated game, discovery and store pages are
  gone, and their URLs redirect to `/catalog`.
- R2 endpoint: `https://1b350116b48c07287b027af86fb3802e.r2.cloudflarestorage.com`

R2 is enabled. Three Standard buckets exist, all empty at setup time:

| Bucket | Purpose | Public access |
|---|---|---|
| `decay-public` | Release assets, public downloads and docs assets | Disabled; no `r2.dev` URL |
| `decay-private` | User media, uploads, exports, shard census snapshots and temporary work | Permanently private |
| `decay-backups` | Encrypted Postgres, config and audit backups | Permanently private |

`decay-public` is the only bucket that may hold anything today: the rendered capture the
`decay-router` Worker serves (`site/manifest.json` plus content-addressed page objects), written by
`scripts/publish_site.py`. `decay-private` and `decay-backups` carry a zero cap in
`spec/cloudflare.toml`, and the guard refuses an object in either, because the account rows, the
sessions and the dumps live in `E:\Projects\idk\data` on the origin machine. A dump held by the
same vendor that serves the edge is not an off-machine copy.

This is object storage, not a live shard registry. Shard presence stays in the platform directory;
`decay-private/shards/` holds exported census snapshots and expires them after 30 days. Do not
write a heartbeat loop into R2.

R2 is on the `R2 Paid` pay-as-you-go subscription at a `$0` fixed price. That is not a hard cap:
stay inside the free monthly allowance of 10 GB-month Standard storage, 1M Class A operations and
10M Class B operations. Infrequent Access is deliberately unused because it has no free tier and a
30-day minimum. No Workers Paid, Containers, Images, Stream or other paid product is part of this
setup.

There are no DNS zones on the account yet, so there is no custom domain. The Pages project gets
a `*.pages.dev` hostname from Cloudflare. That hostname is the private product host, not a launch.

## Credentials

The local credential file is `.env.cloudflare` at the project root. It is ignored by Git and is
restricted to the current Windows account with an ACL; POSIX mode bits are not reliable here. It is
not read by the website binary and must never be copied into a committed file.

```sh
icacls .env.cloudflare /inheritance:r /grant:r "$(whoami):(F)"
```

```sh
cd website
set -a; . ./.env.cloudflare; set +a
```

## R2 retention

Lifecycle rules are prefix-scoped. The default multipart abort rule remains on every bucket.

| Bucket | Prefix | Expiry |
|---|---|---|
| `decay-public` | `_smoke/` | 1 day |
| `decay-public` | `tmp/` | 7 days |
| `decay-private` | `_smoke/`, `tmp/`, `quarantine/`, `exports/` | 1 or 7 days |
| `decay-private` | `shards/` | 30 days |
| `decay-backups` | `_smoke/`, `tmp/` | 1 or 7 days |
| `decay-backups` | `postgres/` | 30 days |
| `decay-backups` | `config/`, `audit/` | 90 days |

`releases/`, `docs/`, `media/` and `uploads/` have no automatic expiry. They are the durable
paths. Versioning and replication are intentionally not enabled while the account must stay inside
the free allowance; that remains a Phase 2 backup gate. The backup bucket does not yet have a
separate credential set, so do not claim the plan's separate-backup-credential requirement is met.

```sh
npx wrangler r2 bucket list
npx wrangler r2 bucket lifecycle list decay-private
```

## Deploy the product shell

```sh
cd website
scripts/deploy_pages.sh
```

The wrapper runs `scripts/cloudflare_guard.py --local --cloudflare` first. It refuses when R2 has
any object, public `r2.dev` access is enabled, a bucket is missing its retention rules, or a
subscription has a positive fixed price. It then calls `wrangler pages deploy` with the project and
production branch. The edge tree is checked in; no page generator runs in the deploy path, and
`scripts/check_pages.py` checks the files that are actually about to ship.

The fallback is intentionally `noindex, nofollow`, has no JavaScript, no cookies and no
third-party requests. It is the edge rung that stays available when the origin is down. Do not
put fake catalogue data, account UI or unresolved download links on it.

## Router Worker (P2)

`worker/` holds the Worker that will serve the apex once the origin exists. It holds no template: it reads one map
object, caches it for 60 s, and streams the page object the map names.

```sh
cd website
cargo run -q -p decay-web -- render --out tmp/capture     # 26 objects + site/manifest.json
node --test deploy/cloudflare/worker/test/index.test.js    # the Worker against an in-memory bucket
python scripts/publish_site.py            # render, check the caps, print the plan
python scripts/publish_site.py --apply    # upload, prune stale site/ objects, read the manifest back
```

The manifest contract is `render::Manifest` / `D47`: `version` 1, `fallback` (path `/*`), and `pages` of
`{path, object, status, cache}`. Objects are content-addressed, so re-rendering unchanged pages writes nothing, and
the manifest is written last.

Dynamic paths (`/login`, `/signup`, `/signout`, `/auth/`, `/v1/`, `/admin/`, `/static/`) are proxied to the origin
with `x-decay-edge` and `x-decay-edge-ts`; the signature is HMAC-SHA256 (not the crate's keyed BLAKE3, because WebCrypto has no BLAKE3)
keyed by the base64url-decoded `security.edge_hmac_key`, over the method, the path, the SHA-256 of the body and the
timestamp on separate lines, inside a 60 s window (D4). Both ends must decode the key before signing - signing the
encoded text accepts nothing, and every dynamic request comes back as the origin's unsigned 404. The origin refuses an unsigned dynamic request with 404 when `security.edge_hmac_key` (or
`DECAY_EDGE_HMAC_KEY`) is set, and production refuses to start without it.

`ORIGIN_SECRET` is a Worker secret, never a var in `wrangler.toml`:

```sh
cd website/deploy/cloudflare/worker
npx wrangler secret put ORIGIN_SECRET
```

Routing is deliberately not flipped yet: `d8.ie` and `www.d8.ie` are still the Pages custom domains (D45), and the
`[[routes]]` block in `wrangler.toml` stays commented until the origin answers.

The zone routes are account configuration, not a deployment file. `scripts/sync_worker_routes.py --check` reads the
canonical `DYNAMIC_PREFIXES` from `http/edge.rs` and exits non-zero when a prefix has no `d8.ie<prefix>*` route;
`deploy_pages.sh` runs that check before uploading. After adding a dynamic surface, create its route with
`python scripts/sync_worker_routes.py --apply` (Workers Routes edit access), then deploy the Worker with
`npx wrangler deploy` from `worker/`. A route that is missing does not fail the upload; it silently falls through to
Pages and answers the static 404, which is why the check is part of the static deploy.

## Discord sign-in

The button on `/login` and `/signup` is the origin's `/auth/discord/start`, so it only works once the origin answers and
the Worker proxies `/auth/` to it. Four things have to exist:

1. A Discord application (Developer Portal -> OAuth2) with the redirect URI `https://d8.ie/auth/discord/callback`, plus
   `http://127.0.0.1:8080/auth/discord/callback` while testing locally. The scope is `identify` only - no email.
2. `[auth.discord]` with `client_id`, `client_secret` and that exact `redirect_uri` in the origin's config. Absent, the
   origin answers `/auth/discord/start` with 503 "not configured" and the page says so.
3. `DECAY_CSRF_KEY`, which signs the ten-minute pending-sign-in cookie (PKCE state and verifier live in it).
4. The Worker routed on `d8.ie` with `ORIGIN` and `ORIGIN_SECRET` set, so `/auth/` reaches the origin instead of the
   static stub under `edge/auth/discord/start/`.

Until all four are true, the static stub is what the button opens. Nothing else in the flow needs writing: the routes,
the code exchange, the `id` lookup and the session are in `routes/discord.rs` and `auth/discord.rs`.

## Running the origin today

`d8.ie` is served by Pages for the static pages and by this checkout's origin for the dynamic ones,
joined by a named Cloudflare Tunnel and the `decay-router` Worker:

1. `cloudflared tunnel run decay-origin` with the token; ingress `origin.d8.ie` -> `http://127.0.0.1:8080`
   and `httpHostHeader: d8.ie`, because the origin's host policy accepts only its `base_url` host.
2. The origin runs with `server.environment = "production"` (HSTS, `upgrade-insecure-requests`, JSON
   logs), `behind_proxy = true` and loopback in `server.trusted_proxies`, since cloudflared is the
   immediate peer. `config/production.example.toml` is the template; secrets stay in the environment
   (`DECAY_DATABASE_URL`, `DECAY_CSRF_KEY`, `DECAY_EDGE_HMAC_KEY`).
3. Worker routes: `/login`, `/login/*`, `/signup`, `/signup/*`, `/signout`, `/signout/*`, `/auth/*`,
   `/v1/*`, `/admin/*`, `/static/*`, `/users/*`, `/settings/*`, `/welcome`, `/catalog/*`, `/search`,
   `/character/*`, `/friends/*`, `/listings`, `/recent`, `/discover/*`. Everything else, including
   `/assets/` and the copy pages, stays on Pages.
4. `ORIGIN` and `ORIGIN_SECRET` on the Worker; `ORIGIN_SECRET` must be the same base64url value as
   `DECAY_EDGE_HMAC_KEY`, because both sides decode it to the 32 bytes they key HMAC-SHA256 with.

Dynamic pages therefore only answer while this machine and the tunnel are up; the static pages do not
depend on either. Nothing here is installed as a Windows service yet, so a reboot stops the dynamic
half until both commands are run again.

## Future origin

The production origin is `config/production.example.toml` plus environment-only secrets. Before
a public hostname points at it:

1. Put the real HTTPS origin in `server.base_url`.
2. Set `DECAY_DATABASE_URL` and `DECAY_CSRF_KEY` in the environment.
3. Put Cloudflare's published egress ranges in `server.trusted_proxies`; never use
   `0.0.0.0/0`.
4. Keep `server.admin_bind` on loopback and publish admin on a separate origin.
5. Run the deploy gate and record the evidence under `tmp/evidence/`.

Cloudflare Workers cannot run the Axum server as it stands. A Workers port is an architecture
change, not a deployment step. Cloudflare Containers can run the binary, but requires Docker,
a Workers paid plan and its own configuration; neither is present in this checkout.

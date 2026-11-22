# Decay website

Server-rendered Rust website for Decay. Edition 2024, MSRV 1.88.

## Run locally

From this directory:

```bat
host.bat
```

That opens the single-run server in a new window. To run it in the current terminal instead:

```bat
cargo run -p decay-web -- serve
```

Auto-restart while editing:

```bat
host-dev.bat
```

or run `scripts\host-dev.bat` directly. `cargo-watch` rebuilds and restarts on changes under `crates/`, `config/`, and `static/`. Install it with `cargo install cargo-watch` if needed.

- Public: `http://127.0.0.1:8080`
- Admin: `http://127.0.0.1:9000`

If startup fails because the address is in use, stop the existing `decay-web` process first.

## Configuration

The default config is `config/development.toml`. It is intentionally strict: unknown keys are rejected. Override it with `--config <path>` or `DECAY_CONFIG`.

Postgres is optional in development and required in production. See `.env.example` for the supported environment variables. Secrets are environment-only; the server never reads `.env` implicitly.

Validate configuration without starting listeners:

```bat
cargo run -p decay-web -- check
```

Apply migrations:

```bat
cargo run -p decay-web -- migrate
```

## Other commands

- `build.bat` - `cargo build --workspace`
- `test.bat` - `cargo test --workspace`
- `check.bat` - format check, `cargo check`, and Clippy with warnings denied

The `.bat` wrappers call `scripts/env.bat`, which points at the local Rust/GNU toolchain paths used on this machine. Adjust that file or invoke `cargo` directly if the paths differ elsewhere.

## Deployment

```bat
ship.bat
```

One command builds the origin, restarts only its process, rebuilds the edge tree, publishes it
through the zero-spend gate, and then checks what `d8.ie` actually serves. `ship.bat origin` and
`ship.bat static` ship one half; `ship.bat status` checks the live site without changing anything.
A failed build puts the previous binary back, so the dynamic pages keep answering.

Cloudflare is the edge and static fallback host. The live fallback is
`https://decay-website.pages.dev/`. The Rust/Axum origin is still a separate long-lived process
with Postgres; it is not deployed by the Pages project. See `AGENTS.md` and
`deploy/cloudflare/README.md` before changing hosting.

## Workspace

- `crates/decay-web` - website library and `decay-web` binary
- `crates/xtask` - repository maintenance commands
- `static/` - CSS, fonts, and other public assets
- `spec/` - requirements, budgets, and design constraints

Site work follows [docs/website-directives.md](docs/website-directives.md) and the constraints in `spec/`.

## Knowledge base

Read [knowledge.md](knowledge.md) before changing the shell, build, or browser verification. It records the
non-obvious traps and decisions from earlier work, including toolchain paths, asset reloading,
and local visual checks.

Add to `knowledge.md` in the same change that solves a new problem. Record only facts that cannot
be inferred from the source tree, and keep entries short enough to scan.

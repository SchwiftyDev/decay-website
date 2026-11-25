#!/usr/bin/env bash
# Deploy the static public face only after the local and Cloudflare zero-spend
# gates pass. This is the supported path; do not call `wrangler pages deploy`
# directly for production.
set -euo pipefail

cd "$(dirname "$0")/.."

set -a
# shellcheck disable=SC1091
. ./.env.cloudflare
set +a

# The pages are rendered, not authored: each fragment under `pages/` contributes its own prose, and the document
# around it comes from the app's templates. The render writes the named stylesheets and the hashed asset generations
# the documents link to, so the tree cannot hold a stylesheet or a font that is a generation behind the page naming
# it. This is what makes a top-bar change in Rust reach the static half in the same deploy instead of never.
"${CARGO:-cargo}" run -q -p decay-web -- pages

"${PYTHON:-python}" scripts/cloudflare_guard.py --local --cloudflare
"${PYTHON:-python}" scripts/check_pages.py
# The Worker is deployed separately; a dynamic prefix with no zone route falls
# through to Pages and 404s, so refuse to publish the static half in that state.
"${PYTHON:-python}" scripts/sync_worker_routes.py --check

exec npx wrangler pages deploy deploy/cloudflare/edge \
  --project-name decay-website \
  --branch main \
  --commit-dirty=true

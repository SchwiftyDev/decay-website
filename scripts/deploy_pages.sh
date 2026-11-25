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

# The edge pages link these stylesheets by name (`/site.css`), so the copy in this tree is the one their readers
# get. Copying from `static/` first is what stops the static half from keeping its own older stylesheet: that is how
# the same control ends up looking styled on `/catalog` and unstyled on `/about`.
for stylesheet in tokens.css site.css focused.css product-theme.css; do
  cp "static/$stylesheet" "deploy/cloudflare/edge/$stylesheet"
done

"${PYTHON:-python}" scripts/cloudflare_guard.py --local --cloudflare
"${PYTHON:-python}" scripts/check_pages.py
# The Worker is deployed separately; a dynamic prefix with no zone route falls
# through to Pages and 404s, so refuse to publish the static half in that state.
"${PYTHON:-python}" scripts/sync_worker_routes.py --check

exec npx wrangler pages deploy deploy/cloudflare/edge \
  --project-name decay-website \
  --branch main \
  --commit-dirty=true

#!/usr/bin/env bash
# Deploy the standalone design host. Kept separate from the main Pages deploy so Design can ship on its own.
set -euo pipefail

cd "$(dirname "$0")/.."

set -a
# shellcheck disable=SC1091
. ./.env.cloudflare
set +a

"${PYTHON:-python}" scripts/build_design.py

exec npx wrangler pages deploy deploy/cloudflare/design \
  --project-name decay-design \
  --branch main \
  --commit-dirty=true

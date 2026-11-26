#!/usr/bin/env bash
# Capture the parameterised surfaces. Each register path keeps its `{param}`; the request carries a
# real value, which the row's reason records so the capture can be repeated.
set -o pipefail
# Without this the shell rewrites `/users/8` into a Windows path before the script sees it, and a
# capture of that path 308s and passes every check while recording the wrong subject.
export MSYS_NO_PATHCONV=1
cd /e/Projects/idk/website || exit 1
PSQL=../data/pgsql/bin/psql.exe
URL="postgres://decay@127.0.0.1:55434/decay_fixture_states"
BASE=http://127.0.0.1:8099
HOST=d8.ie

cap() { python scripts/surface_states.py "$@" --base "$BASE" --host "$HOST" 2>&1 | cut -c1-125; }

for i in $(seq 1 30); do
  c=$(curl -s -o /dev/null -w "%{http_code}" -H "Host: $HOST" --max-time 2 "$BASE/robots.txt")
  [ "$c" = "200" ] && break
  sleep 2
done
echo "origin answers $c"

python scripts/seed_fixture.py --url "$URL" --clean >/dev/null

for state in empty one full; do
  if ! out=$(python scripts/seed_fixture.py --url "$URL" --state "$state"); then
    echo "FAIL seeding $state: $(printf '%s' "$out" | tail -2)"
    exit 1
  fi
  js() { printf '%s' "$out" | python -c "import sys,json;print(json.load(sys.stdin)['$1'])"; }
  h=$(js handle); ck=$(js cookie); asset=$(js asset); exp=$(js experience)
  num=$("$PSQL" -d "$URL" -At -c "select user_number from account where handle='$h'")
  # An empty value here means the shell will rewrite the next argument; stop rather than capture a
  # redirect and call it a page.
  if [ -z "$h" ] || [ -z "$ck" ] || [ -z "$asset" ] || [ -z "$exp" ] || [ -z "$num" ]; then
    echo "FAIL empty fixture value for $state (handle='$h' number='$num' exp='$exp' asset='$asset')"
    exit 1
  fi
  echo "--- $state handle=$h number=$num experience=$exp asset=$asset"
  cap --capture 'users/{id}' "$state" --request-path "/users/$num" --allow-redirect
  cap --capture 'users/{id}/{username}' "$state" --request-path "/users/$num/$h"
  cap --capture 'experiences/{handle}' "$state" --request-path "/experiences/$exp"
  cap --capture 'creators/{handle}/analytics' "$state" --request-path "/creators/$exp/analytics" --cookie="$ck"
  cap --capture 'catalog/{id}' "$state" --request-path "/catalog/$asset"
  cap --capture 'discovery/{section}' "$state" --request-path "/discovery/favourites" --allow-redirect
  if [ "$state" = "one" ]; then
    echo "--- refused and unauthorised, one session"
    cap --capture 'catalog/{id}/wear' refused --post --cookie="$ck" --request-path "/catalog/$asset/wear"
    cap --capture 'experiences/{handle}/play' refused --post --cookie="$ck" --request-path "/experiences/$exp/play"
    cap --capture 'character/revisions/{revision}/restore' refused --post --cookie="$ck" --request-path '/character/revisions/1/restore'
    cap --capture 'character/presets/{id}/apply' refused --post --cookie="$ck" --request-path '/character/presets/00000000-0000-4000-8000-000000000001/apply'
    cap --capture 'character/presets/{id}/delete' refused --post --cookie="$ck" --request-path '/character/presets/00000000-0000-4000-8000-000000000001/delete'
    cap --capture 'creators/{handle}/analytics' unauthorised --request-path "/creators/$exp/analytics"
  fi
done

echo "--- by-design: the game path has no page until the catalogue serves one (D10)"
python scripts/surface_states.py --by-design 'games/{id}' --http 404 \
  --reason 'no game page exists (D10): the route answers the site'"'"'s own 404 deliberately. Measured at /games/1 (2026-11-25); --probe re-measures, so implementing the page fails this row.' 2>&1 | cut -c1-125

echo "--- ledger"
python scripts/surface_states.py --check | cut -c1-160

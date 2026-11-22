#!/usr/bin/env bash
# Start a disposable Postgres for the integration tests.
#
# Uses the official portable Windows build, unpacked into tmp/ (ignored). Nothing
# is installed system-wide. PostgreSQL refuses to run from an elevated shell, so
# the server runs as a local Windows service bound to loopback; `--stop` removes
# the service again.
#
#   bash scripts/local_postgres.sh
#   export TEST_POSTGRES_URL=postgres://decay@127.0.0.1:55434/decay_test
#   cargo test -p decay-web
#   bash scripts/local_postgres.sh --stop
#
# The variable has no DECAY_ prefix on purpose: the server's configuration
# refuses any DECAY_ variable it does not know, and this one only exists for
# tests.
set -euo pipefail
cd "$(dirname "$0")/.."

version="16.4-1"
root="tmp/edb/pgsql"
data="tmp/pgtestdata"
zip="tmp/edb.zip"
# Deliberately not 55434/decaypgtest: that is the machine's real cluster, which
# lives in E:/Projects/idk/data and is driven by data/data.bat. This script must
# never register or drop the service holding live accounts.
port="${DECAY_TEST_PG_PORT:-55435}"
service="${DECAY_TEST_PG_SERVICE:-decaypglocal}"

win() { cygpath -w "$PWD/$1"; }

if [ "${1:-}" = "--stop" ]; then
  sc stop "$service" > /dev/null 2>&1 || true
  "$root/bin/pg_ctl.exe" unregister -N "$service" > /dev/null 2>&1 || true
  echo "stopped and unregistered $service"
  exit 0
fi

if [ ! -x "$root/bin/postgres.exe" ]; then
  mkdir -p tmp/edb
  curl -sSL --max-time 600 -o "$zip" \
    "https://get.enterprisedb.com/postgresql/postgresql-${version}-windows-x64-binaries.zip"
  unzip -q -o "$zip" -d tmp/edb
fi

if [ ! -f "$data/PG_VERSION" ]; then
  mkdir -p "$data"
  "$root/bin/initdb.exe" -D "$(win "$data")" -U decay -A trust -E UTF8 --no-locale
  MSYS_NO_PATHCONV=1 icacls "$(win "$data")" /grant 'SYSTEM:(OI)(CI)F' > /dev/null
fi

if ! sc query "$service" > /dev/null 2>&1; then
  "$root/bin/pg_ctl.exe" register -N "$service" -D "$(win "$data")" \
    -o "-p $port -c listen_addresses=127.0.0.1" -w
fi
for _ in $(seq 1 15); do
  sc query "$service" | grep -q RUNNING && break
  sc start "$service" > /dev/null 2>&1 || true
  sleep 1
done

for _ in $(seq 1 30); do
  "$root/bin/psql.exe" -h 127.0.0.1 -p "$port" -U decay -d postgres -tAc "SELECT 1" \
    > /dev/null 2>&1 && break
  sleep 1
done
"$root/bin/psql.exe" -h 127.0.0.1 -p "$port" -U decay -d postgres -tAc \
  "SELECT 1 FROM pg_database WHERE datname = 'decay_test'" | grep -q 1 \
  || "$root/bin/psql.exe" -h 127.0.0.1 -p "$port" -U decay -d postgres \
    -c "CREATE DATABASE decay_test;"

echo "Postgres is listening on 127.0.0.1:$port (user decay, database decay_test)."
echo "  export TEST_POSTGRES_URL=postgres://decay@127.0.0.1:$port/decay_test"
echo "  cargo test -p decay-web"
echo "Stop and unregister it with: bash scripts/local_postgres.sh --stop"

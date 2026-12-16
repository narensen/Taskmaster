#!/usr/bin/env bash
# Exercise the full setup twice in a temporary, socket-only PostgreSQL cluster.
set -euo pipefail
cd "$(dirname "$0")/../.."
export PATH="$(pg_config --bindir):$PATH"
workdir=$(mktemp -d)
cleanup() {
  if [[ -f "$workdir/db/postmaster.pid" ]]; then
    pg_ctl -D "$workdir/db" stop -m fast >/dev/null
  fi
  rm -rf "$workdir"
}
trap cleanup EXIT
initdb -D "$workdir/db" -A trust --no-locale -E UTF8 >/dev/null
pg_ctl -D "$workdir/db" -o "-k $workdir -c listen_addresses='' -c wal_level=logical" -l "$workdir/log" start
db=(psql -X -q -h "$workdir" -U "$(id -un)" -d postgres -v ON_ERROR_STOP=1)
"${db[@]}" <<'SQL'
create role authenticated;
create schema auth;
create schema extensions;
create extension pgcrypto with schema extensions;
create table auth.users(id uuid primary key);
create function auth.uid() returns uuid language sql stable as $$
  select nullif(current_setting('test.uid',true),'')::uuid
$$;
create schema storage;
create table storage.buckets(id text primary key, name text, public boolean, file_size_limit bigint, allowed_mime_types text[]);
create table storage.objects(bucket_id text, name text);
create publication supabase_realtime;
SQL
for file in supabase/migrations/*.sql supabase/migrations/*.sql supabase/tests/phone_pairing.sql; do
  "${db[@]}" -f "$file"
done
echo "Phone pairing tests passed"

#!/usr/bin/env bash
# snapdiff.sh DB OUT: one "table|id|md5" line per row of every public table
# (tables without an id column: "table||md5")
db=$1; out=$2
q() { docker exec canvas-lms-postgres-1 psql -U postgres -d "$db" -At -c "$1"; }
: > "$out"
q "SELECT c.relname, EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid AND a.attname = 'id') FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
   WHERE n.nspname = 'public' AND c.relkind IN ('r','p') AND NOT c.relispartition ORDER BY 1" | while IFS='|' read -r t hasid; do
  if [ "$hasid" = t ]; then q "SELECT '$t', id, md5(t::text) FROM public.\"$t\" t"; else q "SELECT '$t', '', md5(t::text) FROM public.\"$t\" t"; fi
done >> "$out" 2>/dev/null
sort -o "$out" "$out"

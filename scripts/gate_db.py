"""Gate 1 DB snapshots, shared by the per-worker diff scripts.

Every dump is limited to the `public` schema. Slot DBs have held *_snap
snapshot schemas of 50-90 GB; a pg_dump of the whole DB pulled them into
memory and systemd-oomd killed gates at 88-94 GB RSS in wave 18.

    snap = gate_db.snapshot(DB)          # seeded rows, empty tables dropped
    gate_db.restore(DB, snap, redis_db)  # back to the seed, redis flushed
    gate_db.tables(gate_db.snapshot(DB)) # {table: (columns, sorted rows)}
"""
import re
import subprocess

PG = "canvas-lms-postgres-1"
REDIS = "canvas-lms-redis-1"
SKIP = ("schema_migrations", "ar_internal_metadata", "switchman_shards")


def pg_dump(db, *args, text=True):
    """pg_dump of DB's `public` schema; ARGS are extra pg_dump flags."""
    return subprocess.check_output(
        ["docker", "exec", PG, "pg_dump", "-U", "postgres", "-d", db, "--schema=public", *args],
        text=text, stderr=subprocess.DEVNULL)


def snapshot(db):
    """Data-only dump with the empty COPY blocks (470+ tables) stripped."""
    raw = pg_dump(db, "--data-only", *[f"--exclude-table=public.{t}" for t in SKIP])
    return re.sub(r'COPY public\.\S+ \([^)]+\) FROM stdin;\n\\\.\n\n?', '', raw)


def restore(db, snap, redis_db=None):
    """Empty every non-empty public table, load SNAP, flush REDIS_DB."""
    skip = ",".join(f"'{t}'" for t in SKIP)
    wipe = (
        "SET session_replication_role = 'replica';\n"
        "DO $$ DECLARE r record; has_rows boolean; BEGIN "
        f"FOR r IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' AND tablename NOT IN ({skip}) LOOP "
        "EXECUTE format('SELECT EXISTS (SELECT 1 FROM public.%I LIMIT 1)', r.tablename) INTO has_rows; "
        "IF has_rows THEN EXECUTE format('DELETE FROM public.%I', r.tablename); END IF; "
        "END LOOP; END $$;\n")
    subprocess.run(
        ["docker", "exec", "-i", PG, "psql", "-U", "postgres", "-d", db, "-q", "-v", "ON_ERROR_STOP=1"],
        input=wipe + snap + "\nSET session_replication_role = 'origin';\n",
        text=True, stdout=subprocess.DEVNULL, check=True)
    if redis_db is not None:
        subprocess.run(["docker", "exec", REDIS, "redis-cli", "-n", str(redis_db), "FLUSHDB"],
                       stdout=subprocess.DEVNULL, check=True)


def tables(raw):
    """A snapshot's rows by table: {table: (column list, sorted rows)}."""
    return {m.group(1): (m.group(2), sorted(m.group(3).splitlines()))
            for m in re.finditer(r'COPY public\.(\S+) \(([^)]+)\) FROM stdin;\n(.*?)\\\.\n', raw, re.S)}

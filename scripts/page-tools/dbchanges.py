"""The rows a request writes: every public table's rows whose xmin is newer
than a mark taken before the request (inserts and updates; Canvas deletes
softly). `mark()` before, `changes(mark)` after: {table: [row dict, ...]}.
`normalize(changes, names)` masks per-server ids (names: {id: "NAME"}),
timestamps and uuids so two servers' writes compare."""
import json, os, re, subprocess

DB = os.environ.get("CANVAS_DB", "canvas_test_3")

def psql(sql):
    r = subprocess.run(["docker", "exec", "-i", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-At", "-v", "ON_ERROR_STOP=1"],
                       input=sql, capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(r.stderr)
    return r.stdout

def mark():
    return int(psql("SELECT txid_current();").strip().splitlines()[-1])

FN = r"""
CREATE OR REPLACE FUNCTION pg_temp.changed(x bigint) RETURNS SETOF jsonb LANGUAGE plpgsql AS $$
DECLARE t text;
BEGIN
  FOR t IN SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
           WHERE n.nspname = 'public' AND c.relkind = 'r' ORDER BY 1 LOOP
    RETURN QUERY EXECUTE format('SELECT jsonb_build_object(''t'', %L, ''r'', to_jsonb(x)) FROM ONLY public.%I x WHERE x.xmin::text::bigint > %s', t, t, x);
  END LOOP;
END $$;
"""

def changes(x, skip=("schema_migrations",)):
    out = {}
    for line in psql(FN + f"SELECT * FROM pg_temp.changed({x});").splitlines():
        if not line.startswith("{"):
            continue
        j = json.loads(line)
        if j["t"] in skip:
            continue
        j["t"] = re.sub(r"^versions_\d+$", "versions", j["t"])
        out.setdefault(j["t"], []).append(j["r"])
    for rows in out.values():
        rows.sort(key=lambda r: r.get("id") or 0)
    return out

TIME = re.compile(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?([+-]\d\d:\d\d|Z)?$")
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")

def normalize(ch, names, mask_cols=()):
    """names: {int id: "NAME"} (both servers' ids map to the same names)."""
    new_ids = {}
    def val(k, v):
        if k in mask_cols:
            return "MASKED"
        if isinstance(v, bool) or v is None:
            return v
        if isinstance(v, int):
            if not (k == "id" or k.endswith("_id") or k.endswith("_ids")):
                return v
            if v in names:
                return names[v]
            if v in new_ids:
                return new_ids[v]
            return v
        if isinstance(v, str):
            if TIME.match(v):
                return "TIME"
            v = UUID.sub("UUID", v)
            for i in sorted(list(names) + list(new_ids), key=lambda i: -len(str(i))):
                if i >= 100:
                    v = re.sub(rf"(?<![\d.]){i}(?!\d)", str(names.get(i) or new_ids[i]), v)
            return v
        if isinstance(v, dict):
            return {kk: val(kk, vv) for kk, vv in v.items()}
        if isinstance(v, list):
            return [val(k, x) for x in v]
        return v
    # new rows' ids, named by table and order
    # rows in content order (Rails inserts some without an ORDER BY), ids ignored
    content = lambda r: json.dumps({k: v for k, v in r.items() if k not in ("id", "created_at", "updated_at", "anonymous_id", "uuid", "lti_context_id", "lti_user_id")}, sort_keys=True, default=str)
    for t, rows in sorted(ch.items()):
        for i, r in enumerate(sorted(rows, key=content)):
            if isinstance(r.get("id"), int) and r["id"] not in names:
                new_ids[r["id"]] = f"{t}#{i}"
    return {t: [{k: val(k, v) for k, v in r.items()} for r in rows] for t, rows in sorted(ch.items())}

def diff(a, b):
    """Readable differences between two normalized change sets (rows
    compared in content order)."""
    import difflib
    key = lambda r: json.dumps({k: v for k, v in r.items() if k != "id"}, sort_keys=True)
    a = {t: sorted(r, key=key) for t, r in a.items()}
    b = {t: sorted(r, key=key) for t, r in b.items()}
    out = []
    for t in sorted(set(a) | set(b)):
        ra, rb = a.get(t, []), b.get(t, [])
        if len(ra) != len(rb):
            out.append(f"{t}: {len(ra)} rows vs {len(rb)}")
            for side, rows in (("rails", ra), ("rust", rb)):
                for r in rows:
                    out.append(f"    {side}: {json.dumps(r, sort_keys=True)[:600]}")
            continue
        for x, y in zip(ra, rb):
            # a row's own id is named by fixture key or insert order; a new id can
            # equal an unrelated fixture id on one side, so only references compare
            for k in sorted((set(x) | set(y)) - {"id"}):
                if isinstance(x.get(k), str) and isinstance(y.get(k), str) and "\n" in x[k] and x[k] != y[k]:
                    out.append(f"{t}.{k}:")
                    out.extend("      " + l for l in difflib.unified_diff(x[k].splitlines(), y[k].splitlines(), lineterm="", n=1))
                elif x.get(k) != y.get(k):
                    out.append(f"{t}.{k}: {json.dumps(x.get(k))[:150]} vs {json.dumps(y.get(k))[:150]}")
    return out

"""Replay generated reads in identical order from the same slot snapshot."""
import argparse
import json
import os
import re
from pathlib import Path

from generate import argument_variants, generate
from schema import introspect, probe

ROLES = ("admin", "teacher", "student", "observer", "anonymous")
OUT = Path(probe.D)


def cases(schema, pattern, arguments=False):
    generator = argument_variants if arguments else generate
    for name, field, doc in generator(schema, probe.S):
        if pattern and not re.search(pattern, f"{name}.{field}"):
            continue
        for role in ROLES:
            if role == "anonymous":
                body = {"operationName": "GetModulesStudentQuery", "query": doc,
                        "variables": {"courseId": str(probe.S["course"])}}
                pid = None
            else:
                body = doc
                pid = probe.S[role + "_pid"]
            yield name, field, role, body, pid


def replay(side, schema, pattern, arguments):
    server = f"canvas-{'rust-' if side == 'rust' else ''}test-server-{probe.SLOT}"
    ip = probe.ip(server)
    if not ip:
        raise RuntimeError(server)
    os.environ["CANVAS_RUST_SERVER_NAME"] = server
    probe.gate_db.restore(probe.DB, probe.snap, probe.REDIS)
    probe.psql(f"""UPDATE courses SET is_public=true WHERE id={probe.S['course']};
        INSERT INTO feature_flags (context_type,context_id,feature,state,created_at,updated_at)
        VALUES ('Account',{probe.S['root']},'graphql_persisted_queries','on',
                '{probe.NOW}','{probe.NOW}');""")
    with (OUT / f"{side}.jsonl").open("w", buffering=1) as out:
        for name, field, role, doc, pid in cases(schema, pattern, arguments):
            status, body, headers = probe.send(ip, pid, doc, {})
            if not status or (side == "rust" and not probe.rust_served(headers)):
                raise RuntimeError((side, name, field, role, status, body[:150]))
            print(json.dumps([name, field, role, status, body, doc]), file=out)
    (OUT / f"{side}.sql").write_text(probe.gate_db.snapshot(probe.DB))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--side", choices=["rails", "rust", "both"], default="both")
    parser.add_argument("--filter", help="regex on Type.field")
    parser.add_argument("--arguments", action="store_true", help="only course argument variants")
    args = parser.parse_args()
    path = OUT / "schema.json"
    if args.side != "rust":
        path.write_text(json.dumps(introspect()))
    for side in ("rails", "rust"):
        if args.side in (side, "both"):
            replay(side, json.loads(path.read_text()), args.filter, args.arguments)

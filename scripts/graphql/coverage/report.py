"""Compare saved responses. Never count missing cases as passing."""
import argparse
from collections import Counter, defaultdict
import json
from itertools import zip_longest

from run import OUT, cases, probe


def reached(data, field):
    if isinstance(data, list):
        return any(reached(item, field) for item in data)
    if not isinstance(data, dict):
        return False
    return field in data or any(reached(item, field) for item in data.values())


def compare(pattern, arguments):
    schema = json.loads((OUT / "schema.json").read_text())
    stats = defaultdict(Counter)
    roles = defaultdict(Counter)
    total = Counter()
    with (OUT / "rails.jsonl").open() as rails, (OUT / "rust.jsonl").open() as rust, \
            (OUT / "differences.jsonl").open("w") as diff:
        for case, left, right in zip_longest(cases(schema, pattern, arguments), rails, rust):
            if not case or not left or not right:
                raise ValueError("incomplete replay or incorrect filter")
            name, field, role, doc, _ = case
            a, b = json.loads(left), json.loads(right)
            if a[5:] != [doc] or b[5:] != [doc] or a[:3] != b[:3] or a[:3] != [name, field, role]:
                raise ValueError(f"case mismatch for {case}")
            same = a[3] == b[3] and probe.norm(a[4]) == probe.norm(b[4])
            result = "same" if same else "error" if b[3] >= 500 else "diff"
            if not same:
                print(json.dumps([name, field, role, doc, a[3:5], b[3:5]]), file=diff)
            counts = stats[name]
            counts[result] += 1
            if field is not None:
                roles[role][result] += 1
            if field is None:
                counts["shape"] += 1
            elif a[3] == 200 and reached(json.loads(a[4]).get("data"), field):
                roles[role]["seen"] += 1
                roles[role]["seen_same"] += same
                counts["seen"] += 1
                counts["anon_seen"] += role == "anonymous"
            if role == "anonymous":
                counts["anon"] += 1
                counts["anon_same"] += same

    if not stats:
        raise ValueError("no matching cases")
    print("# GraphQL field coverage\n")
    print("See the [replay instructions](../scripts/graphql/coverage/README.md) for seed, role and comparison details.\n")
    if roles:
        print("## Read requests by role\n")
        print("| Role | Identical | Differ | Rust error | Identical where Rails returned the key / keys seen |")
        print("|---|---:|---:|---:|---:|")
        for role, c in roles.items():
            print(f"| {role} | {c['same']} | {c['diff']} | {c['error']} | {c['seen_same']} / {c['seen']} |")
        print()
    print("## Requests by type\n")
    print("Each read selects one field per role. Shape rows compare the declared fields of a type with no query path, without running mutations.\n")
    print("Identical includes matching errors, null parents and empty lists. Seen counts read responses containing the selected key in Rails data. Rust error counts differing HTTP 5xx responses. Anonymous counts are subsets.\n")
    print("| Type | Mode | Identical | Differ | Rust error | Seen | Anonymous identical / attempts | Anonymous seen |")
    print("|---|---|---:|---:|---:|---:|---:|---:|")

    def row(name, mode, c):
        print(f"| {name} | {mode} | {c['same']} | {c['diff']} | {c['error']} | {c['seen']} | "
              f"{c['anon_same']} / {c['anon']} | {c['anon_seen']} |")

    for name, counts in sorted(stats.items()):
        total.update(counts)
        row(name, "shape" if counts["shape"] else "read", counts)
    row("Total", "both", total)
    tables = [probe.gate_db.tables((OUT / f"{side}.sql").read_text()) for side in ("rails", "rust")]
    differences = probe.db_diff(*tables)
    (OUT / "db.diff").write_text("\n".join(differences))
    print("\nPublic tables differing after replay with the w30 masks applied — " +
          (", ".join(line.split()[1].rstrip(":") for line in differences) or "none") + ".")
    return bool(total["diff"] or total["error"] or differences)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--filter")
    parser.add_argument("--arguments", action="store_true")
    args = parser.parse_args()
    raise SystemExit(compare(args.filter, args.arguments))

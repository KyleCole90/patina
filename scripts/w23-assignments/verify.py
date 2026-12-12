"""Check timeparse/diff.py output, including its Rust server markers.

An ordinary attachment copied into the annotation folder gets a new random
40-character value in public.attachments.uuid on each server. Check that
column's shape and require all other columns and rows to match.
"""
import ast
import re
import sys


def copy_uuid_only(rails, rust):
    if len(rails) != 1 or len(rust) != 1:
        return False
    a, b = (rows[0].split("\t") for rows in (rails, rust))
    if min(len(a), len(b)) < 9 or a[5:7] != ["application/pdf", "ordinary.pdf"] or a[8] != "ordinary.pdf":
        return False
    if not all(re.fullmatch("[A-Za-z0-9]{40}", row[7]) for row in (a, b)):
        return False
    return a[:7] == b[:7] and a[8:] == b[8:]


def missing_submission_only(rails, rust):
    """Apply timeparse's submissions masks to the embedded submission copies.

    Rails uses the wall clock on insert, so full_rows replaces every timestamp
    on those COPY lines with TS, including the cached due date. Require the
    exact fixture times on the Rust side and one anonymous ID per server.
    """
    if len(rails) != 2 or len(rust) != 2:
        return False

    def normalized(rows):
        ids = [re.findall(r"\\nanonymous_id: ([A-Za-z0-9]{5})\\n", row) for row in rows]
        if len(ids[0]) != 1 or ids[0] != ids[1]:
            raise ValueError("The stream and version must share the submission's anonymous ID")
        return sorted(row.replace(r"\nanonymous_id: " + ids[0][0] + r"\n", r"\nanonymous_id: ANON\n") for row in rows)

    def mask(row):
        return re.sub(r"2026-05-(?:04 12:00:00|01 18:00:00)(?:\.0+)?(?= Z|\t|$)", "TS", row)

    if sum("\tSubmission\t" in row for row in rust) != 2:
        return False
    return normalized(rails) == normalized([mask(row) for row in rust])


def verify(lines):
    cases = {}
    total = None
    for line in lines:
        if line.startswith(("DIFF ", "SAME ")):
            name = line[5:].split(" [", 1)[0]
            if name in cases:
                raise ValueError(f"Repeated case {name}")
            cases[name] = line.startswith("SAME ") and line.rstrip().endswith("[rust]")
        elif line.startswith("   rows differ"):
            same_http = cases[name]
            cases[name] = False
        elif line.startswith("   R only: "):
            rails = ast.literal_eval(line.split("only: ", 1)[1])
        elif line.startswith("   S only: "):
            rust = ast.literal_eval(line.split("only: ", 1)[1])
            if same_http and name.startswith(("annotation ordinary ", "annotation copy group ")):
                cases[name] = copy_uuid_only(rails, rust)
            elif same_http and name == "late missing":
                cases[name] = missing_submission_only(rails, rust)
        elif match := re.fullmatch(r"\d+ of (\d+) identical", line.strip()):
            total = int(match[1])
    if not total or total != len(cases):
        raise ValueError("Missing or incomplete gate output")
    for name, passed in cases.items():
        if not passed:
            print(f"Check {name}")
    print(f"{sum(cases.values())} of {total} matched and served by Rust")
    return all(cases.values())


if __name__ == "__main__":
    sys.exit(0 if verify(sys.stdin) else 1)

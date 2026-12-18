"""Shared helpers for the w31 audit-b case files (exec'd by w30/probe.py)."""
import base64
rel = lambda t, i: base64.b64encode(f"{t}-{i}".encode()).decode()
ROLES = [("teacher", S["teacher_pid"]), ("ta", S["ta_pid"]), ("student", S["student_pid"]),
         ("observer", S["observer_pid"]), ("outsider", S["outsider_pid"]), ("admin", S["admin_pid"]), ("anon", None)]
T, ST, AD = S["teacher_pid"], S["student_pid"], S["admin_pid"]


def sweep(label, d, v, roles=ROLES):
    return [(f"{label}-{w}", d, v, pid) for w, pid in roles]


def bad_ids(label, d, v, key, typ, pid=None):
    """relay, wrong-type relay, garbage and missing values for one id variable."""
    pid = pid or T
    good = str(v[key])
    return [(f"{label}-{key}-{n}", d, {**v, key: x}, pid) for n, x in
            [("relay", rel(typ, good)), ("wrongtype", rel("Foo", good)), ("garbage", "x!"), ("missing", "999999"),
             ("int", int(good) if good.isdigit() else good)]]


def forms(name):
    out = []
    for f in ("plain", "apollo"):
        try:
            out.append((f, UI(name, f)))
        except KeyError:
            pass
    return out


def empties(names):
    return [(f"empty-{n}", UI(n, "plain"), {}, T, "w") for n in names]

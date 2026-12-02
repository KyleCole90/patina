"""Gate 1 runner for the lti-tail2 scripts. Each case runs on Rails with the
"rails" fixture, then on Rust with the "rust" one; compared: status, content
type, Cache-Control, Link, the body, which server answered (served.py), and
the rows each request wrote (dbchanges.py), with per-server ids named after
their fixture keys. A case: (name, method, path, body, token key[, ctype]);
path and body may use the fixture's keys ({course}, {li}, ...) and body may
be a function of the fixture dict."""
import json, os, re, sys, urllib.error, urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import dbchanges as d
from served import rust_served

UUIDISH = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
# ErrorReport: the backtrace is Ruby's; hostname and pid in `data` are the process's
ERROR_MASK = ("backtrace",)
# random per run (rule 3): two Rails runs differ here too
RANDOM = ("anonymous_id", "lti_context_id", "lti_1_1_id", "uuid", "lti_user_id", "next_in_strand")

def mask_error_reports(ch):
    for r in ch.get("error_reports", []):
        if isinstance(r.get("data"), str):
            r["data"] = re.sub(r"(?m)^(hostname|pid): .*$", r"\1: X", r["data"])
            # the Rust proxy adds X-Forwarded-For on the way to Rails
            r["data"] = re.sub(r"(?m)^HTTP_X_FORWARDED_FOR: .*\n", "", r["data"])

def request(base, method, path, body, tok, ctype):
    h = {"Host": "www.example.com", "Accept": "application/json"}
    if tok:
        h["Authorization"] = "Bearer " + tok
    data = None
    if body is not None:
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        h["Content-Type"] = ctype
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(r, timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Content-Type"), r.headers.get("Cache-Control"), r.headers.get("Link"), r.read().decode(), r.headers

def namer(w):
    ints = {v: k.upper() for k, v in w.items() if isinstance(v, int) and not isinstance(v, bool)}
    if "tool" in w:
        ints[-w["tool"]] = "-TOOL"
    strs = {v: k.upper() for k, v in w.items() if isinstance(v, str) and len(v) < 80 and v}
    def text(t):
        res_ids = {w[k]: k.upper() for k in ("res", "xres") if isinstance(w.get(k), int)}
        li_ids = {w[k]: k.upper() for k in ("li", "extra", "unli") if isinstance(w.get(k), int)}
        t = re.sub(r"/results/(\d+)", lambda m: "/results/" + str(res_ids.get(int(m[1]), "R" + m[1])), t)
        t = re.sub(r"/line_items/(\d+)", lambda m: "/line_items/" + str(li_ids.get(int(m[1]), ints.get(int(m[1]), m[1]))), t)
        for v, k in sorted(strs.items(), key=lambda kv: -len(kv[0])):
            t = t.replace(v, k)
        for v in sorted(ints, key=lambda v: -len(str(v))):
            if v >= 100:
                t = re.sub(rf"(?<![\d.\w]){v}(?![\d])", ints[v], t)
        t = re.sub(r"/(progress)/(\d+)", lambda m: f"/{m[1]}/" + str(ints.get(int(m[2]), m[2])), t)
        t = re.sub(r"AGS (rails|rust)\b", "AGS SIDE", t)
        # fixture rows' own timestamps (created on each side at setup)
        t = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"TIME"', t)
        t = re.sub(r"(?m)^(lti_user_id|anonymous_id|lti_context_id|uuid): \S+$", r"\1: RANDOM", t)
        t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z", "TIME", t)
        return re.sub(r"'UUID'", "UUID", UUIDISH.sub("UUID", t))
    return ints, text

def walk(x, f):
    if isinstance(x, str):
        return f(x)
    if isinstance(x, list):
        return [walk(v, f) for v in x]
    if isinstance(x, dict):
        return {k: walk(v, f) for k, v in x.items()}
    return x

def fill(x, w):
    if callable(x):
        return x(w)
    if isinstance(x, str):
        return x.format(**w)
    return x

def run(cases, rails, rust, setup, mask_cols=(), extra_names=None):
    same = 0
    for c in cases:
        name, method, path, body, tok = c[:5]
        ctype = c[5] if len(c) > 5 else "application/json"
        res, writes = [], []
        for base, side in ((rails, "rails"), (rust, "rust")):
            w = setup[side]
            ints, text = namer(w)
            if extra_names:
                ints.update(extra_names(side))
            x = d.mark()
            st, ct, cc, link, b, hdrs = request(base, method, fill(path, w), fill(body, w), w.get(tok, tok) if tok else None, ctype)
            ch = d.changes(x)
            mask_error_reports(ch)
            served = "rust" if side == "rust" and rust_served(hdrs) else ("proxy" if side == "rust" else "rails")
            res.append((st, ct, cc, text(str(link)), text(b)))
            norm = d.normalize(ch, ints, mask_cols=tuple(mask_cols) + ERROR_MASK + RANDOM)
            # new rows' ids in the body, by the name the writes gave them
            names_new = {}
            for tname, rws in sorted(ch.items()):
                for i, r in enumerate(rws):
                    if isinstance(r.get("id"), int) and (r["id"] not in ints or tname == "lti_results"):
                        names_new[r["id"]] = f"{tname}#{i}"
            nbody = re.sub(r"/(line_items|results|progress)/(R?\d+)", lambda m: f"/{m[1]}/" + names_new.get(int(m[2].lstrip("R")), m[2]), res[-1][4])
            res[-1] = res[-1][:4] + (nbody,)
            writes.append(walk(norm, text))
            if side == "rust":
                res_served = served
        if os.environ.get("DUMP_DIR"):
            os.makedirs(os.environ["DUMP_DIR"], exist_ok=True)
            with open(os.path.join(os.environ["DUMP_DIR"], re.sub(r"\W+", "_", name) + ".json"), "w") as f:
                json.dump({"rails": writes[0], "rust": writes[1]}, f, indent=1, sort_keys=True, default=str)
        diffs = d.diff(writes[0], writes[1])
        ok = res[0] == res[1] and not diffs
        same += ok
        print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{res_served}]", name, res[0][4][:120], "| writes:", ",".join(sorted(writes[0])) or "-")
        if res[0] != res[1]:
            print("  rails", res[0])
            print("  rust ", res[1])
        for line in diffs[:int(os.environ.get("DIFF_LINES", "25"))]:
            print("   ", line)
    print(f"{same} of {len(cases)} identical")
    return same == len(cases)

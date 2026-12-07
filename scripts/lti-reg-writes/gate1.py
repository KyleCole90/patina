"""Gate 1 for lti-reg-writes: HTTP + DB row diff (rust/scripts/lti-tail2/gate.py)
per case set. Usage: gate1.py SET RAILS RUST SETUP_JSON (run.sh SET)."""
import json, os, re, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lti-tail2"))
import gate
import dbchanges as d
from served import rust_served


def rename(x, ids):
    """New-row ids inside JSON columns: history diff paths and keys."""
    if isinstance(x, bool):
        return x
    if isinstance(x, int):
        return ids.get(x, x)
    if isinstance(x, str) and re.fullmatch(r"[0-9a-f]{64}", x):
        return "SHA256"
    if isinstance(x, str):
        return re.sub(r"\bat=\d+;", "at=TOKEN;", x)
    if isinstance(x, list):
        return [rename(v, ids) for v in x]
    if isinstance(x, dict):
        return {(ids.get(int(k), k) if isinstance(k, str) and k.isdigit() else k): rename(v, ids) for k, v in x.items()}
    return x


def run(cases, rails, rust, setup):
    """gate.run, but ids of rows a request wrote are named in the body too
    (by table and content order, as dbchanges names them)."""
    same = 0
    for c in cases:
        name, method, path, body, tok = c[:5]
        ctype = c[5] if len(c) > 5 else "application/json"
        res, writes = [], []
        for base, side in ((rails, "rails"), (rust, "rust")):
            w = setup[side]
            ints, text = gate.namer(w)
            x = d.mark()
            st, ct, cc, link, b, hdrs = gate.request(base, method, gate.fill(path, w), gate.fill(body, w), w.get(tok, tok) if tok else None, ctype)
            ch = d.changes(x)
            gate.mask_error_reports(ch)
            if side == "rust":
                served = "rust" if rust_served(hdrs) else "proxy"
            norm = d.normalize(ch, ints, mask_cols=gate.ERROR_MASK + gate.RANDOM + ("lti_guid",))
            content = lambda r: json.dumps({k: v for k, v in r.items() if k not in ("id", "created_at", "updated_at", "anonymous_id", "uuid", "lti_context_id", "lti_user_id")}, sort_keys=True, default=str)
            new_ids = {}
            for t, rws in sorted(ch.items()):
                for i, r in enumerate(sorted(rws, key=content)):
                    if isinstance(r.get("id"), int) and r["id"] not in ints and r["id"] >= 100:
                        new_ids[r["id"]] = f"{t}#{i}"
            # context paths (`a1.a2.c3.`), the opaque deployment id and
            # setup's own controls carry per-side ids
            tb = re.sub(r'"path":"([ac\d.]*)"', lambda m: '"path":"' + re.sub(r"([ac])(\d+)", lambda n: n[1] + ints.get(int(n[2]), n[2]), m[1]) + '"', b)
            tb = re.sub(r'TOOL_?:[0-9a-f]{40}|(?<=:)[0-9a-f]{40}(?=")', "HASH", text(tb))
            for v in sorted(new_ids, key=lambda v: -len(str(v))):
                tb = re.sub(rf"(?<![\d.\w]){v}(?![\d])", new_ids[v], tb)
            # setup's own rows (each table's ids start at a multiple of
            # 100000), once named and new rows are renamed
            tb = re.sub(r'"(\w*id)":([1-9]\d{5})\b', r'"\1":SETUP_ROW', tb)
            tb = re.sub(r'\[([1-9]\d{5})\]|"([1-9]\d{5})":', lambda m: "[SETUP_ROW]" if m[1] else '"SETUP_ROW":', tb)
            # bookmark tokens carry a per-side timestamp and id
            res.append((st, ct, cc, re.sub(r"page=bookmark:[\w-]+", "page=bookmark:TOKEN", text(str(link))), tb))
            writes.append(rename(gate.walk(norm, text), new_ids))
        diffs = d.diff(writes[0], writes[1])
        ok = res[0] == res[1] and not diffs
        same += ok
        print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, res[0][4][:120], "| writes:", ",".join(sorted(writes[0])) or "-")
        if res[0] != res[1]:
            print("  rails", res[0])
            print("  rust ", res[1])
        for line in diffs[:25]:
            print("   ", line)
    print(f"{same} of {len(cases)} identical")
    return same == len(cases)


SET, RAILS, RUST, S = sys.argv[1], sys.argv[2], sys.argv[3], json.loads(sys.argv[4])
# Site Admin's rows are shared: both sides see the same ids
for side in ("rails", "rust"):
    S[side].update({k: v for k, v in S.items() if k not in ("rails", "rust")})
F = "application/x-www-form-urlencoded"
REGS = "/api/v1/accounts/{root}/lti_registrations"
TREGS = "/api/v1/accounts/{troot}/lti_registrations"


def form(t):
    """A form body (gate.py JSON-encodes anything but bytes)."""
    return lambda w: t.format(**w).encode()


DUP = "/check_domain_duplicates"
dup = [
    ("dup", "GET", REGS + DUP + "?domain=dup.lrw.example.com", None, "admin_tok"),
    ("dup upcase strip", "GET", REGS + DUP + "?domain=%20%09DUP.LRW.example.com%20", None, "admin_tok"),
    ("dup other", "GET", REGS + DUP + "?domain=other.lrw.example.com", None, "admin_tok"),
    ("dup none", "GET", REGS + DUP + "?domain=nope.example.com", None, "admin_tok"),
    ("dup blank", "GET", REGS + DUP + "?domain=%20%20", None, "admin_tok"),
    ("dup missing", "GET", REGS + DUP, None, "admin_tok"),
    ("dup templates", "GET", TREGS + DUP + "?domain=dup.lrw.example.com", None, "admin_tok"),
    ("dup teacher", "GET", REGS + DUP + "?domain=dup.lrw.example.com", None, "teacher_tok"),
    ("dup logged out", "GET", REGS + DUP + "?domain=dup.lrw.example.com", None, None),
    ("dup sub-account", "GET", "/api/v1/accounts/{sub}/lti_registrations" + DUP + "?domain=dup.lrw.example.com", None, "admin_tok"),
]

CTL = REGS + "/{reg}/controls"
ctl = [
    ("bulk", "POST", CTL + "/bulk", lambda w: [{"account_id": w["subsub"], "available": False}, {"course_id": w["sub_course"]}], "admin_tok"),
    ("bulk again", "POST", CTL + "/bulk", lambda w: [{"account_id": w["subsub"], "available": False}, {"course_id": w["sub_course"]}], "admin_tok"),
    ("bulk restore deleted", "POST", CTL + "/bulk", lambda w: [{"account_id": str(w["sub2"]), "deployment_id": w["tool"], "available": "false"}], "admin_tok"),
    ("bulk course in subsub", "POST", CTL + "/bulk?comment=hi", lambda w: [{"course_id": w["subsub_course"], "available": True}], "admin_tok"),
    ("bulk other root", "POST", CTL + "/bulk", lambda w: [{"account_id": w["other_sub"]}], "admin_tok"),
    ("bulk bad deployment", "POST", CTL + "/bulk", lambda w: [{"account_id": w["sub"], "deployment_id": 999999999}], "admin_tok"),
    ("bulk missing account", "POST", CTL + "/bulk", lambda w: [{"account_id": 999999999}], "admin_tok"),
    ("bulk empty", "POST", CTL + "/bulk", lambda w: [], "admin_tok"),
    ("bulk object", "POST", CTL + "/bulk", lambda w: {"account_id": w["sub"]}, "admin_tok"),
    ("bulk both", "POST", CTL + "/bulk", lambda w: [{"account_id": w["sub"], "course_id": w["course"]}], "admin_tok"),
    ("bulk neither", "POST", CTL + "/bulk", lambda w: [{"available": True}], "admin_tok"),
    ("bulk dup", "POST", CTL + "/bulk", lambda w: [{"account_id": w["sub"]}, {"account_id": w["sub"]}], "admin_tok"),
    ("bulk too many", "POST", CTL + "/bulk", lambda w: [{"account_id": w["sub"]}] * 101, "admin_tok"),
    ("bulk missing reg", "POST", "/api/v1/accounts/{root}/lti_registrations/999999999/controls/bulk", lambda w: [{"account_id": w["sub"]}], "admin_tok"),
    ("bulk teacher", "POST", CTL + "/bulk", lambda w: [{"account_id": w["sub"]}], "teacher_tok"),
    ("bulk logged out", "POST", CTL + "/bulk", lambda w: [{"account_id": w["sub"]}], None),
    ("controls after", "GET", CTL, None, "admin_tok"),
]

ctlc = [
    ("create course (anchor)", "POST", CTL, lambda w: {"course_id": w["sub3_course"], "available": False, "comment": "c"}, "admin_tok"),
    ("create account", "POST", CTL, form("account_id={sub4}"), "admin_tok", F),
    ("create restore deleted", "POST", CTL, lambda w: {"account_id": str(w["sub2"]), "deployment_id": w["tool"]}, "admin_tok"),
    ("create again", "POST", CTL, form("account_id={sub4}"), "admin_tok", F),
    ("create string deployment", "POST", CTL, lambda w: {"course_id": w["sub4_course"], "deployment_id": str(w["tool"])}, "admin_tok"),
    ("create account int", "POST", CTL, lambda w: {"account_id": w["sub4"], "available": "false"}, "admin_tok"),
    ("create account int again", "POST", CTL, lambda w: {"account_id": w["sub4"]}, "admin_tok"),
    ("create neither", "POST", CTL, lambda w: {"available": True}, "admin_tok"),
    ("create both", "POST", CTL, lambda w: {"account_id": w["sub"], "course_id": w["course"]}, "admin_tok"),
    ("create other root", "POST", CTL, lambda w: {"account_id": w["other_sub"]}, "admin_tok"),
    ("create missing course", "POST", CTL, lambda w: {"course_id": 999999999}, "admin_tok"),
    ("create missing deployment", "POST", CTL, lambda w: {"account_id": w["sub"], "deployment_id": 999999999}, "admin_tok"),
    ("create missing reg", "POST", "/api/v1/accounts/{root}/lti_registrations/999999999/controls", lambda w: {"account_id": w["sub"]}, "admin_tok"),
    ("create teacher", "POST", CTL, lambda w: {"account_id": w["sub"]}, "teacher_tok"),
    ("create logged out", "POST", CTL, lambda w: {"account_id": w["sub"]}, None),
    ("controls after create", "GET", CTL, None, "admin_tok"),
]

DEP = REGS + "/{reg}/deployments"
dep = [
    ("destroy teacher", "DELETE", DEP + "/{tool}", None, "teacher_tok"),
    ("destroy logged out", "DELETE", DEP + "/{tool}", None, None),
    ("destroy sub-account", "DELETE", "/api/v1/accounts/{sub}/lti_registrations/{reg}/deployments/{tool}", None, "admin_tok"),
    ("destroy wrong reg", "DELETE", REGS + "/{reg2}/deployments/{tool}", None, "admin_tok"),
    ("destroy missing", "DELETE", DEP + "/999999999", None, "admin_tok"),
    ("destroy missing reg", "DELETE", REGS + "/999999999/deployments/{tool}", None, "admin_tok"),
    ("destroy", "DELETE", DEP + "/{tool}", None, "admin_tok"),
    ("destroy again", "DELETE", DEP + "/{tool}", None, "admin_tok"),
    ("destroy reg2", "DELETE", REGS + "/{reg2}/deployments/{tool2}", None, "admin_tok"),
    ("controls after destroy", "GET", REGS + "/{reg}/controls", None, "admin_tok"),
]

OVH = REGS + "/{reg}/overlay_history"
ov = [
    ("overlay history", "GET", OVH, None, "admin_tok"),
    ("overlay history limit 1", "GET", OVH + "?limit=1", None, "admin_tok"),
    ("overlay history limit blank", "GET", OVH + "?limit=", None, "admin_tok"),
    ("overlay history limit 0", "GET", OVH + "?limit=0", None, "admin_tok"),
    ("overlay history limit 101", "GET", OVH + "?limit=101", None, "admin_tok"),
    ("overlay history no overlay", "GET", REGS + "/{reg2}/overlay_history", None, "admin_tok"),
    ("overlay history other root", "GET", "/api/v1/accounts/{troot}/lti_registrations/{reg}/overlay_history", None, "admin_tok"),
    ("overlay history missing", "GET", REGS + "/999999999/overlay_history", None, "admin_tok"),
    ("overlay history teacher", "GET", OVH, None, "teacher_tok"),
    ("overlay history logged out", "GET", OVH, None, None),
    ("show with versions", "GET", REGS + "/{reg}?include[]=overlay&include[]=overlay_versions", None, "admin_tok"),
    ("reset teacher", "PUT", REGS + "/{reg}/reset", None, "teacher_tok"),
    ("reset other root", "PUT", "/api/v1/accounts/{troot}/lti_registrations/{reg}/reset", None, "admin_tok"),
    ("reset missing", "PUT", REGS + "/999999999/reset", None, "admin_tok"),
    ("reset", "PUT", REGS + "/{reg}/reset", None, "admin_tok"),
    ("reset again", "PUT", REGS + "/{reg}/reset", None, "admin_tok"),
    ("reset no overlay", "PUT", REGS + "/{reg2}/reset", None, "admin_tok"),
    ("overlay history after reset", "GET", OVH, None, "admin_tok"),
]

HIST = REGS + "/{reg}/history"
hist = [
    ("bulk for history", "POST", CTL + "/bulk", lambda w: [{"account_id": w["subsub"], "available": False}, {"course_id": w["sub_course"]}], "admin_tok"),
    ("create for history", "POST", CTL, lambda w: {"course_id": w["sub3_course"], "available": False, "comment": "c"}, "admin_tok"),
    ("history", "GET", HIST, None, "admin_tok"),
    ("history per_page 1", "GET", HIST + "?per_page=1", None, "admin_tok"),
    ("history templates root", "GET", "/api/v1/accounts/{troot}/lti_registrations/{treg}/history", None, "admin_tok"),
    ("history other root", "GET", "/api/v1/accounts/{troot}/lti_registrations/{reg}/history", None, "admin_tok"),
    ("history missing", "GET", REGS + "/999999999/history", None, "admin_tok"),
    ("history teacher", "GET", HIST, None, "teacher_tok"),
    ("history logged out", "GET", HIST, None, None),
]

sets = {"dup": dup, "ctl": ctl, "ctlc": ctlc, "dep": dep, "ov": ov, "hist": hist}
cases = [c for name in SET.split(",") for c in sets[name]]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)

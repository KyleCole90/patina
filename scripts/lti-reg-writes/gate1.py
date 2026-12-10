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
        # a delayed job's `start_time` argument (`Time.zone.now.to_i`)
        x = re.sub(r"^- 1\d{9}$", "- EPOCH", x, flags=re.M) if "PerformableMethod" in x else x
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
        extra_hdrs = c[6] if len(c) > 6 else None
        res, writes = [], []
        for base, side in ((rails, "rails"), (rust, "rust")):
            w = setup[side]
            shard = setup.get("shard")
            shard = shard if isinstance(shard, int) and not isinstance(shard, bool) else 0
            gid = lambda n: shard * 10_000_000_000_000 + n
            w_ext = dict(w)
            if shard:
                for k, v in list(w.items()):
                    if isinstance(v, int) and not isinstance(v, bool) and k != "shard" and v < 10_000_000_000_000:
                        w_ext[k + "_gid"] = gid(v)
            ints, text = gate.namer(w_ext)
            x = d.mark()
            if extra_hdrs:
                import urllib.error, urllib.request
                class NoRedirect(urllib.request.HTTPRedirectHandler):
                    def redirect_request(self, req, fp, code, msg, headers, newurl):
                        return None
                opener = urllib.request.build_opener(NoRedirect())
                h = {"Host": "www.example.com", "Accept": "application/json", **{k: gate.fill(v, w) for k, v in extra_hdrs.items()}}
                if tok:
                    h["Authorization"] = "Bearer " + w.get(tok, tok)
                b_in = gate.fill(body, w)
                data = None
                if b_in is not None:
                    data = b_in if isinstance(b_in, bytes) else json.dumps(b_in).encode()
                    h["Content-Type"] = ctype
                req_obj = urllib.request.Request(base + gate.fill(path, w), data=data, headers=h, method=method)
                try:
                    rr = opener.open(req_obj, timeout=120)
                except urllib.error.HTTPError as e:
                    rr = e
                st, ct, cc, link, b, hdrs = rr.status, rr.headers.get("Content-Type"), rr.headers.get("Cache-Control"), rr.headers.get("Link"), rr.read().decode(), rr.headers
            else:
                st, ct, cc, link, b, hdrs = gate.request(base, method, gate.fill(path, w), gate.fill(body, w), w.get(tok, tok) if tok else None, ctype)
            ch = d.changes(x)
            gate.mask_error_reports(ch)
            for r in ch.get("error_reports", []):
                if isinstance(r.get("data"), str):
                    # Mime::Type#hash uses Ruby's per-process random SipHash seed
                    r["data"] = re.sub(r"(?m)^  hash: -?\d+$", "  hash: HASH", r["data"])
            if side == "rust":
                served = "rust" if rust_served(hdrs) else "proxy"
            norm = d.normalize(ch, ints, mask_cols=gate.ERROR_MASK + gate.RANDOM + ("lti_guid", "api_key", "identity_hash"))
            content = lambda r: json.dumps({k: v for k, v in r.items() if k not in ("id", "created_at", "updated_at", "anonymous_id", "uuid", "lti_context_id", "lti_user_id", "identity_hash")}, sort_keys=True, default=str)
            new_ids = {}
            for t, rws in sorted(ch.items()):
                for i, r in enumerate(sorted(rws, key=content)):
                    if isinstance(r.get("id"), int) and r["id"] not in ints and r["id"] >= 100:
                        new_ids[r["id"]] = f"{t}#{i}"
                        if shard:
                            new_ids[gid(r["id"])] = f"{t}#{i}"
            # context paths (`a1.a2.c3.`), the opaque deployment id and
            # setup's own controls carry per-side ids
            tb = re.sub(r'"path":"([ac\d.]*)"', lambda m: '"path":"' + re.sub(r"([ac])(\d+)", lambda n: n[1] + ints.get(int(n[2]), n[2]), m[1]) + '"', b)
            tb = re.sub(r'TOOL_?:[0-9a-f]{40}|(?<=:)[0-9a-f]{40}(?=")', "HASH", text(tb))
            tb = re.sub(r'"api_key":"[A-Za-z0-9]+"', '"api_key":"API_KEY"', tb)
            tb = re.sub(r'registration_token=[A-Za-z0-9_.-]+', 'registration_token=JWT', tb)
            tb = re.sub(r'"token":"eyJ[A-Za-z0-9_.-]+"', '"token":"JWT"', tb)
            if w.get("root_host"):
                tb = tb.replace(w["root_host"], "ROOT_HOST")
            for v in sorted(new_ids, key=lambda v: -len(str(v))):
                tb = re.sub(rf"(?<![\d.\w]){v}(?![\d])", new_ids[v], tb)
            # setup's own rows (each table's ids start at a multiple of
            # 100000), once named and new rows are renamed
            tb = re.sub(r'"(\w*id)":([1-9]\d{5})\b', r'"\1":SETUP_ROW', tb)
            tb = re.sub(r'\[([1-9]\d{5})\]|"([1-9]\d{5})":', lambda m: "[SETUP_ROW]" if m[1] else '"SETUP_ROW":', tb)
            loc = hdrs.get("Location")
            if loc:
                if w.get("root_host"):
                    loc = loc.replace(w["root_host"], "ROOT_HOST")
                loc = text(loc)
                for v in sorted(new_ids, key=lambda v: -len(str(v))):
                    loc = re.sub(rf"(?<![\d.\w]){v}(?![\d])", new_ids[v], loc)
            # bookmark tokens carry a per-side timestamp and id
            res.append((st, ct, cc, re.sub(r"page=bookmark:[\w-]+", "page=bookmark:TOKEN", text(str(link))), loc, tb))
            writes.append(rename(gate.walk(norm, text), new_ids))
        diffs = d.diff(writes[0], writes[1])
        ok = res[0] == res[1] and not diffs
        same += ok
        print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, res[0][5][:120], "| writes:", ",".join(sorted(writes[0])) or "-")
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
    ("overlay history limit invalid", "GET", OVH + "?limit=invalid", None, "admin_tok"),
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

VAL = REGS + "/configuration/validate"
LC = {"title": "V", "description": "D", "target_link_uri": "https://v.example.com/launch", "oidc_initiation_url": "https://v.example.com/login",
      "custom_fields": {"a": "b"}, "scopes": ["https://purl.imsglobal.org/spec/lti-ags/scope/score"],
      "extensions": [{"platform": "canvas.instructure.com", "domain": "v.example.com", "privacy_level": "public",
                      "settings": {"text": "S", "icon_url": "https://v.example.com/i.png", "selection_height": 1.5, "course_navigation": {"text": "legacy"},
                                   "placements": [{"placement": "course_navigation", "message_type": "LtiResourceLinkRequest", "enabled": True}]}},
                     {"platform": "vendor.example.com", "settings": {"x": 1, "placements": []}}]}
val = [
    ("validate neither", "POST", VAL, {}, "admin_tok"),
    ("validate both", "POST", VAL, {"lti_configuration": LC, "url": "https://v.example.com/c.json"}, "admin_tok"),
    ("validate config", "POST", VAL, {"lti_configuration": LC}, "admin_tok"),
    ("validate config redirect string", "POST", VAL, {"lti_configuration": dict(LC, redirect_uris="https://v.example.com/r")}, "admin_tok"),
    ("validate config redirect hash", "POST", VAL, {"lti_configuration": dict(LC, redirect_uris={"a": 1})}, "admin_tok"),
    ("validate config no extensions", "POST", VAL, {"lti_configuration": {k: v for k, v in LC.items() if k != "extensions"}}, "admin_tok"),
    ("validate config errors", "POST", VAL, {"lti_configuration": dict(LC, title=None, scopes=["nope"], public_jwk="x")}, "admin_tok"),
    ("validate config form", "POST", VAL, form("lti_configuration[title]=T&lti_configuration[description]=D&lti_configuration[target_link_uri]=x&lti_configuration[oidc_initiation_url]=y&lti_configuration[extensions][][platform]=canvas.instructure.com&lti_configuration[extensions][][settings][placements][][placement]=course_navigation"), "admin_tok", F),
    ("validate config form errors", "POST", VAL, form("lti_configuration[title]=T&lti_configuration[custom_fields]=a&lti_configuration[scopes][]=x"), "admin_tok", F),
    ("validate url unresolvable", "POST", VAL, {"url": "https://nope.invalid/config.json"}, "admin_tok"),
    ("validate url blocked", "POST", VAL, {"url": "http://127.0.0.1:1/config.json"}, "admin_tok"),
    ("validate teacher", "POST", VAL, {"lti_configuration": LC}, "teacher_tok"),
    ("validate logged out", "POST", VAL, {"lti_configuration": LC}, None),
    ("validate sub-account", "POST", "/api/v1/accounts/{sub}/lti_registrations/configuration/validate", {"lti_configuration": LC}, "admin_tok"),
]

UR = REGS + "/{ims_reg}/update_requests/{ims_ur}"
ur = [
    ("ur show ims", "GET", UR, None, "admin_tok"),
    ("ur show manual", "GET", REGS + "/{reg}/update_requests/{manual_ur}", None, "admin_tok"),
    ("ur show wrong reg", "GET", REGS + "/{reg}/update_requests/{ims_ur}", None, "admin_tok"),
    ("ur show missing", "GET", REGS + "/{reg}/update_requests/999999999", None, "admin_tok"),
    ("ur show missing reg", "GET", REGS + "/999999999/update_requests/{ims_ur}", None, "admin_tok"),
    ("ur show other root", "GET", "/api/v1/accounts/{troot}/lti_registrations/{ims_reg}/update_requests/{ims_ur}", None, "admin_tok"),
    ("ur show teacher", "GET", UR, None, "teacher_tok"),
    ("ur show logged out", "GET", UR, None, None),
    ("ur show sub-account", "GET", "/api/v1/accounts/{sub}/lti_registrations/{ims_reg}/update_requests/{ims_ur}", None, "admin_tok"),
    ("ur latest ims", "GET", REGS + "/{ims_reg}/latest_update_request", None, "admin_tok"),
    ("ur latest manual", "GET", REGS + "/{reg}/latest_update_request", None, "admin_tok"),
    ("ur latest none", "GET", REGS + "/{reg2}/latest_update_request", None, "admin_tok"),
    ("ur latest other root", "GET", "/api/v1/accounts/{troot}/lti_registrations/{reg}/latest_update_request", None, "admin_tok"),
    ("ur latest missing", "GET", REGS + "/999999999/latest_update_request", None, "admin_tok"),
]

IC = {"title": "I", "target_link_uri": "https://i.example.com/l", "oidc_initiation_url": "https://i.example.com/o",
      "redirect_uris": ["https://i.example.com/l"], "scopes": [], "placements": [{"placement": "course_navigation"}], "launch_settings": {}}
werr = [
    ("create teacher", "POST", REGS, {"configuration": IC}, "teacher_tok"),
    ("create logged out", "POST", REGS, {"configuration": IC}, None),
    ("create sub-account", "POST", "/api/v1/accounts/{sub}/lti_registrations", {"configuration": IC}, "admin_tok"),
    ("create allow", "POST", REGS, {"configuration": IC, "workflow_state": "allow"}, "admin_tok"),
    ("create bogus state", "POST", REGS, {"configuration": IC, "workflow_state": "bogus"}, "admin_tok"),
    ("create config string", "POST", REGS, {"configuration": "x"}, "admin_tok"),
    ("create overlay list", "POST", REGS, {"configuration": IC, "overlay": [1]}, "admin_tok"),
    ("create config errors", "POST", REGS, {"configuration": dict(IC, title=3, redirect_uris=[]), "overlay": {"placements": {"nope": {}}}}, "admin_tok"),
    ("create ext errors", "POST", REGS, {"configuration": {"title": "x", "extensions": [{"platform": "canvas.instructure.com"}]}}, "admin_tok"),
    ("create no config", "POST", REGS, {"name": "x"}, "admin_tok"),
    ("create config empty", "POST", REGS, {"configuration": {}}, "admin_tok"),
    ("update missing", "PUT", REGS + "/999999999", {"name": "x"}, "admin_tok"),
    ("update other root", "PUT", "/api/v1/accounts/{troot}/lti_registrations/{reg}", {"name": "x"}, "admin_tok"),
    ("update teacher", "PUT", REGS + "/{reg}", {"name": "x"}, "teacher_tok"),
    ("update sub-account", "PUT", "/api/v1/accounts/{sub}/lti_registrations/{reg}", {"name": "x"}, "admin_tok"),
    ("update ims config", "PUT", REGS + "/{ims_reg}", {"configuration": IC}, "admin_tok"),
    ("update allow", "PUT", REGS + "/{reg}", {"workflow_state": "allow"}, "admin_tok"),
    ("update config errors", "PUT", REGS + "/{reg}", {"configuration": {"title": 1}}, "admin_tok"),
    ("destroy missing", "DELETE", REGS + "/999999999", None, "admin_tok"),
    ("destroy other root", "DELETE", "/api/v1/accounts/{troot}/lti_registrations/{reg}", None, "admin_tok"),
    ("destroy teacher", "DELETE", REGS + "/{reg}", None, "teacher_tok"),
    ("bind off template", "POST", REGS + "/{sa_off}/bind", {"workflow_state": "on"}, "admin_tok"),
    ("bind dynamic", "POST", REGS + "/{ims_reg}/bind", {"workflow_state": "off"}, "admin_tok"),
    ("bind missing", "POST", REGS + "/999999999/bind", {"workflow_state": "on"}, "admin_tok"),
    ("bind other root", "POST", "/api/v1/accounts/{troot}/lti_registrations/{reg}/bind", {"workflow_state": "on"}, "admin_tok"),
    ("bind teacher", "POST", REGS + "/{sa_on}/bind", {"workflow_state": "on"}, "teacher_tok"),
    ("bind allow", "POST", REGS + "/{sa_on}/bind", {"workflow_state": "allow"}, "admin_tok"),
    ("unbind own", "DELETE", REGS + "/{reg}/bind", None, "admin_tok"),
    ("unbind no binding", "DELETE", REGS + "/{sa_off}/bind", None, "admin_tok"),
    ("unbind missing", "DELETE", REGS + "/999999999/bind", None, "admin_tok"),
    ("unbind teacher", "DELETE", REGS + "/{sa_on}/bind", None, "teacher_tok"),
    ("unbind logged out", "DELETE", REGS + "/{sa_on}/bind", None, None),
    ("install off template", "POST", REGS + "/{sa_off}/install_from_template", {}, "admin_tok"),
    ("install dynamic", "POST", REGS + "/{ims_reg}/install_from_template", {}, "admin_tok"),
    ("install missing", "POST", REGS + "/999999999/install_from_template", {}, "admin_tok"),
    ("install sub-account", "POST", "/api/v1/accounts/{sub}/lti_registrations/{sa_on}/install_from_template", {}, "admin_tok"),
    ("apply no accepted", "PUT", UR + "/apply", {}, "admin_tok"),
    ("apply accepted request", "PUT", REGS + "/{reg}/update_requests/{manual_ur}/apply", {"accepted": False}, "admin_tok"),
    ("apply other root", "PUT", "/api/v1/accounts/{troot}/lti_registrations/{ims_reg}/update_requests/{ims_ur}/apply", {"accepted": False}, "admin_tok"),
    ("apply teacher", "PUT", UR + "/apply", {"accepted": False}, "teacher_tok"),
    ("apply reject", "PUT", UR + "/apply", {"accepted": False}, "admin_tok"),
    ("apply reject again", "PUT", UR + "/apply", {"accepted": False}, "admin_tok"),
    ("ur show after reject", "GET", UR, None, "admin_tok"),
]

lst = [
    ("list", "GET", REGS, None, "admin_tok"),
    ("list name asc", "GET", REGS + "?sort=name&dir=asc", None, "admin_tok"),
    ("list on", "GET", REGS + "?sort=on", None, "admin_tok"),
    ("list updated_by", "GET", REGS + "?sort=installed_by&dir=asc", None, "admin_tok"),
    ("list overlay", "GET", REGS + "?include[]=overlay&include[]=overlay_versions", None, "admin_tok"),
    ("list query", "GET", REGS + "?query=lrw%20sa", None, "admin_tok"),
    ("list per_page", "GET", REGS + "?per_page=2&page=2", None, "admin_tok"),
    ("show sa on", "GET", REGS + "/{sa_on}?include[]=overlay", None, "admin_tok"),
    ("show sa allow", "GET", REGS + "/{sa_allow}?include[]=overlay&include[]=overlaid_configuration", None, "admin_tok"),
    ("show sa off", "GET", REGS + "/{sa_off}", None, "admin_tok"),
    ("by client id sa", "GET", "/api/v1/accounts/{root}/lti_registration_by_client_id/{sa_allow_key}", None, "admin_tok"),
    ("overlay history sa", "GET", REGS + "/{sa_on}/overlay_history", None, "admin_tok"),
]

# UNBIND=1: root and troot each hold a local copy of the allowed template
unb = [
    ("unbind teacher", "DELETE", REGS + "/{sa_allow}/bind", None, "teacher_tok"),
    ("unbind sub-account", "DELETE", "/api/v1/accounts/{sub}/lti_registrations/{sa_allow}/bind", None, "admin_tok"),
    ("unbind local copy", "DELETE", REGS + "/{sa_allow}/bind", None, "admin_tok"),
    ("unbind again", "DELETE", REGS + "/{sa_allow}/bind", None, "admin_tok"),
    ("unbind templates on", "DELETE", TREGS + "/{sa_allow}/bind", None, "admin_tok"),
    ("show after unbind", "GET", REGS + "/{sa_allow}?include[]=overlay", None, "admin_tok"),
    ("list after unbind", "GET", TREGS, None, "admin_tok"),
    # `ContextExternalTool#destroy` from the external tools API
    ("tool destroy teacher", "DELETE", "/api/v1/accounts/{root}/external_tools/{tool}", None, "teacher_tok"),
    ("tool destroy", "DELETE", "/api/v1/accounts/{root}/external_tools/{tool}", None, "admin_tok"),
    ("tool destroy again", "DELETE", "/api/v1/accounts/{root}/external_tools/{tool}", None, "admin_tok"),
    ("tool destroy templates on", "DELETE", "/api/v1/accounts/{troot}/external_tools/{ttool}", None, "admin_tok"),
]

w21b1 = [
    ("ur show post override", "POST", UR, {}, "admin_tok", "application/json", {"X-Http-Method-Override": "GET"}),
    ("ur show post override missing", "POST", REGS + "/{reg}/update_requests/999999999", {}, "admin_tok", "application/json", {"X-Http-Method-Override": "GET"}),
    ("ur show post override teacher", "POST", UR, {}, "teacher_tok", "application/json", {"X-Http-Method-Override": "GET"}),
    ("ur show post override logged out", "POST", UR, {}, None, "application/json", {"X-Http-Method-Override": "GET"}),
    ("list ties on", "GET", REGS + "?sort=on&dir=asc", None, "admin_tok"),
    ("list ties lti_version", "GET", REGS + "?sort=lti_version&dir=desc", None, "admin_tok"),
    ("list ties status", "GET", REGS + "?sort=status&dir=desc", None, "admin_tok"),
    ("list templates status", "GET", TREGS + "?sort=status&dir=desc", None, "admin_tok"),
    ("list templates lti_version", "GET", TREGS + "?sort=lti_version", None, "admin_tok"),
    ("list templates on", "GET", TREGS + "?sort=on", None, "admin_tok"),
    ("ctl create other root account", "POST", CTL, lambda w: {"account_id": w["troot"]}, "admin_tok"),
    ("ctl bulk other root account", "POST", CTL + "/bulk", lambda w: [{"account_id": w["troot"]}], "admin_tok"),
    ("ctl create both", "POST", CTL, lambda w: {"account_id": w["sub"], "course_id": w["course"]}, "admin_tok"),
    ("ctl create both outside", "POST", CTL, lambda w: {"account_id": w["other_sub"], "course_id": w["course"]}, "admin_tok"),
    ("ctl update missing available", "PUT", CTL + "/999999999", {"not_available": True}, "admin_tok"),
    ("ctl update blank available", "PUT", CTL + "/999999999", {"available": ""}, "admin_tok"),
]

CREATE_IC = {
    "title": "W21 Created",
    "description": "Created by w21b2",
    "target_link_uri": "https://w21.example.com/launch",
    "oidc_initiation_url": "https://w21.example.com/oidc",
    "public_jwk_url": "https://w21.example.com/jwks",
    "redirect_uris": ["https://w21.example.com/launch"],
    "domain": "w21.example.com",
    "privacy_level": "public",
    "scopes": ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem"],
    "custom_fields": {"k": "v"},
    "launch_settings": {"text": "W21", "icon_url": "https://w21.example.com/i.png"},
    "placements": [{"placement": "course_navigation", "message_type": "LtiResourceLinkRequest", "enabled": True}],
}
CREATE_LC = dict(LC, public_jwk_url="https://v.example.com/jwks")

w21b2 = [
    # deployments#create
    ("dep create root", "POST", DEP, {}, "admin_tok"),
    ("dep create subaccount", "POST", DEP, lambda w: {"for_subaccount_id": w["sub"]}, "admin_tok"),
    ("dep create course", "POST", DEP, lambda w: {"for_course_id": w["course"]}, "admin_tok"),
    ("dep create available false", "POST", DEP, {"available": False}, "admin_tok"),
    ("dep create both contexts", "POST", DEP, lambda w: {"for_subaccount_id": w["sub"], "for_course_id": w["course"]}, "admin_tok"),
    ("dep create outside root", "POST", DEP, lambda w: {"for_subaccount_id": w["other_sub"]}, "admin_tok"),
    ("dep create missing reg", "POST", REGS + "/999999999/deployments", {}, "admin_tok"),
    ("dep create teacher", "POST", DEP, {}, "teacher_tok"),
    ("dep create logged out", "POST", DEP, {}, None),
    # create registration
    ("reg create internal", "POST", REGS, {"name": "W21 Reg", "admin_nickname": "W21 Nick", "vendor": "W21V", "description": "desc", "workflow_state": "on", "configuration": CREATE_IC}, "admin_tok"),
    ("reg create external + overlay", "POST", REGS, {"workflow_state": "off", "configuration": CREATE_LC, "overlay": {"title": "Overlaid Title", "disabled_placements": ["course_navigation"]}}, "admin_tok"),
    ("reg create inferred name", "POST", REGS, {"configuration": CREATE_IC}, "admin_tok"),
    ("reg create schemeless redirect_uri", "POST", REGS, {"name": "W21 Schemeless", "configuration": dict(CREATE_IC, redirect_uris=["https://w21.example.com/launch", "anotherredirecturi.com"])}, "admin_tok"),
    # update registration
    ("reg update metadata + comment", "PUT", REGS + "/{reg}", {"name": "Renamed Reg", "admin_nickname": "New Nick", "vendor": "NewV", "comment": "renamed"}, "admin_tok"),
    ("reg update config", "PUT", REGS + "/{reg}", {"configuration": dict(CREATE_IC, title="Updated Title", domain="upd.example.com"), "comment": "cfg edit"}, "admin_tok"),
    ("reg update manual + overlay", "PUT", REGS + "/{reg}", {"overlay": {"title": "Manual Ov", "description": "merged"}, "comment": "ov merge"}, "admin_tok"),
    ("reg update workflow off", "PUT", REGS + "/{reg}", {"workflow_state": "off"}, "admin_tok"),
    ("reg update workflow on", "PUT", REGS + "/{reg}", {"workflow_state": "on"}, "admin_tok"),
    ("reg update ims overlay", "PUT", REGS + "/{ims_reg}", {"overlay": {"title": "IMS Ov", "privacy_level": "name_only"}, "comment": "ims ov"}, "admin_tok"),
    ("reg update ims overlay again", "PUT", REGS + "/{ims_reg}", {"overlay": {"title": "IMS Ov 2", "description": "d2"}}, "admin_tok"),
    # bind + install_from_template
    ("reg bind on", "POST", REGS + "/{sa_allow}/bind", {"workflow_state": "on"}, "admin_tok"),
    ("reg bind off", "POST", REGS + "/{sa_allow}/bind", {"workflow_state": "off"}, "admin_tok"),
    ("reg bind on again", "POST", REGS + "/{sa_allow}/bind", {"workflow_state": "on"}, "admin_tok"),
    ("reg install template", "POST", REGS + "/{sa_on}/install_from_template", {}, "admin_tok"),
    ("reg install template again", "POST", REGS + "/{sa_on}/install_from_template", {}, "admin_tok"),
    ("reg install non-sa template", "POST", REGS + "/{reg}/install_from_template", {}, "admin_tok"),
    # apply update request accepted
    ("ur apply accept", "PUT", UR + "/apply", {"accepted": True, "overlay": {"title": "Applied Ov"}, "comment": "apply it"}, "admin_tok"),
    ("ur show after accept", "GET", UR, None, "admin_tok"),
]

OIDC_VALID = {
    "application_type": "web",
    "grant_types": ["client_credentials", "implicit"],
    "response_types": ["id_token"],
    "redirect_uris": ["https://dr.example.com/launch"],
    "initiate_login_uri": "https://dr.example.com/login",
    "client_name": "DR Gate1 Tool",
    "jwks_uri": "https://dr.example.com/jwks",
    "logo_uri": "https://dr.example.com/logo.png",
    "token_endpoint_auth_method": "private_key_jwt",
    "scope": "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem openid",
    "https://purl.imsglobal.org/spec/lti-tool-configuration": {
        "domain": "dr.example.com",
        "target_link_uri": "https://dr.example.com/launch",
        "description": "DR desc",
        "claims": ["iss", "sub", "name", "email"],
        "messages": [
            {
                "type": "LtiResourceLinkRequest",
                "label": "DR Nav",
                "placements": ["course_navigation"],
            }
        ],
    },
}

TC_SETTINGS = {
    "title": "TC API Tool",
    "description": "TC API desc",
    "target_link_uri": "https://tcapi.example.com/launch",
    "oidc_initiation_url": "https://tcapi.example.com/login",
    "public_jwk_url": "https://tcapi.example.com/jwks",
    "scopes": ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem"],
    "custom_fields": {"existing": "1"},
    "extensions": [
        {
            "platform": "canvas.instructure.com",
            "domain": "tcapi.example.com",
            "privacy_level": "public",
            "settings": {
                "text": "TC API",
                "placements": [
                    {"placement": "course_navigation", "message_type": "LtiResourceLinkRequest"},
                    {"placement": "resource_selection", "message_type": "LtiDeepLinkingRequest"},
                ],
            },
        }
    ],
}

DR_HOST = {"Host": "{root_host}"}

w21b3 = [
    # --- ToolConfigurationsApiController (5 unregistered routes) ---
    ("tc show account manual", "GET", "/api/lti/accounts/{root}/developer_keys/{dk}/tool_configuration", None, "admin_tok"),
    ("tc show course manual", "GET", "/api/lti/courses/{course}/developer_keys/{dk}/tool_configuration", None, "admin_tok"),
    ("tc show account ims", "GET", "/api/lti/accounts/{root}/developer_keys/{ims_dk}/tool_configuration", None, "admin_tok"),
    ("tc show teacher unauth", "GET", "/api/lti/accounts/{root}/developer_keys/{dk}/tool_configuration", None, "teacher_tok"),
    ("tc show missing dk", "GET", "/api/lti/accounts/{root}/developer_keys/999999999/tool_configuration", None, "admin_tok"),
    ("tc show logged out", "GET", "/api/lti/accounts/{root}/developer_keys/{dk}/tool_configuration", None, None),
    ("tc create ok", "POST", "/api/lti/accounts/{root}/developer_keys/tool_configuration", {
        "developer_key": {"name": "TC Created Key", "email": "tc@example.com", "notes": "n1", "test_cluster_only": True, "redirect_uris": "https://tcapi.example.com/r1\nhttps://tcapi.example.com/r2", "scopes": ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem"]},
        "tool_configuration": {"privacy_level": "public", "disabled_placements": ["course_navigation"], "custom_fields": "foo=bar\nbaz=qux", "settings": TC_SETTINGS},
    }, "admin_tok"),
    ("tc create missing settings", "POST", "/api/lti/accounts/{root}/developer_keys/tool_configuration", {"tool_configuration": {}}, "admin_tok"),
    ("tc create missing tc", "POST", "/api/lti/accounts/{root}/developer_keys/tool_configuration", {}, "admin_tok"),
    ("tc create teacher", "POST", "/api/lti/accounts/{root}/developer_keys/tool_configuration", {"tool_configuration": {"settings": TC_SETTINGS}}, "teacher_tok"),
    ("tc create logged out", "POST", "/api/lti/accounts/{root}/developer_keys/tool_configuration", {"tool_configuration": {"settings": TC_SETTINGS}}, None),
    ("tc update ok", "PUT", "/api/lti/developer_keys/{dk}/tool_configuration", {
        "developer_key": {"name": "TC Updated Key", "email": "upd@example.com", "notes": "n2"},
        "tool_configuration": {"privacy_level": "anonymous", "settings": TC_SETTINGS},
        "comment": "tc upd",
    }, "admin_tok"),
    ("tc update teacher", "PUT", "/api/lti/developer_keys/{dk}/tool_configuration", {"tool_configuration": {"settings": TC_SETTINGS}}, "teacher_tok"),
    ("tc update missing", "PUT", "/api/lti/developer_keys/999999999/tool_configuration", {"tool_configuration": {"settings": TC_SETTINGS}}, "admin_tok"),
    ("tc destroy ok", "DELETE", "/api/lti/developer_keys/{dk2}/tool_configuration", None, "admin_tok"),
    ("tc destroy again 404", "DELETE", "/api/lti/developer_keys/{dk2}/tool_configuration", None, "admin_tok"),
    ("tc destroy teacher", "DELETE", "/api/lti/developer_keys/{dk}/tool_configuration", None, "teacher_tok"),

    # --- DynamicRegistrationController (8 gated + 3 unregistered routes) ---
    ("dr registration_token", "GET", "/api/lti/accounts/{root}/registration_token?registration_url=https%3A%2F%2Fdr.example.com%2Freg", None, "admin_tok", "application/json", DR_HOST),
    ("dr show", "GET", "/api/lti/accounts/{root}/registrations/{ims}", None, "admin_tok", "application/json", DR_HOST),
    ("dr show missing", "GET", "/api/lti/accounts/{root}/registrations/999999999", None, "admin_tok", "application/json", DR_HOST),
    ("dr show teacher", "GET", "/api/lti/accounts/{root}/registrations/{ims}", None, "teacher_tok", "application/json", DR_HOST),
    ("dr ims by uuid", "GET", "/api/lti/accounts/{root}/registrations/uuid/{ims_guid}", None, "admin_tok", "application/json", DR_HOST),
    ("dr ims by uuid missing", "GET", "/api/lti/accounts/{root}/registrations/uuid/does-not-exist", None, "admin_tok", "application/json", DR_HOST),
    ("dr lti reg by uuid", "GET", "/api/lti/accounts/{root}/lti_registrations/uuid/{ims_guid}", None, "admin_tok", "application/json", DR_HOST),
    ("dr lti reg by uuid missing", "GET", "/api/lti/accounts/{root}/lti_registrations/uuid/does-not-exist", None, "admin_tok", "application/json", DR_HOST),
    ("dr ur by uuid", "GET", "/api/lti/accounts/{root}/lti_registration_update_request/uuid/{ims_ur_uuid}", None, "admin_tok", "application/json", DR_HOST),
    ("dr ur by uuid missing", "GET", "/api/lti/accounts/{root}/lti_registration_update_request/uuid/123", None, "admin_tok", "application/json", DR_HOST),
    ("dr view redirect", "GET", "/api/lti/accounts/{root}/registrations/{ims}/view", None, "admin_tok", "application/json", DR_HOST),
    ("dr iframe missing url", "GET", "/api/lti/accounts/{root}/dr_iframe", None, "admin_tok", "application/json", DR_HOST),
    ("dr iframe expired", "GET", "/api/lti/accounts/{root}/dr_iframe?url=http%3A%2F%2Ftestexample.com%3Fregistration_token%3D{dr_tok_expired}", None, "admin_tok", "application/json", DR_HOST),
    ("dr iframe other acct", "GET", "/api/lti/accounts/{root}/dr_iframe?url=http%3A%2F%2Ftestexample.com%3Fregistration_token%3D{dr_tok_other_acct}", None, "admin_tok", "application/json", DR_HOST),
    ("dr iframe other user", "GET", "/api/lti/accounts/{root}/dr_iframe?url=http%3A%2F%2Ftestexample.com%3Fregistration_token%3D{dr_tok_other_user}", None, "admin_tok", "application/json", DR_HOST),
    ("dr iframe ok", "GET", "/api/lti/accounts/{root}/dr_iframe?url=http%3A%2F%2Ftestexample.com%3Fregistration_token%3D{dr_tok}", None, "admin_tok", "application/json", DR_HOST),
    ("dr overlay bad", "PUT", "/api/lti/accounts/{root}/registrations/{ims}/overlay", {"extra": 1}, "admin_tok", "application/json", DR_HOST),
    ("dr overlay ok", "PUT", "/api/lti/accounts/{root}/registrations/{ims}/overlay", {"title": "DR Ov Title", "description": "DR Ov Desc", "placements": []}, "admin_tok", "application/json", DR_HOST),
    ("dr show_configuration ok rw", "GET", "/api/lti/registrations/{ims}", None, "adv_tok_rw"),
    ("dr show_configuration ok ro", "GET", "/api/lti/registrations/{ims}", None, "adv_tok_ro"),
    ("dr show_configuration missing tok", "GET", "/api/lti/registrations/{ims}", None, None),
    ("dr show_configuration wrong dk", "GET", "/api/lti/registrations/{ims}", None, "adv_tok_other"),
    ("dr show_configuration bad scope", "GET", "/api/lti/registrations/{ims}", None, "adv_tok_noscope"),
    ("dr create missing jwt", "POST", "/api/lti/registrations", OIDC_VALID, None),
    ("dr create bad claims", "POST", "/api/lti/registrations", OIDC_VALID, "dr_tok_bad_claims"),
    ("dr create invalid schema", "POST", "/api/lti/registrations", {}, "dr_tok"),
    ("dr create ok", "POST", "/api/lti/registrations", OIDC_VALID, "dr_tok"),
    ("dr update ok", "PUT", "/api/lti/registrations/{ims}", OIDC_VALID, "adv_tok_rw"),
    ("dr update ro forbidden", "PUT", "/api/lti/registrations/{ims}", OIDC_VALID, "adv_tok_ro"),
    ("dr update wrong dk", "PUT", "/api/lti/registrations/{ims}", OIDC_VALID, "adv_tok_other"),
    ("dr update invalid schema", "PUT", "/api/lti/registrations/{ims}", {}, "adv_tok_rw"),

    # --- Lti::RegistrationsController#destroy ---
    ("reg destroy manual", "DELETE", "/api/v1/accounts/{root}/lti_registrations/{reg}", None, "admin_tok"),
    ("reg destroy manual again", "DELETE", "/api/v1/accounts/{root}/lti_registrations/{reg}", None, "admin_tok"),
    ("reg destroy ims", "DELETE", "/api/v1/accounts/{root}/lti_registrations/{ims_reg}", None, "admin_tok"),
]

sets = {"w21b3": w21b3, "w21b2": w21b2, "w21b1": w21b1, "unb": unb, "lst": lst, "werr": werr, "val": val, "ur": ur, "dup": dup, "ctl": ctl, "ctlc": ctlc, "dep": dep, "ov": ov, "hist": hist}
cases = [c for name in SET.split(",") for c in sets[name]]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)

"""Gate 1 case sets for lti-routes. Every set has authorized, refused
and logged-out requests."""
from dataclasses import dataclass, field

ER_ROWS = "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
XHR = {"X-Requested-With": "XMLHttpRequest"}


@dataclass
class Case:
    name: str
    path: str
    who: str = None
    method: str = "GET"
    accept: str = "text/html"
    headers: dict = field(default_factory=dict)
    form: dict = None
    json_body: object = None
    write: bool = False
    rows: object = None


SETS = {}


def _files_ctx(s, prefix, own):
    """files#* under one context prefix."""
    out = []
    users = ["teacher", "s1", "outsider", None]
    reads = [f"{prefix}/files", f"{prefix}/files/folder", f"{prefix}/files/folder/a/b", f"{prefix}/files/search",
             f"{prefix}/files/quota", f"{prefix}/files/{own}/edit", f"{prefix}/files/{own}/x/y.txt"]
    for fid in [own, s["c_file"], s["s1_file"], s["del_file"], 999999]:
        reads += [f"{prefix}/files/{fid}", f"{prefix}/files/{fid}/download", f"{prefix}/files/{fid}/download.txt",
                  f"{prefix}/files/{fid}/preview", f"{prefix}/files/{fid}?download=1"]
    for p in reads:
        for who in users:
            out.append(Case(f"f GET {p} {who}", p, who, rows=ER_ROWS))
        out.append(Case(f"f GET {p} s1 json", p, "s1", accept="application/json", rows=ER_ROWS))
        out.append(Case(f"f GET {p} None json", p, None, accept="application/json", rows=ER_ROWS))
    writes = [("POST", f"{prefix}/files/reorder", {"order": str(own)}),
              ("POST", f"{prefix}/files/{own}/inline_view", None),
              ("POST", f"{prefix}/files/{s['c_file']}/inline_view", None),
              ("PUT", f"{prefix}/files/{own}", {"attachment[display_name]": "renamed.txt"}),
              ("PATCH", f"{prefix}/files/{own}", {"attachment[display_name]": "renamed.txt"}),
              ("DELETE", f"{prefix}/files/{own}", None),
              ("DELETE", f"{prefix}/files/{s['c_file']}", None)]
    for verb, p, form in writes:
        for who in users:
            out.append(Case(f"f {verb} {p} {who}", p, who, method=verb, form=form or {}, write=True, rows=ER_ROWS))
        out.append(Case(f"f {verb} {p} s1 json", p, "s1", method=verb, accept="application/json", form=form or {},
                        write=True, rows=ER_ROWS))
    return out


def files(s):
    out = []
    out += _files_ctx(s, f"/assessment_questions/{s['aq']}", s["aq_file"])
    out += _files_ctx(s, "/assessment_questions/999999", s["aq_file"])
    out += _files_ctx(s, f"/quizzes/quiz_submissions/{s['qs']}", s["qs_file"])
    for fid in [s["c_file"], s["s1_file"], s["qs_file"], s["del_file"], 999999]:
        for p in [f"/assignments/{s['asg_open']}/files/{fid}/download", f"/quiz_statistics/1/files/{fid}/download",
                  f"/assignments/1/files/{fid}/download?inline=1"]:
            for who in ["teacher", "s1", "outsider", None]:
                out.append(Case(f"f GET {p} {who}", p, who, rows=ER_ROWS))
            out.append(Case(f"f GET {p} s1 json", p, "s1", accept="application/json", rows=ER_ROWS))
    return out


SETS["files"] = files


def ext_content(s):
    """external_content#cancel, #success, #oembed_retrieve."""
    c, g, r, u = s["course"], s["group"], s["root"], s["s1_id"]
    out = []
    users = ["teacher", "s1", "outsider", None]
    for svc in ["external_tool_dialog", "foo"]:
        for q in ["", "?service=x&parent_frame_context=1"]:
            p = f"/external_content/cancel/{svc}{q}"
            for who in users:
                out.append(Case(f"ec GET {p} {who}", p, who, rows=ER_ROWS))
            out.append(Case(f"ec GET {p} s1 json", p, "s1", accept="application/json", rows=ER_ROWS))
    queries = [
        "",
        "?return_type=lti_launch_url&url=http%3A%2F%2Ftool.example%2Fl&title=T&text=X",
        "?return_type=url&url=http%3A%2F%2Fex.example%2Fa&text=Link",
        "?return_type=oembed&endpoint=http%3A%2F%2Fo.example%2Fe&url=http%3A%2F%2Fo.example%2Fu&oembed_token=tok",
        "?embed_type=link&url=http%3A%2F%2Fex.example%2Fb",
        "?return_type=bogus&url=ex.example%2Fc&lti_msg=hi&lti_errormsg=bad",
        "?return_type=image_url&url=http%3A%2F%2Fex.example%2Fi.png&width=10&height=20&alt=A",
    ]
    prefixes = ["", f"/courses/{c}", f"/groups/{g}", f"/accounts/{r}", f"/users/{u}", "/courses/999999"]
    for pre in prefixes:
        for svc in ["external_tool_dialog", "external_tool_redirect", "foo"]:
            for q in queries:
                p = f"{pre}/external_content/success/{svc}{q}"
                for who in ["teacher", None]:
                    out.append(Case(f"ec GET {p} {who}", p, who, rows=ER_ROWS))
            for idq in ["/5", "/5?lti_version=LTI-1p0&oauth_consumer_key=k&oauth_signature=x"]:
                p = f"{pre}/external_content/success/{svc}{idq}"
                for who in ["teacher", None]:
                    out.append(Case(f"ec GET {p} {who}", p, who, rows=ER_ROWS))
            p = f"{pre}/external_content/success/{svc}"
            for who in ["teacher", None]:
                out.append(Case(f"ec POST {p} {who}", p, who, method="POST", write=True,
                                form={"return_type": "url", "url": "http://ex.example/p", "text": "P"}, rows=ER_ROWS))
                out.append(Case(f"ec POST {p}/7 {who}", p + "/7", who, method="POST", write=True,
                                form={"return_type": "url", "url": "http://ex.example/p"}, rows=ER_ROWS))
    for q in ["", "?url=http%3A%2F%2Fo.example%2Fu&endpoint=http%3A%2F%2Fo.example%2Fe", "?oembed_token=abc"]:
        p = f"/external_content/retrieve/oembed{q}"
        for who in users:
            out.append(Case(f"ec GET {p} {who}", p, who, accept="application/json", rows=ER_ROWS))
        out.append(Case(f"ec GET {p} teacher html", p, "teacher", rows=ER_ROWS))
    return out


SETS["ext_content"] = ext_content


def _lti_ids(s, ctrl):
    ids = {"account_id": s["root"], "current_account_id": s["root"], "registration_id": s["reg"], "course_id": s["course"],
           "group_id": s["group"], "external_tool_id": s["a_tool"], "developer_key_id": s["dk"], "client_id": s["dk_global"],
           "context_external_tool_id": s["t13"], "registration_uuid": "abc", "tool_proxy_id": 1, "resource_link_id": s["rl_uuid"],
           "message_handler_id": 1, "assignment_id": s["asg_open"], "submission_id": 1, "attachment_id": 1, "student_id": s["s1_id"],
           "attempt": 1, "asset_processor_id": 1, "update_request_id": 1, "utid": "x", "deployment_id": s["t13"],
           "tool_consumer_profile_id": "", "id": 1}
    ids["id"] = {"lti/registrations": s["reg"], "lti/context_controls": s["cc"], "lti/deployments": s["t13"],
                 "lti/resource_links": s["rl"], "lti/subscriptions_api": "abc"}.get(ctrl, 1)
    return ids


def lti(s):
    """lti/* routes Rust never registered: who may reach each action."""
    import os, re
    here = os.path.dirname(os.path.abspath(__file__))
    out = []
    for line in open(os.path.join(here, "lti_routes.tsv")):
        verb, path, ca = line.rstrip("\n").split("\t")
        ctrl = ca.split("#")[0]
        ids = _lti_ids(s, ctrl)
        p = re.sub(r"\(/:tool_consumer_profile_id\)", "", path)
        p = re.sub(r":(\w+)", lambda m: str(ids[m.group(1)]), p)
        for who in ["admin", "teacher", "outsider", None]:
            out.append(Case(f"lti {verb} {p} {who}", p, who, method=verb, accept="application/json",
                            write=verb != "GET", json_body={} if verb != "GET" else None, rows=ER_ROWS))
        if verb == "GET":
            out.append(Case(f"lti {verb} {p} admin html", p, "admin", rows=ER_ROWS))
            out.append(Case(f"lti {verb} {p} None html", p, None, rows=ER_ROWS))
        # a missing context: `require_context` runs first
        m = re.match(r"(.*?/(courses|accounts|groups)/):\w+(/.*)", path)
        if m:
            q = re.sub(r"\(/:tool_consumer_profile_id\)", "", m.group(1) + "999999" + m.group(3))
            q = re.sub(r":(\w+)", lambda mm: str(ids[mm.group(1)]), q)
            for who in ["admin", None]:
                out.append(Case(f"lti {verb} {q} {who}", q, who, method=verb, accept="application/json",
                                write=verb != "GET", json_body={} if verb != "GET" else None, rows=ER_ROWS))
    return out


SETS["lti"] = lti


def tools(s):
    """external_tools in groups and accounts outside /api/v1, jwt_token, create_tool_with_verification."""
    c, g, r, at = s["course"], s["group"], s["root"], s["a_tool"]
    out = []
    users = ["admin", "teacher", "s1", "outsider", None]
    reads = [f"/groups/{g}/external_tools/{at}", f"/groups/{g}/external_tools/new", f"/groups/{g}/external_tools/{at}/resource_selection",
             f"/groups/{g}/external_tools/retrieve?url=http%3A%2F%2Ftool.example%2Fa", "/groups/999999/external_tools/5",
             f"/accounts/{r}/external_tools/{at}", f"/accounts/{r}/external_tools/{at}/resource_selection",
             f"/accounts/{r}/external_tools/retrieve?url=http%3A%2F%2Ftool.example%2Fa", "/accounts/999999/external_tools/5",
             f"/api/lti/accounts/{r}/jwt_token?tool_id={at}", "/api/lti/accounts/999999/jwt_token"]
    for p in reads:
        for who in users:
            out.append(Case(f"t GET {p} {who}", p, who, rows=ER_ROWS))
        out.append(Case(f"t GET {p} s1 json", p, "s1", accept="application/json", rows=ER_ROWS))
    writes = [("POST", f"/groups/{g}/external_tools"), ("PUT", f"/groups/{g}/external_tools/{at}"),
              ("DELETE", f"/groups/{g}/external_tools/{at}"), ("POST", f"/groups/{g}/external_tools/{at}/resource_selection"),
              ("POST", f"/accounts/{r}/external_tools/{at}/resource_selection"),
              ("POST", f"/api/v1/courses/{c}/create_tool_with_verification"), ("POST", f"/api/v1/accounts/{r}/create_tool_with_verification"),
              ("POST", "/api/v1/courses/999999/create_tool_with_verification")]
    for verb, p in writes:
        for who in users:
            out.append(Case(f"t {verb} {p} {who} json", p, who, method=verb, accept="application/json", write=True,
                            form={"name": "x"}, rows=ER_ROWS))
            if not p.startswith("/api/"):
                out.append(Case(f"t {verb} {p} {who} html", p, who, method=verb, write=True, form={"name": "x"}, rows=ER_ROWS))
    return out


SETS["tools"] = tools

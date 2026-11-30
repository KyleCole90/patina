#!/usr/bin/env python3
"""Gate 1 (w14 page-shell): sessionless_launch pages when a tool on every
placement (external_tools_api_spec `tool_with_everything`) exists. Setup
via rails runner on the slot's Rails server; comparison from
grading-lti/http_diff_borderless_lti.py."""
import difflib, json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

SLOT = int(sys.argv[1]) if len(sys.argv) > 1 else 4
def ip(n):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", n], text=True).strip()
rails, rust = f"http://{ip(f'canvas-test-server-{SLOT}')}:3000", f"http://{ip(f'canvas-rust-test-server-{SLOT}')}:3000"
SETUP = r"""
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
conn.transaction { conn.execute("SET LOCAL session_replication_role = replica"); dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") } } if dirty.any?
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!; Account.clear_special_account_cache!(force: true)
TOOL_WITH_EVERYTHING
a = Account.default
c = a.courses.create!(name: "SL Course", workflow_state: "available")
mk = ->(n) { u = User.create!(name: n); p = u.pseudonyms.create!(unique_id: "#{n}@example.com", account: a); [u, p] }
t, tp = mk.("sl_teacher"); st, sp = mk.("sl_student"); ad, adp = mk.("sl_admin")
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active")
a.account_users.create!(user: ad)
ct = tool_with_everything(c)
at = tool_with_everything(a, name: "Account Eh")
puts JSON.generate({ course_id: c.id, root_id: a.id, teacher_p: tp.id, student_p: sp.id, admin_p: adp.id, ct: ct.id, at: at.id, curl: ct.url })
""".replace("TOOL_WITH_EVERYTHING", '  def tool_with_everything(context, opts = {})\n    et = context.context_external_tools.new\n    et.name = opts[:name] || "External Tool Eh"\n    et.description = "For testing stuff"\n    et.consumer_key = "oi"\n    et.shared_secret = "hoyt"\n    et.not_selectable = true\n    et.url = "http://www.example.com/ims/lti"\n    et.workflow_state = "public"\n    et.custom_fields = { key1: "val1", key2: "val2" }\n    et.course_navigation = { :url => "http://www.example.com/ims/lti/course", :visibility => "admins", :text => "Course nav", "default" => "disabled" }\n    et.account_navigation = { url: "http://www.example.com/ims/lti/account", text: "Account nav", custom_fields: { "key" => "value" } }\n    et.ActivityAssetProcessor = { url: "http://www.example.com/ims/lti/resource", text: "assignment document processor", display_type: "full_width" }\n    et.ActivityAssetProcessorContribution = { url: "http://www.example.com/ims/lti/resource", text: "discussion document processor", display_type: "full_width" }\n    et.analytics_hub = { url: "http://www.example.com/ims/lti/resource", text: "analytics hub", display_type: "full_width", visibility: "admins" }\n    et.user_navigation = { url: "http://www.example.com/ims/lti/user", text: "User nav" }\n    et.editor_button = { url: "http://www.example.com/ims/lti/editor", icon_url: "/images/delete.png", selection_width: 50, selection_height: 50, text: "editor button" }\n    et.homework_submission = { url: "http://www.example.com/ims/lti/editor", selection_width: 50, selection_height: 50, text: "homework submission" }\n    et.resource_selection = { url: "http://www.example.com/ims/lti/resource", text: "", selection_width: 50, selection_height: 50 }\n    et.migration_selection = { url: "http://www.example.com/ims/lti/resource", text: "migration selection", selection_width: 42, selection_height: 24 }\n    et.course_home_sub_navigation = { url: "http://www.example.com/ims/lti/resource", text: "course home sub navigation", display_type: "full_width", visibility: "admins" }\n    et.course_settings_sub_navigation = { url: "http://www.example.com/ims/lti/resource", text: "course settings sub navigation", display_type: "full_width", visibility: "admins" }\n    et.global_navigation = { url: "http://www.example.com/ims/lti/resource", text: "global navigation", display_type: "full_width", visibility: "admins" }\n    et.top_navigation = { url: "http://www.example.com/ims/lti/resource", text: "top navigation" }\n    et.assignment_menu = { url: "http://www.example.com/ims/lti/resource", text: "assignment menu", display_type: "full_width", visibility: "admins" }\n    et.assignment_index_menu = { url: "http://www.example.com/ims/lti/resource", text: "assignment index menu", display_type: "full_width", visibility: "admins" }\n    et.assignment_group_menu = { url: "http://www.example.com/ims/lti/resource", text: "assignment group menu", display_type: "full_width", visibility: "admins" }\n    et.discussion_topic_menu = { url: "http://www.example.com/ims/lti/resource", text: "discussion topic menu", display_type: "full_width", visibility: "admins" }\n    et.discussion_topic_index_menu = { url: "http://www.example.com/ims/lti/resource", text: "discussion topic index menu", display_type: "full_width", visibility: "admins" }\n    et.file_menu = { url: "http://www.example.com/ims/lti/resource", text: "file menu", display_type: "full_width", visibility: "admins" }\n    et.file_index_menu = { url: "http://www.example.com/ims/lti/resource", text: "file index menu", display_type: "full_width", visibility: "admins" }\n    et.module_menu = { url: "http://www.example.com/ims/lti/resource", text: "module menu", display_type: "full_width", visibility: "admins" }\n    et.module_index_menu = { url: "http://www.example.com/ims/lti/resource", text: "modules index menu", display_type: "full_width", visibility: "admins" }\n    et.module_index_menu_modal = { url: "http://www.example.com/ims/lti/resource", text: "modules index menu (modal)", display_type: "full_width", visibility: "admins" }\n    et.module_group_menu = { url: "http://www.example.com/ims/lti/resource", text: "modules group menu", display_type: "full_width", visibility: "admins" }\n    et.module_menu_modal = { url: "http://www.example.com/ims/lti/resource", text: "modules menu (modal)", display_type: "full_width", visibility: "admins" }\n    et.quiz_menu = { url: "http://www.example.com/ims/lti/resource", text: "quiz menu", display_type: "full_width", visibility: "admins" }\n    et.quiz_index_menu = { url: "http://www.example.com/ims/lti/resource", text: "quiz index menu", display_type: "full_width", visibility: "admins" }\n    et.submission_type_selection = { url: "http://www.example.com/ims/lti/resource", text: "submission type selection", display_type: "full_width", visibility: "admins" }\n    et.wiki_page_menu = { url: "http://www.example.com/ims/lti/resource", text: "wiki page menu", display_type: "full_width", visibility: "admins" }\n    et.wiki_index_menu = { url: "http://www.example.com/ims/lti/resource", text: "wiki index menu", display_type: "full_width", visibility: "admins" }\n    et.student_context_card = { url: "http://www.example.com/ims/lti/resource", text: "context card link", display_type: "full_width", visibility: "admins" }\n    if context.is_a? Course\n      et.course_assignments_menu = { url: "http://www.example.com/ims/lti/resource", text: "course assignments menu" }\n    end\n    et.context_external_tool_placements.new(placement_type: opts[:placement]) if opts[:placement]\n    et.allow_membership_service_access = opts[:allow_membership_service_access] if opts[:allow_membership_service_access]\n    et.conference_selection = { url: "http://www.example.com/ims/lti/conference", icon_url: "/images/delete.png", text: "conference selection" }\n    et.unified_tool_id = "utid_12345"\n    et.message_settings = [{ type: "LtiEulaRequest", enabled: true, target_link_uri: "http://www.example.com/ims/lti/eula" }]\n    et.save!\n    et\n  end\n')
out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", f"canvas-test-server-{SLOT}", "bin/rails", "runner", SETUP], stderr=subprocess.DEVNULL, text=True)
s = json.loads(out.strip().splitlines()[-1])
HEADERS = ["content-type", "location", "cache-control"]
KNOWN_ENV_OMITTED = set()

class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


opener = urllib.request.build_opener(NoRedirect)


def send(base, path, who, accept="text/html"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": accept,
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    try:
        r = opener.open(urllib.request.Request(base + path, headers=h))
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def extract_page(raw: bytes):
    txt = raw.decode("utf-8", errors="replace").replace("&#x2f;", "/")
    env_m = re.search(r"ENV = (\{.*?\});\n", txt)
    env = json.loads(env_m.group(1)) if env_m else None
    if env is not None:
        for k in KNOWN_ENV_OMITTED:
            env.pop(k, None)
        if "LTI_TOOL_FORM_ID" in env:
            assert re.fullmatch(r"\d+", str(env["LTI_TOOL_FORM_ID"])), env["LTI_TOOL_FORM_ID"]
            env["LTI_TOOL_FORM_ID"] = "NUM"
    title_m = re.search(r"<title>(.*?)</title>", txt)
    bundles = re.findall(r"push\('([^']+)'\)", txt)
    has_body_tag = "<body" in txt
    wrapper = re.search(r'<div class="tool_content_wrapper[^>]*>', txt)
    form = re.search(r"<form [^>]*>", txt)
    iframe = re.search(r'<iframe[^>]*class="tool_launch"[^>]*>', txt)
    fwd = 'id="post_message_forwarding"' in txt

    def norm_tag(m):
        if not m:
            return None
        t = " ".join(m.group(0).split()).replace(" >", ">")
        t = re.sub(r'data-tool-wrapper-id="[^"]+"', 'data-tool-wrapper-id="UUID"', t)
        t = re.sub(r"tool_(form|content)_\d+", r"tool_\1_NUM", t)
        return t

    return {
        "title": title_m.group(1) if title_m else None,
        "bundles": bundles,
        "has_body_tag": has_body_tag,
        "has_forwarding_frame": fwd,
        "wrapper": norm_tag(wrapper),
        "form": norm_tag(form),
        "iframe": norm_tag(iframe),
        "env": env,
    }


def compare(label, a, b):
    probs = [f"status {a[0]} vs {b[0]}"] if a[0] != b[0] else []
    for h in HEADERS:
        if a[1].get(h) != b[1].get(h):
            probs.append(f"{h}: {a[1].get(h)!r} vs {b[1].get(h)!r}")
    if a[0] == 200 and b[0] == 200 and "text/html" in a[1].get("content-type", ""):
        pa, pb = extract_page(a[2]), extract_page(b[2])
        for k in ("title", "bundles", "has_body_tag", "has_forwarding_frame", "wrapper", "form", "iframe"):
            if pa[k] != pb[k]:
                probs.append(f"{k}:\n    rails={pa[k]!r}\n    rust ={pb[k]!r}")
        if pa["env"] != pb["env"]:
            ea, eb = pa["env"] or {}, pb["env"] or {}
            for k in sorted(set(ea) | set(eb)):
                if ea.get(k) != eb.get(k):
                    probs.append(f"ENV.{k}: {ea.get(k)!r} vs {eb.get(k)!r}")
    elif a[2] != b[2]:
        diff = list(
            difflib.unified_diff(
                a[2].decode("utf-8", "replace").splitlines(),
                b[2].decode("utf-8", "replace").splitlines(),
                fromfile="rails",
                tofile="rust",
                lineterm="",
                n=1,
            )
        )
        probs.append("body diff:\n" + "\n".join(diff[:30]))
    if probs:
        print(f"DIFF {label}\n  " + "\n  ".join(probs))
        return False
    return True



cid, rid = s["course_id"], s["root_id"]
same = total = 0
for label, gen_path, who in [
    ("course by id teacher", f"/api/v1/courses/{cid}/external_tools/sessionless_launch?id={s['ct']}", "teacher"),
    ("course by id student", f"/api/v1/courses/{cid}/external_tools/sessionless_launch?id={s['ct']}", "student"),
    ("course by url teacher", f"/api/v1/courses/{cid}/external_tools/sessionless_launch?url={urllib.parse.quote(s['curl'])}", "teacher"),
    ("account by id admin", f"/api/v1/accounts/{rid}/external_tools/sessionless_launch?id={s['at']}", "admin"),
    ("account by url admin", f"/api/v1/accounts/{rid}/external_tools/sessionless_launch?url={urllib.parse.quote(s['curl'])}", "admin"),
]:
    total += 1
    r1 = send(rails, gen_path, who, accept="application/json")
    r2 = send(rails, gen_path, who, accept="application/json")
    u1 = urllib.parse.urlparse(json.loads(r1[2])["url"]); u2 = urllib.parse.urlparse(json.loads(r2[2])["url"])
    a = send(rails, u1.path + "?" + u1.query, who)
    b = send(rust, u2.path + "?" + u2.query, who)
    # a session_token URL logs in and redirects to itself without the token
    if a[0] == 302 and b[0] == 302:
        la = urllib.parse.urlparse(a[1]["location"]); lb = urllib.parse.urlparse(b[1]["location"])
        # the locations differ only in each server's own verifier
        if re.sub(r"verifier=[^&]+", "", la.query) != re.sub(r"verifier=[^&]+", "", lb.query) or la.path != lb.path:
            print(f"DIFF {label} redirect {a[1]['location']} vs {b[1]['location']}")
            continue
        a = send(rails, la.path + "?" + la.query, who)
        b = send(rust, lb.path + "?" + lb.query, who)
    if compare(label, a, b):
        same += 1
        print(f"OK   {label} {a[0]}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)

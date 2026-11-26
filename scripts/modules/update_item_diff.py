#!/usr/bin/env python3
"""Parity diff for PUT/POST(_method=put) /courses/:id/modules/items/:id (context_modules#update_item).
Rails writes to courses A/HA (as teacher_a), Rust to courses B/HB (as teacher_b).
Usage: update_item_diff.py RAILS_URL RUST_URL SETUP_JSON"""

import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def send(base, path, pid, form, method="PUT", accept="application/json"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Pseudonym": str(pid),
        "Content-Type": "application/x-www-form-urlencoded",
        "Accept": accept,
    }
    req = urllib.request.Request(
        base + path,
        data=urllib.parse.urlencode(form).encode(),
        headers=h,
        method=method,
    )
    try:
        r = opener.open(req)
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


def norm(o):
    if isinstance(o, dict):
        return {
            k: (
                "<N>"
                if k
                in (
                    "id",
                    "content_id",
                    "context_id",
                    "context_module_id",
                    "context_code",
                    "created_at",
                    "updated_at",
                )
                else norm(v)
            )
            for k, v in o.items()
        }
    if isinstance(o, list):
        return [norm(x) for x in o]
    return o


def norm_html(raw, course_id, user_id):
    text = raw.decode(errors="replace")
    text = re.sub(r'(name="authenticity_token" value=")[^"]*', r"\1<T>", text)
    text = re.sub(r'(<meta name="csrf-token" content=")[^"]*', r"\1<T>", text)
    text = re.sub(r'("AUTHENTICITY_TOKEN":")[^"]*', r"\1<T>", text)
    text = re.sub(r'("(?:request_id|session_id)":")[^"]*', r"\1<R>", text)
    text = re.sub(r"/courses/" + str(course_id) + r"\b", "/courses/<C>", text)
    text = re.sub(r'"course_id":' + str(course_id) + r'\b', '"course_id":<C>', text)
    text = re.sub(r'course_' + str(course_id) + r'\b', 'course_<C>', text)
    text = re.sub(r'"id":"' + str(user_id) + r'"', '"id":"<U>"', text)
    text = re.sub(r'"id":' + str(user_id) + r'\b', '"id":<U>', text)
    text = re.sub(r'user_' + str(user_id) + r'\b', 'user_<U>', text)
    text = re.sub(r'Teacher [AB]', 'Teacher <X>', text)
    text = re.sub(r'Upd (?:Horizon )?[AB]', 'Upd <X>', text)
    text = re.sub(r'error_report_id=[0-9]+', 'error_report_id=<E>', text)
    return text
# who: "teacher" uses teacher_a for Rails, teacher_b for Rust; "student" uses student for both
cases = [
    # Title & indent updates across all item types
    ("std", "t_sub", "teacher", "PUT", {"content_tag[title]": "Sub Renamed", "content_tag[indent]": "2"}),
    ("std", "t_sub", "teacher", "POST", {"_method": "put", "content_tag[title]": "Sub Via Post", "content_tag[indent]": "1"}),
    ("std", "t_att", "teacher", "PUT", {"content_tag[title]": "File Renamed", "content_tag[indent]": "1"}),
    ("std", "t_asg", "teacher", "PUT", {"content_tag[title]": "HW Renamed", "content_tag[indent]": "2"}),
    ("std", "t_asg", "teacher", "PUT", {"content_tag[indent]": "3"}),  # indent-only (no title param)
    ("std", "t_page", "teacher", "PUT", {"content_tag[title]": "Page Renamed!"}),
    ("std", "t_quiz", "teacher", "PUT", {"content_tag[title]": "Quiz Renamed"}),
    ("std", "t_disc", "teacher", "PUT", {"content_tag[title]": "Disc Renamed"}),
    # External URL: title, url, new_tab -> true then false (tests preference toggle both ways)
    ("std", "t_url", "teacher", "PUT", {
        "content_tag[title]": "Link Renamed",
        "content_tag[url]": "https://example.com/two?x=1",
        "content_tag[new_tab]": "1",
        "content_tag[indent]": "1",
    }),
    ("std", "t_url", "teacher", "PUT", {
        "content_tag[title]": "Link Renamed",
        "content_tag[url]": "https://example.com/two?x=1",
        "content_tag[new_tab]": "0",
    }),
    # External tool: same host URL + title + new_tab
    ("std", "t_tool", "teacher", "PUT", {
        "content_tag[title]": "Tool Renamed",
        "content_tag[url]": "http://tool.example.org/b",
        "content_tag[new_tab]": "1",
    }),
    # Horizon course: estimated_duration create, update, delete, and subheader no-op; indent ignored
    ("hor", "t_asg", "teacher", "PUT", {"content_tag[title]": "HW 1", "content_tag[indent]": "2", "content_tag[estimated_duration_minutes]": "15"}),
    ("hor", "t_asg", "teacher", "PUT", {"content_tag[title]": "HW 1", "content_tag[estimated_duration_minutes]": "25"}),
    ("hor", "t_asg", "teacher", "PUT", {"content_tag[title]": "HW 1", "content_tag[estimated_duration_minutes]": "0"}),
    ("hor", "t_page", "teacher", "PUT", {"content_tag[title]": "Page Alpha", "content_tag[estimated_duration_minutes]": "20"}),
    ("hor", "t_quiz", "teacher", "PUT", {"content_tag[title]": "Quiz Alpha", "content_tag[estimated_duration_minutes]": "34"}),
    ("hor", "t_att", "teacher", "PUT", {"content_tag[title]": "f.txt", "content_tag[estimated_duration_minutes]": "45"}),
    ("hor", "t_url", "teacher", "PUT", {"content_tag[title]": "Link 1", "content_tag[url]": "https://example.com/one", "content_tag[estimated_duration_minutes]": "8"}),
    ("hor", "t_sub", "teacher", "PUT", {"content_tag[title]": "Sub 1", "content_tag[estimated_duration_minutes]": "10"}),
    # 404 missing item
    ("std", None, "teacher", "PUT", {"content_tag[title]": "Missing"}),
    # Refused user (student) JSON
    ("std", "t_sub", "student", "PUT", {"content_tag[title]": "Nope"}),
]

same = diffs = 0
for pair, key, who, method, form in cases:
    ca, cb = (s["a"], s["b"]) if pair == "std" else (s["ha"], s["hb"])
    ta = ca[key] if key else 999999
    tb = cb[key] if key else 999999
    pa = s["teacher_a_pid"] if who == "teacher" else s["student_pid"]
    pb = (s["teacher_a_pid"] if key is None else s["teacher_b_pid"]) if who == "teacher" else s["student_pid"]
    cb_req = ca if key is None else cb
    a = send(rails, f"/courses/{ca['course']}/modules/items/{ta}", pa, form, method=method)
    b = send(rust, f"/courses/{cb_req['course']}/modules/items/{tb}", pb, form, method=method)
    try:
        ja, jb = norm(json.loads(a[2])), norm(json.loads(b[2]))
    except ValueError:
        ua = s["teacher_a_id"] if who == "teacher" else s.get("student_id", 0)
        ub = (s["teacher_a_id"] if key is None else s["teacher_b_id"]) if who == "teacher" else s.get("student_id", 0)
        ja, jb = norm_html(a[2], ca["course"], ua), norm_html(b[2], cb_req["course"], ub)
    if a[0] == b[0] and a[1] == b[1] and ja == jb:
        same += 1
    else:
        diffs += 1
        print(f"DIFF {pair}/{key} {who} {method} {form}\n  rails {a[0]} {a[1]} {str(ja)[:1200]}\n  rust  {b[0]} {b[1]} {str(jb)[:1200]}")

# Student HTML refusal
ca, cb = s["a"], s["b"]
a = send(rails, f"/courses/{ca['course']}/modules/items/{ca['t_sub']}", s["student_pid"], {"content_tag[title]": "Nope"}, accept="text/html")
b = send(rust, f"/courses/{cb['course']}/modules/items/{cb['t_sub']}", s["student_pid"], {"content_tag[title]": "Nope"}, accept="text/html")
if a[0] == b[0]:
    same += 1
else:
    diffs += 1
    print(f"DIFF html refusal rails {a[0]} rust {b[0]}")

print(f"update_item responses: {same}/{same + diffs} identical")
sys.exit(1 if diffs else 0)

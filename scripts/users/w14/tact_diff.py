#!/usr/bin/env python3
"""Wave 14: teacher activity message links for names that need escaping.
Fresh setup per side; ids normalized, whitespace collapsed."""
import json, re, sys
sys.path.insert(0, "/usr/src/app/rust/scripts/users/w14")
from common import send, squash
base, S = sys.argv[1].rstrip("/"), json.load(open(sys.argv[2]))
st, ct, body = send(base, "GET", f"/users/{S['teacher_user']}/teacher_activity/course/{S['course']}", S["teacher"], accept="text/html")
m = re.search(r'<div id="content".*?</table>', body, re.S)
main = squash(m.group(0) if m else body)
main = re.sub(r"(course_|user_id=|/users/|/courses/|student_id=|assignment_id=)\d+", r"\1N", main)
links = re.findall(r'href="(/conversations[^"]*)"', body)
links = [re.sub(r"(course_|user_id=)\d+", r"\1N", l) for l in links]
print(json.dumps([["status", [st, ct]], ["links", links], ["content", main]]))

#!/usr/bin/env python3
"""Wave 14 gate 1: POST /api/v1/media_objects (media_objects#create_media_object)
as media_objects_controller_api_spec sends it."""
import json, re, sys, urllib.error, urllib.parse, urllib.request
base, S = sys.argv[1], json.load(open(sys.argv[2]))
def scrub(v, k=None):
    if isinstance(v, dict): return {kk: scrub(x, kk) for kk, x in v.items()}
    if isinstance(v, list): return [scrub(x) for x in v]
    if k in ("id", "user_id", "context_id", "attachment_id", "root_account_id", "created_at", "updated_at", "uuid"): return "X" if v is not None else None
    if isinstance(v, str): return re.sub(r"\d{4,}", "N", v)
    return v
def go(form, who="stu"):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Pseudonym": str(S[who])}
    r = urllib.request.Request(f"{base}/api/v1/media_objects", data=urllib.parse.urlencode(form).encode(), headers=h, method="POST")
    try: r = urllib.request.urlopen(r, timeout=60)
    except urllib.error.HTTPError as e: r = e
    body = r.read().decode()
    try: body = json.loads(body)
    except Exception: body = body[:300]
    return [r.status, scrub(body)]
out = [
    ["create", go({"context_code": f"user_{S['su']}", "id": "new_object", "type": "audio", "title": "title"})],
    ["again same id", go({"context_code": f"user_{S['su']}", "id": "new_object", "type": "audio", "title": "renamed"})],
    ["other user's context", go({"context_code": f"user_{S['other']}", "id": "x2", "type": "video", "title": "t"})],
]
print(json.dumps(out))

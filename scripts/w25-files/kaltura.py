"""Kaltura-configured media paths against fake-kaltura-7 (wave 25)."""
CASES = []
J2 = {"accept": "application/json"}
XJ = {"accept": "application/json", "xhr": True}


def get(name, path, who="teacher", **extra):
    CASES.append((name, "GET", path, who, extra))


def send(name, method, path, who="teacher", data="", **extra):
    CASES.append((name, method, path, who, {"data": data, **extra}))


for who in ("teacher", "student", None):
    send(f"kaltura session api {who}", "POST", "/api/v1/services/kaltura_session", who, accept="application/json")
    send(f"kaltura session upload config {who}", "POST", "/api/v1/services/kaltura_session?include_upload_config=1", who, accept="application/json")
send("comment session", "POST", "/dashboard/comment_session", "teacher", xhr=True, accept="application/json")
for mid in ("e_ready", "e_conv", "e_none", "e_dl", "e_err"):
    get(f"info {mid}", f"/media_objects/{mid}/info", "teacher", **XJ)
    get(f"info html {mid}", f"/media_objects/{mid}/info", "student")
    get(f"iframe {mid}", f"/media_objects_iframe/{mid}", "student")
    get(f"att info {mid}", f"/media_attachments/{S['att_' + mid]}/info", "teacher", **XJ)
    get(f"att iframe {mid}", f"/media_attachments_iframe/{S['att_' + mid]}", "student")
get("iframe bare", "/media_objects_iframe?media_object_id=e_ready", None)
get("iframe logged out", "/media_objects_iframe/e_ready", None)
get("att iframe lone", f"/media_attachments_iframe/{S['att_lone']}", "teacher")
get("att info lone", f"/media_attachments/{S['att_lone']}/info", "teacher", **XJ)
get("att info verifier params", f"/media_attachments/{S['att_e_ready']}/info?location=x&instfs_id=9", "teacher", **XJ)
get("immersive", f"/media_attachments/{S['att_rolling']}/immersive_view", "student")
get("immersive teacher", f"/media_attachments/{S['att_rolling']}/immersive_view", "teacher")
get("index course", f"/api/v1/courses/{S['course']}/media_attachments", "teacher", **J2)
get("index course exclude", f"/api/v1/courses/{S['course']}/media_attachments?exclude[]=sources", "teacher", **J2)
get("index user", "/api/v1/media_attachments", "teacher", **J2)
send("track create mo", "POST", "/media_objects/e_ready/media_tracks", "teacher", "kind=subtitles&locale=de&content=WEBVTT", accept="application/json")
send("track destroy mo", "DELETE", f"/media_objects/e_ready/media_tracks/{S['track_en']}", "teacher", accept="application/json")
get("rce_config", f"/api/v1/services/rce_config?course_id={S['course']}", "teacher", **J2)

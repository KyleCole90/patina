"""HTTP, error report and database probes for media and caption permissions."""
video = f"/media_attachments/{S['video']}"
media = f"/media_objects/{S['mo']}"
tracks = f"{video}/media_tracks"
track = f"{tracks}/{S['track']}"
good = "?verifier=" + S["video_uuid"]
bad = "?verifier=wrong"
location = f"?location=course_{c}"
caption = {"locale": "de", "kind": "subtitles", "content": "1\n00:00:01,000 --> 00:00:02,000\nHallo\n"}
CASES = []


def request(name, path, who="teacher", options=J, method="GET", body=None):
    if body is not None:
        options = {**options, **JPOST, "data": json.dumps(body)}
    CASES.append((name, method, path, who, options))


request("owner captions", "/api/v1" + tracks + location)
request("linked captions", "/api/v1" + tracks + good, "other")
request("refused captions", "/api/v1" + tracks + bad, "other")
request("anonymous index", "/api/v1" + tracks + good, None)
request("linked transcript", track + good, None, {})
request("refused transcript", track + bad, None, {})
request("expired transcript cache", track, "teacher", {"headers": {"If-Modified-Since": "Sat, 01 Jan 2000 00:00:00 GMT"}})
request("fresh transcript cache", track, "teacher", {"headers": {"If-Modified-Since": "Sat, 01 Jan 2050 00:00:00 GMT"}})
request("disallowed transcript", f"{tracks}/{S['unsafe_track']}", "teacher", {})
request("add captions", tracks + location, method="POST", body=caption)
request("denied captions", tracks + good, "other", method="POST", body=caption)
request("bad caption kind", tracks + location, method="POST", body={**caption, "kind": "bad"})
request("bad caption locale", tracks, method="POST", body={**caption, "locale": "42"})
request("blank caption", tracks, method="POST", body={**caption, "content": " "})
request("caption without media", f"/media_attachments/{S['maybe']}/media_tracks", method="POST", body=caption)
request("remove caption", track + location, method="DELETE")
request("caption ASR", "/api/v1" + video + "/asr" + location, method="POST", body={"locale": "123"})
for name, rows in [
    ("replace captions", [caption]),
    ("bad locale after delete", [{**caption, "locale": "en2"}]),
    ("bad kind after insert", [caption, {**caption, "kind": "bad", "locale": "es"}]),
    ("reject TTML", [{**caption, "content": "<tt xmlns='unsafe'>"}]),
    ("list with null", [None]),
    ("wrong shape", {"locale": "fr"}),
    ("no captions", []),
]:
    request(name, "/api/v1" + tracks + location, method="PUT", body=rows)
request("update without media", f"/api/v1/media_attachments/{S['maybe']}/media_tracks", method="PUT", body=[caption])
request("attachment redirect", video + "/redirect" + good, None, {})
request("attachment refusal", video + "/redirect" + bad, None, {})
request("playlist redirect", media + "/redirect" + bad, "teacher", {})
request("information", media + "/info" + bad, None, {})
request("inline player", media + good + "&media_object_id=" + S["mo"], None, {})
request("linked player", f"/media_attachments_iframe/{S['video']}" + good, None, {})
request("unlinked player", f"/media_attachments_iframe/{S['video']}" + bad, None, {})
request("immersive view", video + "/immersive_view" + bad, None, {})
request("anonymous linked immersive", video + "/immersive_view" + good, None, {})
request("media title", "/api/v1" + video + location, method="PUT", body={"user_entered_title": "Updated"})
request("media title refused", "/api/v1" + video + bad, "other", method="PUT", body={"user_entered_title": "Updated"})
for sort in ["id", "duration", "updated_at"]:
    request("sort by " + sort, f"/api/v1/courses/{c}/media_objects?sort={sort}&exclude[]=sources")
existing = {"context_code": f"course_{c}", "id": S["mo"], "type": "video"}
for name, payload in [
    ("invalid user", {"context_code": "user_invalid"}),
    ("invalid context", {"context_code": "no_such_context_2"}),
    ("existing media", {"title": "Updated"}),
    ("existing with viewer title", {"user_entered_title": "Clip"}),
    ("untitled new media", {"id": "m-w23"}),
    ("missing id", {"id": None}),
    ("blank id", {"id": ""}),
    ("blank title", {"id": "m-w23", "title": ""}),
]:
    request(name, "/api/v1/media_objects", method="POST", body={**existing, **payload})

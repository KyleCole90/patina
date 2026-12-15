"""My Files submissions and media downloads. Loaded by w22-files/gate1.py."""
CASES = []
for who in ("student", "other", None):
    CASES.append((f"My Files submission {who}", "POST", f"/api/v1/courses/{c}/assignments/{S['assignment']}/submissions",
                  who, {**J, "data": f"submission[submission_type]=online_upload&submission[file_ids][]={S['file']}"}))
    for query in ("entryId=e_ready&media_type=video", "entryId=e_ready&media_type=audio&redirect=1",
                  "entryId=e_none&type=mp4", "entryId=e_dl&media_type=audio"):
        CASES.append((f"download {query} {who}", "GET", f"/users/{t_id}/media_download?{query}", who, {}))
for who in ("teacher", "other", None):
    for path in ("/media_objects/e_dl/info", "/media_objects/e_missing/info", "/media_objects_iframe/e_ready",
                 f"/media_attachments/{S['attachment']}/immersive_view", f"/api/v1/courses/{c}/media_attachments?sort=bogus"):
        CASES.append((f"{path} {who}", "GET", path, who, {**J, "xhr": True}))
    for scope in ("media_objects/e_ready", f"media_attachments/{S['attachment']}"):
        CASES.append((f"asr {scope} {who}", "POST", f"/api/v1/{scope}/asr", who, {**J, "data": "locale=de"}))
    for locale in ("fr", "es", "en"):
        CASES.append((f"asr {locale} {who}", "POST", "/api/v1/media_objects/e_ready/asr", who,
                      {**J, "data": f"locale={locale}"}))
    CASES.append((f"replace caption {who}", "POST", "/media_objects/e_ready/media_tracks", who,
                  {**J, "data": q({"locale": "en", "content": "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello"})}))
    CASES.append((f"track {who}", "GET", f"/media_objects/e_ready/media_tracks/{S['track']}", who,
                  {"headers": {"If-None-Match": '"stale"'}}))
CASES.append(("delete caption anonymous", "DELETE", f"/media_objects/e_ready/media_tracks/{S['track']}", None, J))
for who in ("teacher", None):
    for path in (f"/courses/{c}/files/{S['attachment']}/file_preview?access_token=bad",
                 f"/users/{t_id}/files/99999999/file_preview?sf_verifier=bad", "/media_objects_iframe/e_ready?access_token=bad",
                 f"/media_objects/e_ready/media_tracks/{S['track']}?access_token=bad"):
        CASES.append((f"token {path} {who}", "GET", path, who, {}))
CASES.append(("duplicate media", "POST", "/api/v1/media_objects", "teacher",
              {**J, "data": f"id=e_ready&type=audio&context_code=course_{c}"}))
import base64
for who in ("teacher", "other", None):
    for query in ("user_id=self", f"account_id={S['root']}", f"group_id={S['group']}", "context_type=User", "group_id=9999999"):
        CASES.append((f"RCE {query} {who}", "GET", f"/api/v1/services/rce_config?{query}", who, J))
    for verb, suffix, opts in (("GET", "", {}), ("GET", "", J), ("POST", "/inline_view", J)):
        CASES.append((f"question {verb} {suffix} {bool(opts)} {who}", verb,
                      f"/assessment_questions/{S['aq']}/files/{S['question_file']}{suffix}", who, opts))
    for path in (f"/assessment_questions/{S['aq']}/files/{S['deleted']}/download", f"/images/thumbnails/show/{S['thumbnail']}",
                 f"/files/{S['plain']}?replacement_chain_context_type=course&replacement_chain_context_id={c}",
                 f"/courses/{c}/files/{S['locked']}/download", f"/courses/{c}/files/{S['plain']}/file_preview?sf_verifier=bad"):
        CASES.append((f"{path} {who}", "GET", path, who, {}))
    CASES.append((f"folder source {who}", "POST", f"/api/v1/courses/{c}/folders", who,
                  {**J, "data": f"source_folder_id={S['source']}&name=Clone"}))
    CASES.append((f"scalar upload {who}", "PUT", f"/courses/{c}/files/{S['plain']}", who,
                  {**J, "data": "attachment[uploaded_data]=word"}))
    CASES.append((f"success {who}", "POST", f"/api/v1/files/{S['pending']}/create_success?uuid={S['uuid']}", who, J))
    CASES.append((f"etag {who}", "GET", f"/media_objects/e_ready/media_tracks/{S['track']}", who,
                  {"headers": {"If-None-Match": f'W/"{S["etag"]}"'}}))
for path in (f"/courses/{c}/files/{S['plain']}/file_preview", "/media_objects_iframe/e_ready",
             f"/media_objects/e_ready/media_tracks/{S['track']}"):
    CASES.append((f"valid token {path}", "GET", f"{path}?access_token={S['token']}", None, {}))
for kind in ("files", "folders"):
    bookmark = base64.urlsafe_b64encode(json.dumps([kind, ["n", 99999999]]).encode()).decode().rstrip("=")
    CASES.append((f"bookmark {kind}", "GET", f"/api/v1/folders/{S['folder']}/all?page=bookmark:{bookmark}", "teacher", J))
CASES.append(("locked student", "GET", f"/courses/{c}/files/{S['locked']}/download", "student", {}))
# CanvasHttp validates the private play URL, even though Kaltura itself is trusted.
for who in ("teacher", "other", None):
    CASES.append((f"redirect {who}", "GET", "/media_objects/e_ready/redirect?bitrate=400", who, {}))
for who in ("student", "other", None):
    for asset in (f"assignment_{S['assignment']}", "assignment_999999999"):
        CASES.append((f"nil context {asset} {who}", "POST", "/files/pending", who, {
            **J, "data": q({"attachment[context_code]": "missing_0", "attachment[intent]": "submit",
                            "attachment[asset_string]": asset, "attachment[filename]": "test.txt", "attachment[size]": 7})}))
for who in ("teacher", "other", None):
    CASES.append((f"blueprint {who}", "GET", f"/api/v1/files/{S['bp_file']}?include[]=blueprint_course_status", who, J))


def normalize_json(data):
    # Only the exemption MAC covers the newly generated attachment UUID.
    # Compare the signed policy, signature, attachment id and URL as usual.
    if isinstance(data, dict) and "upload_params" in data:
        url, count = re.subn(r"([?&]quota_exemption=)[0-9a-f]{10}(?=&|$)", r"\1UUID_MAC", data["upload_url"])
        assert count == 1
        data["upload_url"] = url
    return data

for kind, identifier in S["locations"].items():
    for who in ("teacher", "other", None):
        CASES.append((f"location {kind} {who}", "GET", f"/api/v1/files/{S['file']}?location={kind}_{identifier}", who, J))

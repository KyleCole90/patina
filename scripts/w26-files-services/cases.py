fid = S["file"]
CASES = []
for who in ("teacher", "student", "other", None):
    for name, path in [
        ("search", f"/courses/{c}/search"),
        ("clear", "/file_session/clear"),
        ("thumbnail", f"/images/thumbnails/{fid}?size=120x120"),
        ("preview", f"/courses/{c}/files/{fid}/file_preview"),
        ("download", f"/courses/{c}/files/{fid}/download"),
    ]:
        CASES.append((f"{name} {who}", "GET", path, who, {"test_host": "www.example.com"}))
CASES += [
    ("search json", "GET", f"/courses/{c}/search", None, J),
    ("search xhr", "GET", f"/courses/{c}/search", None, {"xhr": True}),
    ("invalid uuid", "GET", f"/images/thumbnails/{fid}/bad", None, {}),
    ("valid uuid", "GET", f"/images/thumbnails/{fid}/" + S["uuid"], None, {}),
    ("safe host", "GET", f"/courses/{c}/files/{fid}/download", "teacher", {}),
]
for who in ("teacher", "student", "other", None):
    for attempt in ("draft", "1", "2"):
        CASES.append((f"annotation {who} {attempt}", "POST", "/api/v1/canvadoc_session", who,
                      {**JPOST, "data": json.dumps({"submission_id": S["submission"], "submission_attempt": attempt})}))
for who in ("teacher", "other", None):
    CASES.append((f"document {who}", "GET", S["doc_url"], who, J))
CASES += [
    ("anonymous doc", "GET", S["anon"], None, J),
    ("bad hmac", "GET", S["anon"] + "x", None, J),
    ("valid grant", "GET", f"/files/{fid}/download?sf_verifier=" + S["safe"], None, {"test_host": "www.example.com"}),
    ("expired grant", "GET", f"/files/{fid}/download?sf_verifier=" + S["expired"], None, {}),
    ("wrong attachment", "GET", f"/files/{S['doc']}/download?sf_verifier=" + S["safe"], None, {}),
    ("bad token", "GET", f"/api/v1/files/{fid}?access_token=bad.jwt.here", None, J),
]
if os.environ.get("S3"):
    import base64
    import hmac

    def normalize_json(data):
        if "upload_params" not in data:
            return data
        fields = data["upload_params"]
        policy = fields["Policy"]
        key = b"AWS4testsecret"
        for component in fields["x-amz-credential"].split("/")[1:]:
            key = hmac.digest(key, component.encode(), "sha256")
        assert hmac.compare_digest(fields.pop("x-amz-signature"), hmac.digest(key, policy.encode(), "sha256").hex())
        fields["Policy"] = json.loads(base64.b64decode(policy))
        # The random attachment UUID occurs in both the redirect and the signed policy.
        redirect = fields.get("success_action_redirect", fields.get("success_url"))
        uuid = urllib.parse.parse_qs(urllib.parse.urlsplit(redirect).query)["uuid"][0]
        assert len(uuid) >= 20
        return json.loads(json.dumps(data).replace(uuid, "UUID"))

    CASES = [(f"s3 {who}", "GET", f"/courses/{c}/files/{S['doc']}/download", who,
              {"test_host": "www.example.com"}) for who in ("teacher", "other", None)]
    CASES.append(("s3 preflight", "POST", f"/api/v1/courses/{c}/files", "teacher",
                  {**JPOST, "data": json.dumps({"name": "gate.pdf", "size": 32, "content_type": "application/pdf"})}))
else:
    for name in ("blank", "missing"):
        CASES.append((name, "GET", f"/courses/{c}/files/{S[name]}/download?preview=1",
                      "teacher", {"test_host": "www.example.com"}))
    CASES += [
        ("no policy", "POST", "/files_api", None, {"data": "file=x"}),
        ("bad multipart", "POST", "/files_api", None,
         {"content_type": "multipart/form-data", "data": "invalid"}),
    ]

if os.environ.get("LINKED"):
    CASES = [(kind, "GET", f"/api/v1/files/{fid}?" + q({"access_token": S[kind], "instfs_id": S["instfs"]}),
              None, J) for kind in ("linked", "mismatch")]

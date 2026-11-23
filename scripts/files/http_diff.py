#!/usr/bin/env python3
"""Gate 1 HTTP parity for `files`: sends reads and writes (including local
upload preflight -> POST /files_api -> create_success and verifier download)
to Rails and Rust on slot 8, comparing status, API headers, and body."""
import json, os, re, subprocess, sys, urllib.request, urllib.error, urllib.parse

rails, rust = sys.argv[1], sys.argv[2]
SLOT = os.environ.get("SLOT", "8")
HEADERS = ["content-type", "link", "cache-control", "pragma", "www-authenticate"]


def setup():
    out = subprocess.run(
        ["docker", "exec", "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1",
         "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}", "-e", f"PARALLEL_INDEX={int(SLOT) + 1}",
         f"canvas-test-server-{SLOT}", "bash", "-c",
         "cd /usr/src/app && bin/rails runner rust/scripts/files/http_setup.rb"],
        capture_output=True, text=True, check=True).stdout
    return json.loads(out.strip().splitlines()[-1])


def send(base, s, method, path, who=None, session=None, form=None, body=None,
         raw_body=None, extra=None, follow_redirects=True):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1"}
    if who:
        h["Authorization"] = "Bearer " + s[who]
    if session:
        h["X-Canvas-Test-Pseudonym"] = str(s[session + "_pseudonym"])
    data = raw_body
    if form is not None:
        data = urllib.parse.urlencode(form, doseq=True).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    if body is not None:
        data = json.dumps(body).encode()
        h["Content-Type"] = "application/json"
    h.update(extra or {})
    req = urllib.request.Request(base + path, data=data, headers=h, method=method)

    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            return None

    opener = urllib.request.build_opener() if follow_redirects else urllib.request.build_opener(NoRedirect())
    try:
        r = opener.open(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()


def compare(label, a, b, norm=None, binary=False):
    problems = []
    if a[0] != b[0]:
        problems.append(f"status rails {a[0]} rust {b[0]}")
    for h in HEADERS:
        if binary and h == "cache-control":
            continue
        if a[1].get(h) != b[1].get(h):
            va, vb = a[1].get(h), b[1].get(h)
            if norm:
                va, vb = norm[0](va or ""), norm[1](vb or "")
            if va != vb:
                problems.append(f"{h}: rails {a[1].get(h)!r} rust {b[1].get(h)!r}")
    if binary:
        if a[2] != b[2]:
            problems.append(f"bytes differ: rails {len(a[2])}B rust {len(b[2])}B")
    else:
        ta, tb = a[2].decode(errors="replace"), b[2].decode(errors="replace")
        if norm:
            ta, tb = norm[0](ta), norm[1](tb)
        try:
            ja, jb = json.loads(ta or "null"), json.loads(tb or "null")
        except ValueError:
            ja, jb = ta, tb
        if ja != jb:
            at = next((i for i, (x, y) in enumerate(zip(ta, tb)) if x != y), min(len(ta), len(tb)))
            problems.append(
                f"body differs at {at}:\n  rails {ta[max(0, at - 120):at + 220]!r}\n  rust  {tb[max(0, at - 120):at + 220]!r}"
            )
        elif ta != tb:
            problems.append("body bytes differ (key order or escaping)")
    if problems:
        print(f"DIFF {label}\n  " + "\n  ".join(problems))
    return not problems


def reads(s):
    cp, cur, grp = s["c_pub"], s["c_ur"], s["grp"]
    rf, sv, sh, sl, sn = s["root_f"], s["sub_vis"], s["sub_hid"], s["sub_lock"], s["sub_nested"]
    av, ah, al, ai, au, ag, auser = s["a_vis"], s["a_hid"], s["a_lock"], s["a_img"], s["a_ur"], s["a_grp"], s["a_user"]
    uid_t = s["teacher_id"]
    cases = []
    for who in ["admin", "teacher", "student", "outsider", None]:
        cases += [
            (who, f"/api/v1/courses/{cp}/folders/root"),
            (who, f"/api/v1/courses/{cp}/folders/{sv}"),
            (who, f"/api/v1/courses/{cp}/folders/{sh}"),
            (who, f"/api/v1/folders/{rf}"),
            (who, f"/api/v1/folders/{rf}/folders"),
            (who, f"/api/v1/folders/{rf}/files"),
            (who, f"/api/v1/folders/{rf}/all"),
            (who, f"/api/v1/courses/{cp}/folders"),
            (who, f"/api/v1/courses/{cp}/folders/by_path"),
            (who, f"/api/v1/courses/{cp}/folders/by_path/Lectures/Week%201"),
            (who, f"/api/v1/courses/{cp}/folders/{sv}/duplicates"),
            (who, f"/api/v1/courses/{cp}/files"),
            (who, f"/api/v1/courses/{cp}/files?include[]=user&include[]=usage_rights"),
            (who, f"/api/v1/courses/{cp}/files/quota"),
            (who, f"/api/v1/groups/{grp}/files/quota"),
            (who, f"/api/v1/groups/{grp}/folders/root"),
            (who, f"/api/v1/users/self/files/quota"),
            (who, f"/api/v1/users/self/folders/root"),
            (who, f"/api/v1/files/{av}"),
            (who, f"/api/v1/files/{ah}"),
            (who, f"/api/v1/files/{al}"),
            (who, f"/api/v1/files/{ai}"),
            (who, f"/api/v1/files/{au}?include[]=usage_rights"),
            (who, f"/api/v1/files/{ag}"),
            (who, f"/api/v1/files/{auser}"),
            (who, f"/api/v1/courses/{cp}/files/{av}"),
            (who, f"/api/v1/courses/{cur}/content_licenses"),
            (who, f"/api/v1/files/{av}/public_url"),
            (who, f"/api/v1/courses/{cp}/folders_and_files"),
        ]
    # Additional sort / filter / pagination / media / icon_maker / string-ids checks
    for path in [
        f"/api/v1/courses/{cp}/files?sort=name&order=desc",
        f"/api/v1/courses/{cp}/files?content_types[]=image/png",
        f"/api/v1/courses/{cp}/files?search_term=syll",
        f"/api/v1/courses/{cp}/files?per_page=2&page=1",
        f"/api/v1/courses/{cp}/files?only[]=names",
        f"/api/v1/folders/{rf}/files?sort=size&order=asc",
        f"/api/v1/courses/{cp}/folders/media",
        f"/api/v1/courses/{cp}/folders/icon_maker",
        f"/api/v1/courses/{cp}/folders/by_path/",
        f"/api/v1/groups/{grp}/folders/by_path/",
        f"/api/v1/users/self/folders/by_path/",
        f"/api/v1/courses/{cp}/folders/by_path/NoSuchFolder",
        f"/api/v1/folders/{rf}/all?per_page=2",
        f"/api/v1/folders/{rf}/all?per_page=2&page=2",
        f"/api/v1/courses/{cp}/folders_and_files?per_page=2",
        f"/api/v1/courses/{cp}/folders_and_files?per_page=2&page=2",
        f"/api/v1/files/{av}?view=true",
        f"/api/v1/files/999999",
        f"/api/v1/folders/999999",
        f"/api/v1/users/{uid_t}/files/{auser}",
    ]:
        cases.append(("teacher", path))

    same = diffs = 0
    for who, path in cases:
        a = send(rails, s, "GET", path, who)
        b = send(rust, s, "GET", path, who)
        ok = compare(f"GET {who} {path}", a, b)
        same += ok
        diffs += not ok
    # Follow bookmarked pagination Link rel="next" on /all and /folders_and_files
    for first_path in [f"/api/v1/folders/{rf}/all?per_page=2", f"/api/v1/courses/{cp}/folders_and_files?per_page=2"]:
        ra = send(rails, s, "GET", first_path, "teacher")
        m_next = re.search(r'<http://[^/]+(/[^>]+)>;\s*rel="next"', ra[1].get("link", ""))
        if m_next:
            next_path = m_next.group(1)
            a = send(rails, s, "GET", next_path, "teacher")
            b = send(rust, s, "GET", next_path, "teacher")
            ok = compare(f"GET bookmark {next_path}", a, b)
            same += ok
            diffs += not ok
    # String IDs check
    for path in [f"/api/v1/courses/{cp}/folders/{rf}", f"/api/v1/files/{av}"]:
        extra = {"Accept": "application/json+canvas-string-ids"}
        a = send(rails, s, "GET", path, "teacher", extra=extra)
        b = send(rust, s, "GET", path, "teacher", extra=extra)
        ok = compare(f"GET string-ids {path}", a, b)
        same += ok
        diffs += not ok
    # Binary download with verifier on the file host (direct 200 bytes) + non-file host (302 redirect)
    dl_path = f"/files/{av}/download?download_frd=1&verifier={s['a_vis_uuid']}"
    a = send(rails, s, "GET", dl_path, None, extra={"Host": "localhost"}, follow_redirects=False)
    b = send(rust, s, "GET", dl_path, None, extra={"Host": "localhost"}, follow_redirects=False)
    ok = compare(f"GET download direct {dl_path}", a, b, binary=True)
    same += ok
    diffs += not ok
    a2 = send(rails, s, "GET", dl_path, None, follow_redirects=False)
    b2 = send(rust, s, "GET", dl_path, None, follow_redirects=False)
    ok2 = (a2[0] == b2[0] == 302) and ("sf_verifier=" in a2[1].get("location", "")) and ("sf_verifier=" in b2[1].get("location", ""))
    if not ok2:
        print(f"DIFF GET download redirect: rails={a2[0]} {a2[1].get('location')} rust={b2[0]} {b2[1].get('location')}")
    same += ok2
    diffs += not ok2
    return same, diffs


def multipart_body(fields, file_field, filename, content_type, data):
    boundary = "----CanvasFilesParityBoundary"
    parts = []
    for k, v in fields:
        parts.append(f"--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n".encode())
    parts.append(
        f"--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{filename}\"\r\n"
        f"Content-Type: {content_type}\r\n\r\n".encode() + data + b"\r\n"
    )
    parts.append(f"--{boundary}--\r\n".encode())
    return b"".join(parts), f"multipart/form-data; boundary={boundary}"


def writes(base, s):
    cp, cur, rf, sv, av = s["c_pub"], s["c_ur"], s["root_f"], s["sub_vis"], s["a_vis"]
    out = []
    w = lambda label, *a, **k: out.append((label, send(base, s, *a, **k)))
    # Folder create, update, destroy
    st, hdr, body = send(base, s, "POST", f"/api/v1/folders/{rf}/folders", who="teacher",
                         form={"name": "Parity Folder", "locked": "true"})
    out.append(("POST create folder", (st, hdr, body)))
    new_fid = json.loads(body)["id"] if st == 200 else 0
    w("PUT update folder", "PUT", f"/api/v1/folders/{new_fid}", who="teacher",
      form={"name": "Renamed Folder", "locked": "false"})
    w("DELETE destroy folder", "DELETE", f"/api/v1/folders/{new_fid}", who="teacher")
    # File update, copy, reset_verifier, destroy
    w("PUT update file", "PUT", f"/api/v1/files/{av}", who="teacher",
      form={"name": "syllabus_v2.pdf", "locked": "true"})
    st, hdr, body = send(base, s, "POST", f"/api/v1/folders/{sv}/copy_file", who="teacher",
                         form={"source_file_id": str(av), "on_duplicate": "rename"})
    out.append(("POST copy_file", (st, hdr, body)))
    copied_id = json.loads(body)["id"] if st == 200 else 0
    w("POST reset_verifier", "POST", f"/api/v1/files/{copied_id}/reset_verifier", who="teacher")
    w("DELETE destroy copied file", "DELETE", f"/api/v1/files/{copied_id}", who="teacher")
    # File destroy with replace=true (teacher -> 401, admin -> 200 replaced with file_removed.pdf)
    st_r, hdr_r, body_r = send(base, s, "POST", f"/api/v1/folders/{sv}/copy_file", who="teacher",
                               form={"source_file_id": str(av), "on_duplicate": "rename"})
    out.append(("POST copy_file for replace", (st_r, hdr_r, body_r)))
    rep_id = json.loads(body_r)["id"] if st_r == 200 else 0
    w("DELETE destroy replace=true (teacher 401)", "DELETE", f"/api/v1/files/{rep_id}?replace=true", who="teacher")
    w("DELETE destroy replace=true (admin 200)", "DELETE", f"/api/v1/files/{rep_id}?replace=true", who="admin")
    # Folder copy_folder
    w("POST copy_folder", "POST", f"/api/v1/folders/{s['sub_hid']}/copy_folder", who="teacher",
      form={"source_folder_id": str(s["sub_nested"])})
    # Usage rights set & remove
    w("PUT set_usage_rights", "PUT", f"/api/v1/courses/{cur}/usage_rights", who="teacher",
      form={"file_ids[]": [str(s["a_ur"])], "usage_rights[use_justification]": "public_domain",
            "usage_rights[legal_copyright]": "Public"})
    w("DELETE remove_usage_rights", "DELETE", f"/api/v1/courses/{cur}/usage_rights", who="teacher",
      form={"file_ids[]": [str(s["a_ur"])]})
    # 3-step upload flow: preflight -> POST /files_api -> GET create_success
    st, hdr, body = send(base, s, "POST", f"/api/v1/folders/{sv}/files", who="teacher",
                         form={"name": "uploaded.txt", "size": "11", "content_type": "text/plain"})
    out.append(("POST preflight", (st, hdr, body)))
    if st == 200:
        pf = json.loads(body)
        upload_url = pf["upload_url"]
        upload_path = urllib.parse.urlparse(upload_url).path
        fields = [(k, str(v)) for k, v in pf["upload_params"].items()]
        mp_body, mp_ct = multipart_body(fields, pf.get("file_param", "file"),
                                        "uploaded.txt", "text/plain", b"hello world")
        st2, hdr2, body2 = send(base, s, "POST", upload_path, raw_body=mp_body,
                                extra={"Content-Type": mp_ct}, follow_redirects=False)
        out.append(("POST files_api", (st2, hdr2, body2)))
        loc = hdr2.get("location", "")
        if loc:
            loc_path = urllib.parse.urlparse(loc).path
            loc_q = urllib.parse.urlparse(loc).query
            if loc_q:
                loc_path = f"{loc_path}?{loc_q}"
            st3, hdr3, body3 = send(base, s, "GET", loc_path, who="teacher")
            out.append(("GET create_success", (st3, hdr3, body3)))
            if st3 == 200:
                up_id = json.loads(body3)["id"]
                st4, hdr4, body4 = send(base, s, "GET", f"/files/{up_id}/download?download_frd=1",
                                        session="teacher", extra={"Host": "localhost"}, follow_redirects=False)
                out.append(("GET download uploaded", (st4, hdr4, body4)))
    return out


def normalizer():
    def norm(text):
        text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "<t>", text)
        text = re.sub(r'"uuid":"[^"]*"', '"uuid":"<uuid>"', text)
        text = re.sub(r'"filename":"\d+_\d+__', '"filename":"<ts>__', text)
        text = re.sub(r'"file_ids":\[\d+(?:,\d+)*\]', '"file_ids":[0]', text)
        text = re.sub(r'"upload_params":\{[^}]*\}', '"upload_params":"<params>"', text)
        text = re.sub(r'"id":\d+', '"id":0', text)
        text = re.sub(r'"folder_id":\d+', '"folder_id":0', text)
        text = re.sub(r'"parent_folder_id":\d+', '"parent_folder_id":0', text)
        text = re.sub(r'"context_id":\d+', '"context_id":0', text)
        text = re.sub(r'/courses/\d+/', '/courses/0/', text)
        text = re.sub(r'/folders/\d+/', '/folders/0/', text)
        text = re.sub(r'/files/\d+/', '/files/0/', text)
        text = re.sub(r'verifier=[^"&]+', 'verifier=<v>', text)
        text = re.sub(r'target=[^"&]+', 'target=<t>', text)
        return text
    return norm


def main():
    s = setup()
    same, diffs = reads(s)
    print(f"reads: {same} same, {diffs} differ")
    results = {}
    for name, base in [("rails", rails), ("rust", rust)]:
        st = setup()
        results[name] = writes(base, st)
    na, nb = normalizer(), normalizer()
    wsame = wdiff = 0
    for (label, a), (_, b) in zip(results["rails"], results["rust"]):
        if label == "POST files_api":
            # Redirect status 302 + Location to /api/v1/files/<id>/create_success
            ok = (a[0] == b[0] == 302) and ("/create_success" in a[1].get("location", "")) and ("/create_success" in b[1].get("location", ""))
            print(f"INFO {label} redirect bodies: rails={a[2]!r} rust={b[2]!r}")
            if not ok:
                print(f"DIFF {label}: rails={a[0]} {a[1].get('location')} rust={b[0]} {b[1].get('location')}")
        elif label == "GET download uploaded":
            ok = compare(label, a, b, binary=True)
        else:
            ok = compare(label, a, b, norm=(na, nb))
        wsame += ok
        wdiff += not ok
    print(f"writes: {wsame} same, {wdiff} differ")
    sys.exit(1 if (diffs or wdiff) else 0)


main()

"""Gate 1 for lti_api#grade_passback and #legacy_grade_passback: OAuth 1.0a
signed requests (XML or form bodies) to Rails and to Rust, each side on its
own fixture world from gp_setup.rb. Compared: status, content type, body
(EID_ ids masked), the si/sa meta headers, and every row written
(dbchanges.py; error_reports hostname/pid/backtrace masked).
Usage: gp_diff.py RAILS RUST SETUP_JSON DB [case-name-substring]"""
import base64, hashlib, hmac, json, os, re, sys, time, urllib.error, urllib.parse, urllib.request, uuid

S = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(S, "..", "lti-tail2"))
sys.path.insert(0, os.path.join(S, ".."))
import dbchanges as d
from gate import namer, walk, mask_error_reports, ERROR_MASK
from served import rust_served

rails, rust, setup = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
only = sys.argv[5] if len(sys.argv) > 5 else None

def pct(s):
    return urllib.parse.quote(str(s), safe="~-._")

def sign(method, url, key, secret, form=(), nonce=None, ts=None, sigmethod=None):
    o = {"oauth_consumer_key": key, "oauth_nonce": nonce or uuid.uuid4().hex, "oauth_signature_method": "HMAC-SHA1",
         "oauth_timestamp": str(ts or int(time.time())), "oauth_version": "1.0"}
    ps = sorted((pct(k), pct(v)) for k, v in list(o.items()) + list(form))
    base = "&".join([method, pct(url), pct("&".join(f"{k}={v}" for k, v in ps))])
    o["oauth_signature"] = base64.b64encode(hmac.new(f"{pct(secret)}&".encode(), base.encode(), hashlib.sha1).digest()).decode()
    h = "OAuth " + ", ".join(f'{k}="{pct(v)}"' for k, v in o.items())
    if sigmethod:
        h = h.replace("HMAC-SHA1", sigmethod)
    return h

ENV = '<?xml version = "1.0" encoding = "UTF-8"?>\n<imsx_POXEnvelopeRequest xmlns = "http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0">\n  <imsx_POXHeader>\n    <imsx_POXRequestHeaderInfo>\n      <imsx_version>V1.0</imsx_version>\n      <imsx_messageIdentifier>999999123</imsx_messageIdentifier>\n    </imsx_POXRequestHeaderInfo>\n  </imsx_POXHeader>\n  <imsx_POXBody>\n{body}  </imsx_POXBody>\n</imsx_POXEnvelopeRequest>\n'

def replace(sid, score=None, raw=None, data=None, submitted_at=None, extra=""):
    s = f"<resultScore><language>en</language><textString>{score}</textString></resultScore>" if score is not None else ""
    r = f"<resultTotalScore><language>en</language><textString>{raw}</textString></resultTotalScore>" if raw is not None else ""
    dx = ("<resultData>" + "".join(f"<{k}>{v}</{k}>" for k, v in data.items()) + "</resultData>") if data else ""
    sub = f"<submissionDetails><submittedAt>{submitted_at}</submittedAt>{extra}</submissionDetails>" if submitted_at is not None or extra else ""
    return lambda w: ENV.format(body=f"    <replaceResultRequest><resultRecord><sourcedGUID><sourcedId>{w[sid] if sid in w else sid}</sourcedId></sourcedGUID><result>{s}{dx}{r}</result></resultRecord>{sub}</replaceResultRequest>\n")

def op(name, sid):
    return lambda w: ENV.format(body=f"    <{name}Request><resultRecord><sourcedGUID><sourcedId>{w[sid] if sid in w else sid}</sourcedId></sourcedGUID></resultRecord></{name}Request>\n")

GP = "/api/lti/v1/tools/{tool}/grade_passback"
LEG = "/api/lti/v1/tools/{tool}/ext_grade_passback"
XML = "application/xml"
FORM = "application/x-www-form-urlencoded"
def form(**kw):
    return lambda w: [(k, (w[v] if isinstance(v, str) and v in w else v)) for k, v in kw.items()]

# (name, path, body(w) -> str | [(k, v)], content type, options)
CASES = [
    ("bad secret", GP, replace("sid_points", "0.5"), XML, {"secret": "nope"}),
    ("bad sig method", GP, replace("sid_points", "0.5"), XML, {"sigmethod": "BawkBawk256"}),
    ("no auth", GP, replace("sid_points", "0.5"), XML, {"noauth": True}),
    ("old timestamp json", GP, replace("sid_points", "0.5"), "application/json", {"ts": int(time.time()) - 7200}),
    ("old timestamp", GP, replace("sid_points", "0.5"), XML, {"ts": int(time.time()) - 7200}),
    ("missing tool", "/api/lti/v1/tools/999999999/grade_passback", replace("sid_points", "0.5"), XML, {}),
    ("json ctype 415", GP, replace("sid_points", "0.5"), "application/json", {}),
    ("no ctype 415", GP, replace("sid_points", "0.5"), None, {}),
    ("unknown body", GP, lambda w: '<imsx_POXEnvelopeRequest xmlns = "http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0"></imsx_POXEnvelopeRequest>', XML, {}),
    ("empty body", GP, lambda w: "", XML, {}),
    ("no namespace", GP, lambda w: replace("sid_points", "0.5")(w).replace(' xmlns = "http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0"', ""), XML, {}),
    ("other namespace", GP, lambda w: replace("sid_points", "0.5")(w).replace("ltiv1p1", "zzz"), XML, {}),
    ("no decl unknown op", GP, lambda w: '<imsx_POXEnvelopeRequest xmlns="http://www.imsglobal.org/services/ltiv1p1/xsd/imsoms_v1p0"><imsx_POXBody><fooRequest><sourcedGUID><sourcedId>' + w["sid_points"] + '</sourcedId></sourcedGUID></fooRequest></imsx_POXBody></imsx_POXEnvelopeRequest>', XML, {}),
    ("unknown op bad sid", GP, op("foo", "nope"), XML, {}),
    ("blank sourcedid", GP, op("readResult", ""), XML, {}),
    ("jwt-ish sourcedid", GP, op("readResult", "abc.def"), XML, {}),
    ("bad signature sid", GP, op("readResult", "sid_badsig"), XML, {}),
    ("other tool sid", GP, op("readResult", "sid_tool2"), XML, {}),
    ("missing tool sid", GP, op("readResult", "999999999-1-2-3-abc"), XML, {}),
    ("not a student", GP, op("readResult", "tid_points"), XML, {}),
    ("deleted enrollment", GP, op("readResult", "oid_points"), XML, {}),
    ("tool mismatch", GP, op("readResult", "sid_moved"), XML, {}),
    ("unpublished assignment", GP, op("readResult", "sid_unpub"), XML, {}),
    ("read empty", GP, op("readResult", "sid_points"), XML, {}),
    ("charset ctype", GP, replace("sid_points", "0.6"), "application/xml; charset=utf-8", {}),
    ("read graded", GP, op("readResult", "sid_points"), XML, {}),
    ("replace 0.75 again", GP, replace("sid_points", "0.75"), XML, {}),
    ("replace raw", GP, replace("sid_pts2", "0.1", raw="13.5"), XML, {}),
    ("replace raw negative", GP, replace("sid_pts3", raw="-2"), XML, {}),
    ("replace out of range", GP, replace("sid_pts2", "1.5"), XML, {}),
    ("replace non-numeric", GP, replace("sid_pts2", "abc"), XML, {}),
    ("replace non-numeric raw", GP, replace("sid_pts2", raw="x1"), XML, {}),
    ("replace no score", GP, replace("sid_pts2"), XML, {}),
    ("replace text", GP, replace("sid_pts3", "0.6", data={"text": "oioi"}, submitted_at="2026-01-02T03:04:05Z"), XML, {}),
    ("replace url", GP, replace("sid_pts2", "0.6", data={"url": "http://www.example.com/lti"}), XML, {}),
    ("replace launch url", GP, replace("sid_pct", "0.5", data={"ltiLaunchUrl": "http://example.com/launch"}), XML, {}),
    ("replace future submittedAt", GP, replace("sid_pct", "0.5", submitted_at="2999-01-01T00:00:00Z"), XML, {}),
    ("replace bad submittedAt", GP, replace("sid_pct", "0.5", submitted_at="nope"), XML, {}),
    ("pass_fail 0", GP, replace("sid_pf", "0"), XML, {}),
    ("pass_fail 0.4", GP, replace("sid_pf", "0.4"), XML, {}),
    ("zero points", GP, replace("sid_zero", "0.75"), XML, {}),
    ("no points possible", GP, replace("sid_nopts", "0.75"), XML, {}),
    ("letter raw", GP, replace("sid_letter", raw="7"), XML, {}),
    ("letter pct", GP, replace("sid_letter", "0.8"), XML, {}),
    ("delete", GP, op("deleteResult", "sid_pts2"), XML, {}),
    ("delete ungraded", GP, op("deleteResult", "sid_unpub"), XML, {}),
    ("read after delete", GP, op("readResult", "sid_pts2"), XML, {}),
    ("legacy bad secret", LEG, form(lti_message_type="basic-lis-readresult", sourcedid="sid_points"), FORM, {"secret": "nope"}),
    ("legacy read", LEG, form(lti_message_type="basic-lis-readresult", sourcedid="sid_points"), FORM, {}),
    ("legacy read ungraded", LEG, form(lti_message_type="basic-lis-readresult", sourcedid="sid_pf"), FORM, {}),
    ("legacy update", LEG, form(lti_message_type="basic-lis-updateresult", sourcedid="sid_pct", result_resultscore_textstring="0.6"), FORM, {}),
    ("legacy update bad", LEG, form(lti_message_type="basic-lis-updateresult", sourcedid="sid_pct", result_resultscore_textstring="2"), FORM, {}),
    ("legacy delete", LEG, form(lti_message_type="BASIC-LIS-DELETERESULT", sourcedid="sid_pct"), FORM, {}),
    ("legacy unknown type", LEG, form(lti_message_type="nope", sourcedid="sid_pct"), FORM, {}),
    ("legacy bad sid", LEG, form(lti_message_type="basic-lis-readresult", sourcedid="1-2-3"), FORM, {}),
]

def request(base, w, path, body, ctype, o):
    path = path.format(**w)
    url = "http://www.example.com" + path
    b = body(w)
    formp = b if isinstance(b, list) else []
    data = urllib.parse.urlencode(b).encode() if isinstance(b, list) else b.encode()
    h = {"Host": "www.example.com"}
    if ctype:
        h["Content-Type"] = ctype
    if not o.get("noauth"):
        h["Authorization"] = sign("POST", url, "test_key", o.get("secret", "test_secret"), formp, ts=o.get("ts"), sigmethod=o.get("sigmethod"))
    r = urllib.request.Request(base + path, data=data, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(r, timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    meta = ";".join(p for p in (r.headers.get("X-Canvas-Meta") or "").split(";") if p.startswith(("si=", "sa=")))
    return r.status, r.headers.get("Content-Type"), meta, r.read().decode(), r.headers

def scrub(s):
    """Per-world names, random OAuth fields and HMAC ids."""
    s = re.sub(r"\b(rails|rust)\b", "SIDE", s)
    s = re.sub(r"(oauth_(?:nonce|signature|timestamp)\W+)[^\s,&\"]+", r"\1X", s)
    s = re.sub(r"(oauth_(?:nonce|signature|timestamp): ).*", r"\1X", s)
    # `Mime::Type#hash` is a per-process `String#hash`
    s = re.sub(r"(?m)^(\s+hash: )-?\d+$", r"\1N", s)
    return re.sub(r"\b[0-9a-f]{40}\b", "HEX40", s)

MASK = ERROR_MASK + ("request_context_id", "uuid", "anonymous_id", "enrollment_id", "assignment_group_id", "asset_group_code")
same = total = 0
for name, path, body, ctype, o in CASES:
    if only and only not in name:
        continue
    total += 1
    res, writes = [], []
    for base, side in ((rails, "rails"), (rust, "rust")):
        w = setup[side]
        ints, text0 = namer(w)
        text = lambda v, t=text0: scrub(t(v))
        x = d.mark()
        st, ct, meta, b, hdrs = request(base, w, path, body, ctype, o)
        ch = d.changes(x)
        mask_error_reports(ch)
        b = re.sub(r"EID_\d+", "EID_N", b)
        b = re.sub(r'"error_report_id":\d+', '"error_report_id":N', b)
        res.append((st, ct, text(meta), text(b)))
        writes.append(walk(d.normalize(ch, ints, mask_cols=MASK), text))
        if side == "rust":
            served = "rust" if rust_served(hdrs) else "proxy"
    diffs = d.diff(writes[0], writes[1])
    ok = res[0] == res[1] and not diffs
    same += ok
    print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, "| writes:", ",".join(sorted(writes[0])) or "-")
    if res[0] != res[1]:
        print("  rails", res[0])
        print("  rust ", res[1])
    for line in diffs[:30]:
        print("   ", line)
print(f"{same} of {total} identical")

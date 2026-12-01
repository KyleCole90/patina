"""Gate 1: POST /api/lti/v1/turnitin/outcomes_placement/:tool_id, OAuth 1.0a signed with
an oauth_body_hash like lti_api_spec. Each server gets its own copy; compared: status,
body, the assignment row and its versions, and the Turnitin::OutcomeResponseProcessor job
(ids masked). Usage: RAILS RUST SETUP_JSON DB"""
import base64, hashlib, hmac, json, re, secrets, subprocess, sys, time, urllib.parse, urllib.request, urllib.error
RAILS, RUST, S, DB = sys.argv[1], sys.argv[2], json.loads(sys.argv[3]), sys.argv[4]
def sql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", DB, "-Atc", q],
                          check=True, capture_output=True, text=True).stdout.strip()
enc = lambda s: urllib.parse.quote(str(s), safe="-._~")
def post(base, path, body, secret="bob"):
    url = "http://www.example.com" + path
    o = {"oauth_consumer_key": "bob", "oauth_nonce": secrets.token_hex(32), "oauth_signature_method": "HMAC-SHA1",
         "oauth_timestamp": str(int(time.time())), "oauth_version": "1.0",
         "oauth_body_hash": base64.b64encode(hashlib.sha1(body.encode()).digest()).decode()}
    base_str = "&".join(["POST", enc(url), enc("&".join(f"{enc(k)}={enc(v)}" for k, v in sorted(o.items())))])
    o["oauth_signature"] = base64.b64encode(hmac.new(f"{secret}&".encode(), base_str.encode(), hashlib.sha1).digest()).decode()
    auth = "OAuth " + ", ".join(f'{k}="{enc(v)}"' for k, v in o.items())
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Authorization": auth, "Accept": "application/json", "X-Canvas-Test-Reset": "1"}
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=body.encode(), headers=h, method="POST"), timeout=90)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def rows(w, a, since):
    asg = sql(f"select concat_ws(',', turnitin_enabled, updated_at >= '{since}') from assignments where id = {a}")
    vers = sql(f"select string_agg(yaml, '|' order by number) from versions where versionable_type = 'Assignment' and versionable_id = {a} and created_at >= '{since}'")
    jobs = sql(f"select string_agg(concat_ws(',', tag, priority, max_attempts, queue, strand, shard_id, handler), '|' order by id) from delayed_jobs where tag = 'Turnitin::OutcomeResponseProcessor#process' and created_at >= '{since}' and handler like '%Assignment {a}%'")
    for k, v in (("tool", w["tool"]), ("assignment", a), ("user", w["user"]), ("course", w["course"])):
        vers = vers.replace(str(v), k.upper()); jobs = jobs.replace(str(v), k.upper())
    jobs = re.sub(r"(lis_result_sourcedid: \S+)-\w+", r"\1-HMAC", jobs)
    vers = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ Z", "TIME", vers)
    vers = re.sub(r"(lti_context_id|assignment_group_id|root_account_id|id): .*", r"\1: X", vers)
    return [asg, vers, jobs]
cases = [("turnitin on", "on", "bob"), ("turnitin off", "off", "bob"), ("bad signature", "on", "nope")]
same = 0
for name, k, secret in cases:
    res = []
    for base, side in ((RAILS, "rails"), (RUST, "rust")):
        w = S[side]
        body = json.dumps({"paperid": 200505101, "outcomes_tool_placement_url": "https://sandbox.turnitin.com/api/lti/1p0/outcome_tool_data/200505101?lang=en_us",
                           "lis_result_sourcedid": w["sid_" + k]})
        since = sql("select now()::timestamp")
        time.sleep(0.01)
        st, b = post(base, f"/api/lti/v1/turnitin/outcomes_placement/{w['tool']}", body, secret)
        res.append((st, b, rows(w, w[k], since)))
    ok = res[0] == res[1]
    same += ok
    print("SAME" if ok else "DIFF", res[0][0], res[1][0], name, res[0][2][0])
    if not ok:
        for side, r in zip(("rails", "rust "), res):
            print(f"  {side}", r[0], r[1][:300]); [print("   ", x[:1500]) for x in r[2]]
print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)

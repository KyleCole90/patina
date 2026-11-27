#!/usr/bin/env python3
"""Gate 1 for wave 11 target 1: upload via url, submissions#create_file url upload,
and limited_access_for_students (Rails vs Rust, including DB job & progress parity)."""
import json, os, re, subprocess, sys, urllib.error, urllib.request

RAILS, RUST = sys.argv[1], sys.argv[2]
SLOT = int(os.environ.get("SLOT", "5"))
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
SETUP_RB = os.path.join(SCRIPT_DIR, "w11_url_upload_setup.rb")

key = subprocess.run(
    ["docker", "exec", f"canvas-test-server-{SLOT}", "printenv", "ENCRYPTION_KEY"],
    capture_output=True, text=True, check=True,
).stdout.strip()

def rails_runner(code):
    out = subprocess.run(
        [
            "docker", "exec", "-i",
            "-e", "RAILS_ENV=test", "-e", "DISABLE_SPRING=1",
            "-e", "ENCRYPTION_KEY=" + key,
            "-e", f"PARALLEL_INDEX={SLOT + 1}",
            "-e", f"CANVAS_DATABASE_TEST=canvas_test_{SLOT}",
            f"canvas-test-server-{SLOT}", "bash", "-c",
            "cd /usr/src/app && bin/rails runner -",
        ],
        input=code, capture_output=True, text=True,
    )
    if out.returncode != 0:
        print("rails runner failed:", out.stdout, out.stderr, file=sys.stderr)
        sys.exit(1)
    return out.stdout

with open(SETUP_RB) as f:
    setup_src = f.read()

out = rails_runner(setup_src)
seed = json.loads(out.split("SEED", 1)[1].strip().splitlines()[0])

def req(base, method, path, tok, payload):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Authorization": f"Bearer {tok}",
        "Content-Type": "application/json",
    }
    data = json.dumps(payload).encode()
    r = urllib.request.Request(base + path, data=data, method=method, headers=h)
    try:
        r = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.read()

def norm(body):
    try:
        v = json.loads(body.decode().removeprefix("while(1);"))
    except Exception:
        return body[:400]
    def walk(x, k=""):
        if isinstance(x, dict):
            return {kk: walk(vv, kk) for kk, vv in x.items()}
        if isinstance(x, list):
            return [walk(i, k) for i in x]
        if (k == "id" or k.endswith("_id")) and isinstance(x, (int, str)) and str(x).isdigit():
            return "ID"
        if isinstance(x, str) and re.match(r"\d{4}-\d\d-\d\dT", x):
            return "TIME"
        if k == "url" and isinstance(x, str):
            return re.sub(r"/progress/\d+", "/progress/N", x)
        return x
    return walk(v)

def inspect_last_job(progress_id):
    code = f"""
require "json"
p = Progress.find({progress_id})
j = Delayed::Job.order(:id).last
# Also verify Psych can deserialize the handler cleanly!
obj = YAML.load(j.handler)
puts "JOB " + {{
  p_ctx_type: p.context_type,
  p_tag: p.tag,
  p_state: p.workflow_state,
  p_completion: p.completion,
  j_priority: j.priority,
  j_strand: j.strand,
  j_max_concurrent: j.max_concurrent,
  j_tag: j.tag,
  j_queue: j.queue,
  j_max_attempts: j.max_attempts,
  obj_class: obj.class.name,
  exec_url: obj.clone_url_executor.url,
  exec_dup: obj.clone_url_executor.duplicate_handling,
  exec_quota: obj.clone_url_executor.check_quota,
  exec_prog_match: obj.clone_url_executor.opts[:progress]&.id == p.id,
  comment: obj.respond_to?(:comment) ? obj.comment : nil,
  eula: obj.respond_to?(:eula_agreement_timestamp) ? obj.eula_agreement_timestamp : nil,
}}.to_json
"""
    txt = rails_runner(code)
    return json.loads(txt.split("JOB ", 1)[1].strip().splitlines()[0])

def cases(s):
    c, a, cl, al, g = s["course"], s["asg"], s["c_lim"], s["asg_lim"], s["group"]
    st, st2 = s["student"], s["student2"]
    tt, sk, sk2 = s["ttok"], s["stok"], s["stok2"]
    sub_files = f"/api/v1/courses/{c}/assignments/{a}/submissions/{st}/files"
    cmt_files = f"/api/v1/courses/{c}/assignments/{a}/submissions/{st}/comments/files"
    return [
        ("sub url submit_assignment default", sub_files, sk, {"url": "http://example.com/test", "filename": "test.txt", "comment": "hello comment"}, False),
        ("sub url submit_assignment false", sub_files, sk, {"url": "http://example.com/test", "filename": "test.txt", "submit_assignment": False}, False),
        ("sub url infer filename from url", sub_files, sk, {"url": "http://www.example.com/images/delete.png"}, False),
        ("sub url teacher for student", sub_files, tt, {"url": "http://example.com/doc.pdf", "comment": "teacher upload"}, False),
        ("sub url refused other student", sub_files, sk2, {"url": "http://example.com/test", "filename": "test.txt"}, False),
        ("comment url upload", cmt_files, sk, {"name": "delete.png", "size": 20, "url": "http://www.example.com/images/delete.png"}, False),
        ("user url upload", "/api/v1/users/self/files", sk, {"name": "delete.png", "size": 20, "url": "http://www.example.com/images/delete.png"}, False),
        ("user url malformed", "/api/v1/users/self/files", sk, {"name": "delete.png", "size": 20, "url": "#@$YA#Y#AGWREG"}, False),
        ("user url relative", "/api/v1/users/self/files", sk, {"name": "delete.png", "size": 20, "url": "/images/delete.png"}, False),
        ("course url upload", f"/api/v1/courses/{c}/files", tt, {"name": "delete.png", "size": 20, "url": "http://www.example.com/images/delete.png"}, False),
        ("group url upload", f"/api/v1/groups/{g}/files", sk, {"name": "delete.png", "size": 20, "url": "http://www.example.com/images/delete.png"}, False),
        ("sub limited_access refused student", f"/api/v1/courses/{cl}/assignments/{al}/submissions/{st}/files", sk, {"name": "test.txt", "size": 100, "content_type": "text/plain"}, True),
        ("sub limited_access allowed teacher", f"/api/v1/courses/{cl}/assignments/{al}/submissions/{st}/files", tt, {"url": "http://example.com/ok.txt"}, True),
    ]

rc = cases(seed["rails"])
sc = cases(seed["rust"])
ok = 0
lim_enabled = False
for (name, rp, rt, rbody, need_lim), (_, sp, st, sbody, _) in zip(rc, sc):
    if need_lim and not lim_enabled:
        rails_runner("Account.default.enable_feature!(:allow_limited_access_for_students); Rails.cache.clear")
        lim_enabled = True
    rs, rct, rb = req(RAILS, "POST", rp, rt, rbody)
    rjob = None
    if rs == 200:
        rj_body = json.loads(rb.decode().removeprefix("while(1);"))
        if "progress" in rj_body:
            rjob = inspect_last_job(rj_body["progress"]["id"])
    ss, sct, sb = req(RUST, "POST", sp, st, sbody)
    sjob = None
    if ss == 200:
        sj_body = json.loads(sb.decode().removeprefix("while(1);"))
        if "progress" in sj_body:
            sjob = inspect_last_job(sj_body["progress"]["id"])
    rn, sn = norm(rb), norm(sb)
    job_diff = (rjob, sjob) if rjob != sjob else None
    if (rs, rn) == (ss, sn) and job_diff is None:
        ok += 1
        print(f"OK   {name} ({rs})")
    else:
        print(f"DIFF {name}: status {rs} vs {ss}")
        if rn != sn:
            print("  RAILS:", json.dumps(rn, sort_keys=True)[:500])
            print("  RUST: ", json.dumps(sn, sort_keys=True)[:500])
        if job_diff:
            print("  JOB RAILS:", job_diff[0])
            print("  JOB RUST: ", job_diff[1])

print(f"\n{ok}/{len(rc)} identical")
sys.exit(0 if ok == len(rc) else 1)

"""Compare each service request on identical DB rows, including IDs."""
import json, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "lti-tail2"))
sys.path.insert(0, os.path.join(HERE, ".."))
import dbchanges as d
import gate_db
from gate import fill, request, ERROR_MASK, RANDOM, mask_error_reports
from served import rust_served

DB = os.environ["CANVAS_DB"]
REDIS_DB = int(os.environ["REDIS_DB"])
UUIDISH = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")

def norm_text(t):
    t = re.sub(r'"error_report_id":\d+', '"error_report_id":ID', t)
    t = re.sub(r'"(created_at|updated_at)":"[^"]*"', r'"\1":"TIME"', t)
    t = re.sub(r"(?m)^(lti_user_id|anonymous_id|lti_context_id|uuid): \S+$", r"\1: RANDOM", t)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)? Z", "TIME", t)
    # the Mime::Type's `hash` is per Ruby process (Rust writes 0)
    t = re.sub(r"(?m)^(\s*hash: )-?\d+$", r"\1HASH", t)
    return re.sub(r"'UUID'", "UUID", UUIDISH.sub("UUID", t))

def walk(x):
    if isinstance(x, str):
        return norm_text(x)
    if isinstance(x, list):
        return [walk(v) for v in x]
    if isinstance(x, dict):
        return {k: walk(v) for k, v in x.items()}
    return x

def run(cases, RAILS, RUST, setup):
    if os.environ.get("ONLY"):
        cases = [c for c in cases if re.search(os.environ["ONLY"], c[0])]
    W = setup["rails"]
    same = 0
    for name, method, path_tpl, body, tok_key, *opts in cases:
        path = fill(path_tpl, W)
        body = fill(body, W)
        tok = W.get(tok_key, tok_key) if tok_key else None
        snap = gate_db.snapshot(DB)
        res, writes = [], []
        served = "rails"
        for base_url, side in ((RAILS, "rails"), (RUST, "rust")):
            gate_db.restore(DB, snap, REDIS_DB)
            x = d.mark()
            st, ct, cc, link, b, hdrs = request(base_url, method, path, body, tok, opts[0] if opts else "application/json")
            ch = d.changes(x)
            if os.environ.get("DUMP"):
                filename = os.environ["DUMP"] + "." + name.replace(" ", "_").replace("/", "-") + "." + side
                with open(filename, "w") as out:
                    out.write(b)
                with open(filename + ".rows", "w") as out:
                    json.dump(ch, out, default=str)
            mask_error_reports(ch)
            for report in ch.get("error_reports", []):
                # Lti::Errors::ErrorLogger appends the Ruby stack to the
                # message itself. Compare the message and omit that backtrace.
                if report.get("category") in ("ActionController::BadRequest", "Lti::IMS::AuthorizationController::InvalidGrant", "JSON::JWT::InvalidFormat"):
                    import yaml
                    data = yaml.safe_load(report["data"])
                    msg = data.get("exception_message", "")
                    if msg.startswith(report["message"] + "\n\n/"):
                        data["exception_message"] = report["message"]
                    report["data"] = json.dumps(data, sort_keys=True)
            if os.environ.get("RAILS_CHANGES") and side == "rails":
                for report in ch.get("error_reports", []):
                    print(name, report.get("category"), report.get("message"))
            if side == "rust":
                served = "rails" if RAILS == RUST else ("rust" if rust_served(hdrs) else "proxy")
            res.append((st, ct, cc, str(link), norm_text(b)))
            norm = d.normalize(ch, {}, mask_cols=ERROR_MASK + RANDOM)
            writes.append(walk(norm))
        # Leave DB in the post-case state so subsequent stateful cases chain naturally
        diffs = d.diff(writes[0], writes[1])
        ok = res[0] == res[1] and not diffs and (served == "rust" or bool(os.getenv("RAILS_ONLY")))
        same += ok
        print(("SAME" if ok else "DIFF"), res[0][0], res[1][0], f"[{served}]", name, res[0][4][:120], "| writes:", ",".join(sorted(writes[0])) or "-")
        if res[0] != res[1]:
            print("  rails", res[0])
            print("  rust ", res[1])
        for line in diffs[:25]:
            print("   ", line)
    print(f"{same} of {len(cases)} identical")
    sys.exit(0 if same == len(cases) else 1)

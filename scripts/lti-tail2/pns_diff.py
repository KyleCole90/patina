"""Gate 1: LTI notice handlers (fixture: nrps_setup.rb). Usage: RAILS RUST SETUP_JSON"""
import json, sys
from gate import run
RAILS, RUST, S = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
H = "/api/lti/notice-handlers/{tool}"
cases = [
    ("no token", "GET", H, None, None),
    ("expired token", "GET", H, None, "pns_expired"),
    ("NRPS-only scope", "GET", H, None, "tok"),
    ("other account key", "GET", H, None, "pns_acct"),
    ("another key's tool", "GET", H, None, "pns_anon"),
    ("missing tool", "GET", "/api/lti/notice-handlers/999999999", None, "pns"),
    ("index", "GET", H, None, "pns"),
    ("no handler param", "PUT", H, {"notice_type": "LtiContextCopyNotice"}, "pns"),
    ("unknown type", "PUT", H, {"notice_type": "Nope", "handler": ""}, "pns"),
    ("subscribe tool domain", "PUT", H, {"notice_type": "LtiAssetProcessorSubmissionNotice", "handler": "http://nrps.example.com/sub", "max_batch_size": 15}, "pns"),
    ("subscribe redirect uri", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": "http://nrps.example.com/launch"}, "pns"),
    ("subscribe string batch", "PUT", H, {"notice_type": "LtiAssetProcessorContributionNotice", "handler": "http://NRPS.example.com/c", "max_batch_size": "12"}, "pns"),
    ("subscribe small batch", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": "http://nrps.example.com/x", "max_batch_size": 2}, "pns"),
    ("subscribe other domain", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": "http://evil.example.org/x"}, "pns"),
    ("subscribe hello world", "PUT", H, {"notice_type": "LtiHelloWorldNotice", "handler": "http://nrps.example.com/hw"}, "pns"),
    ("index after", "GET", H, None, "pns"),
    ("unsubscribe", "PUT", H, {"notice_type": "LtiContextCopyNotice", "handler": ""}, "pns"),
    ("unsubscribe none", "PUT", H, {"notice_type": "LtiHelloWorldNotice", "handler": ""}, "pns"),
    ("index final", "GET", H, None, "pns"),
]
sys.exit(0 if run(cases, RAILS, RUST, S) else 1)

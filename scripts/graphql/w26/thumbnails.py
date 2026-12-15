"""Extend w25/seed_pr.rb with w23/modules.rb, then run with w22/probe.py."""
import base64
import hashlib
import hmac
import os
import re
from urllib.parse import urlsplit
from uuid import UUID

import yaml

# The test slot has no InstFS credential. Canvas uses the test JWT key.
with open(os.environ["CANVAS_SECURITY_YML"]) as config:
    key = yaml.safe_load(config)["test"]["jwt_encryption_keys"][0].encode()


def decode(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))


def check_url(match):
    url, head, payload, signature = match.groups()
    assert json.loads(decode(head))["alg"] == "HS512"
    expected = hmac.digest(key, f"{head}.{payload}".encode(), hashlib.sha512)
    assert hmac.compare_digest(expected, decode(signature))
    data = json.loads(decode(payload))
    assert urlsplit(url).path == data["resource"]
    assert UUID(data.pop("jti")).version == 4
    # Rails staggers expiration by a process-seeded hash of the path.
    issued = data.pop("iat")
    assert 0 <= 1777896000 - issued < 43200
    assert data.pop("exp") - issued == 86400
    return json.dumps([url, data], sort_keys=True)


def normalize(body):
    return re.sub(r'"([^"]*/thumbnails/[^"]+?)\?token=([\w-]+)\.([\w-]+)\.([\w-]+)"', check_url, body)


CASES = []
for role in ("teacher", "student", "outsider", "logged-out"):
    for doc, file in (("DOC_GET_MODULE_ITEMS", "ops_modules.rs"),
                      ("DOC_GET_MODULE_ITEMS_STUDENT", "ops_batch2.rs")):
        sql = f"UPDATE attachments SET content_type='image/png',instfs_uuid='module-thumb' WHERE id={S['module_file']}"
        CASES.append((doc + "-" + role, file, doc, {"moduleId": str(S["visible_module"])}, S.get(role + "_pid"), "w", sql))

for role in ("reviewer", "teacher", "outsider", "logged-out"):
    CASES.append(("peer-" + role, "ops_grading.rs", "DOC_PEER_REVIEW_ASSIGNMENT_APOLLO",
                  dict(assignmentId=str(S["pr_files"]), userId=str(S["student_id"])), S.get(role + "_pid"), "w",
                  f"UPDATE attachments SET instfs_uuid='slot7-thumb' WHERE id={S['pr_png']}"))

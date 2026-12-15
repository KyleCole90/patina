"""Compare the signed redirect fields the generic file diff masks."""
import base64
import hmac
import json
import os
from pathlib import Path
import sys
from urllib.parse import parse_qs, urlsplit

# Use the same frozen requests and session headers as the database gate.
__file__ = str(Path(__file__).resolve().parents[1] / "w22-files" / "gate1.py")
exec(Path(__file__).read_text().split("only = os.environ")[0])


def decode(segment):
    return base64.urlsafe_b64decode(segment + "=" * (-len(segment) % 4))


def claims(location):
    query = parse_qs(urlsplit(location).query)
    token = (query.get("token") or query["sf_verifier"])[0]
    head, body, sig = token.split(".")
    assert json.loads(decode(head))["alg"] == "HS512"
    data = json.loads(decode(body))
    if "token" in query:
        assert hmac.compare_digest(hmac.digest(b"gate5", f"{head}.{body}".encode(), "sha512"), decode(sig))
        assert data["resource"] == urlsplit(location).path
        assert data.pop("exp") - data.pop("iat") == 86400
    if "jti" in data:
        assert len(data.pop("jti")) == 36
    return data


for case in CASES:
    if case[0] not in ("thumbnail teacher", "download teacher", "valid uuid", "valid grant", "safe host"):
        continue
    left, right = [claims(send(base, case)[1]["location"]) for base in (RAILS, RUST)]
    assert left == right, (case[0], left, right)
    print("CLAIMS", case[0])

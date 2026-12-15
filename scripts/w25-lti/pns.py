"""Check SQS webhook envelopes and verify each RS256 notice against the fixture's public JWK."""
import base64
import hashlib
import json
import os
import re
import subprocess


def messages():
    return subprocess.check_output(["docker", "logs", os.environ["PNS_SQS"]], stderr=subprocess.DEVNULL).splitlines()


def decode(token, jwk):
    def raw(segment):
        return base64.urlsafe_b64decode(segment + "==")

    header, body, sig = token.split(".")
    assert json.loads(raw(header))["alg"] == "RS256"
    assert json.loads(raw(header))["kid"] == jwk["kid"]
    digest = hashlib.sha256(f"{header}.{body}".encode()).digest()
    info = bytes.fromhex("3031300d060960864801650304020105000420") + digest
    n, e = (int.from_bytes(raw(jwk[k]), "big") for k in ("n", "e"))
    length = len(raw(jwk["n"]))
    assert pow(int.from_bytes(raw(sig), "big"), e, n).to_bytes(length, "big") == (
        b"\x00\x01" + b"\xff" * (length - len(info) - 3) + b"\x00" + info)
    return json.loads(raw(body))


def notices(start, jwk):
    out = []
    for line in messages()[start:]:
        message = json.loads(line)
        assert message["type"] == "webhook" and message["global_id"].startswith("pns-notify/")
        batch = []
        for notice in json.loads(message["message"])["notices"]:
            claims = decode(notice["jwt"], jwk)
            for key, value in claims.items():
                if key.endswith("/notice"):
                    del value["id"]
                elif key.endswith("/assetservice"):
                    for asset in value["assets"]:
                        asset["url"] = asset["url"].replace(asset.pop("asset_id"), "<uuid>")
                elif key.endswith("/contribution"):
                    value["id"] = "<uuid>"
                elif key.endswith("/submission"):
                    value["id"] = re.sub(r"^[0-9a-f-]{36}:", "<uuid>:", value["id"])
            del claims["nonce"]
            batch.append(claims)
        out.append((json.loads(message["target"]), batch))
    return out

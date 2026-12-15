"""Run on the w22 probe snapshot with the slot's test session key."""
import json
import os
from pathlib import Path
import subprocess
import sys
from urllib.error import HTTPError
from urllib.request import HTTPRedirectHandler, Request, build_opener

scripts = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(scripts))
import gate_db
from served import rust_served

slot = os.environ["SLOT"]
db = "canvas_test_" + slot
rails, rust = (f"canvas-{kind}test-server-{slot}" for kind in ("", "rust-"))
snapshot = (Path(os.environ["GQLB_DIR"]) / f"seed_{slot}.sql").read_text()


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def run(container, cookie):
    gate_db.restore(db, snapshot, str(int(slot) + 1))
    ip = subprocess.check_output(["docker", "inspect", "-f",
        "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", container], text=True).split()[0]
    headers = {"Host": "www.example.com", "Accept": "text/html",
               "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0",
               "Referer": "http://www.example.com/courses", "Cookie": cookie}
    req = Request(f"http://{ip}:3000/api/graphql", headers=headers, data=b"")
    try:
        res = build_opener(NoRedirect).open(req, timeout=120)
    except HTTPError as error:
        res = error
    if container == rust:
        assert rust_served(res.headers)
    cookies = {item.split("=", 1)[0]: item.split("=", 1)[1].split(";", 1)[0]
               for item in res.headers.get_all("Set-Cookie", [])}
    raw = cookies["_normandy_session"]
    decoded = subprocess.run(["docker", "exec", "-i", rails, "ruby", "-e",
        (scripts / "session-cookies/decode_session.rb").read_text()],
        input=raw + "\n", text=True, capture_output=True, check=True).stdout
    assert "brand_config" in decoded and "require_terms" in decoded and "warning" in decoded
    return (res.status, res.headers.get("Location"), res.headers.get("Cache-Control"),
            res.read(), sorted(cookies), decoded, gate_db.tables(gate_db.snapshot(db)))


gate_db.restore(db, snapshot, str(int(slot) + 1))
seed = '''
store = EnhancedCookieStore.new(Rails.application, Rails.application.config.session_options.merge(secret: ENV.fetch("CANVAS_SESSION_SECRET")))
value = store.send(:marshal, { "session_id" => "ab" * 16, "brand_config" => { md5: "brand" }, "require_terms" => true }, expire_after: 1.day)
puts "_normandy_session=#{Rack::Utils.escape(value)}"
'''
cookie = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", rails, "bundle", "exec",
                                  "rails", "runner", seed], text=True).splitlines()[-1]
left, right = (run(c, cookie) for c in (rails, rust))
assert left[0] == 302
assert left == right, [i for i, (a, b) in enumerate(zip(left, right)) if a != b]
print("OK login redirect, session fields, flash and database")

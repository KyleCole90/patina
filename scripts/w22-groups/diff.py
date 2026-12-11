#!/usr/bin/env python3
"""w22-groups Gate 1 driver: reuses groups-a's diff.py with w21 cases and masks
random uuids (conferences, collaborations, attachments, legacy a11y issue ids)
and unordered invitee rows."""
import os, sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
import cases  # noqa: F401
path = os.path.join(here, "..", "groups-a", "diff.py")
src = open(path).read()
keys = "(hostname|pid|request_id|session_id|REMOTE_ADDR|hash|lti_id)"
assert keys in src, "groups-a's data mask moved"
src = src.replace(keys, keys[:-1] + "|uuid)")
idx = "idx = [i for i, n in enumerate(names) if n in MASK or (table, n) in MASK_TABLE]"
assert idx in src, "groups-a's mask moved"
src = src.replace(
    idx,
    idx[:-1]
    + " or (n == 'id' and re.match(r'(web_conference_participants|messages_\\d+_\\d+|notification_policies)$', table))"
    + " or (table == 'collaborations' and n == 'url')]",
)
# Also mask EtherPad random pad URLs (`http://etherpad.test/i-<40 alnum>`) and random v4 uuids in JSON/Location
hook = 'b = re.sub(r\'"uuid":"[0-9A-Za-z]{40}"\', \'"uuid":"UUID"\', b)'
assert hook in src, "groups-a's norm moved"
src = src.replace(
    hook,
    hook
    + '\n    b = re.sub(r"http://etherpad\\.test/i-[A-Za-z0-9]{40}", "http://etherpad.test/i-UUID", b)'
    + '\n    b = re.sub(r\'"(id|uuid)":"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"\', r\'"\\1":"UUID"\', b)',
    1,
)
exec(compile(src, path, "exec"), {"__name__": "__main__", "__file__": path})

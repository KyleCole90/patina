#!/usr/bin/env python3
"""groups-a's diff.py driver with this directory's case sets, and a
conference's random `uuid` masked inside serialized `data` columns
(`stream_items`)."""
import os, sys
here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
import cases  # noqa: F401  (groups-a's driver imports `cases`; this one wins)
path = os.path.join(here, "..", "groups-a", "diff.py")
src = open(path).read()
keys = "(hostname|pid|request_id|session_id|REMOTE_ADDR|hash|lti_id)"
assert keys in src, "groups-a's data mask moved"
src = src.replace(keys, keys[:-1] + "|uuid)")
# `invite_users_from_context` adds invitees in the order of an unordered
# `participating_users` query, and their invitation messages and notification
# policies follow it: Rails' own order varies run to run. Those tables compare
# as sets of rows (their ids masked).
idx = "idx = [i for i, n in enumerate(names) if n in MASK or (table, n) in MASK_TABLE]"
assert idx in src, "groups-a's mask moved"
src = src.replace(idx, idx[:-1] + " or (n == 'id' and re.match(r'(web_conference_participants|messages_\\d+_\\d+|notification_policies)$', table))]")
exec(compile(src, path, "exec"), {"__name__": "__main__", "__file__": path})

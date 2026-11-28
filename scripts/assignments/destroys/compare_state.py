#!/usr/bin/env python3
"""Compare the twins' DB state printed by verify.rb."""
import json, sys
s = json.loads(sys.argv[1])
if s["rails"] == s["rust"]:
    print("DB state identical")
    sys.exit(0)
print(f"DB state DIFF\n  rails {s['rails']}\n  rust  {s['rust']}")
sys.exit(1)

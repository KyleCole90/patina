#!/usr/bin/env python3
"""Compare each twin pair's created assignments and tags printed by verify.rb."""
import json, sys
s = json.loads(sys.argv[1])
bad = {k: v for k, v in s.items() if v["rails"] != v["rust"]}
for k, v in bad.items():
    print(f"DB DIFF {k}\n  rails {v['rails']}\n  rust  {v['rust']}")
print("DB state identical" if not bad else f"{len(bad)} twin pairs differ")
sys.exit(1 if bad else 0)

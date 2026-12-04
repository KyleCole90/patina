"""Copy config/security.yml (stdin) to stdout without one key in any section."""
import sys
drop = sys.argv[1]
skipping = False
for line in sys.stdin.read().splitlines():
    stripped = line.strip()
    if stripped.startswith(drop + ":"):
        skipping = True
        continue
    if skipping and (stripped.startswith("-") or not stripped):
        continue
    skipping = False
    print(line)

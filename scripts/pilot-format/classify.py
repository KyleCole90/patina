"""Sorts a gate 1 log's DIFFs: a suffixed case whose diff is the same as its
no-suffix baseline's (same user) inherits that baseline's pre-existing diff;
every other DIFF is listed for reading. Usage: classify.py LOG"""
import re, sys
cases, cur = {}, None
for line in open(sys.argv[1]):
    m = re.match(r'^(SAME|DIFF) (\S+) (\S+) \[(\d+)[^\]]*\](.*)', line)
    if m:
        cur = (m.group(2), m.group(3))
        cases[cur] = [m.group(1), m.group(4), m.group(5), []]
    elif cur and line.startswith("   "):
        cases[cur][3].append(line.rstrip())
def base_of(path):
    b = re.sub(r'\.(html|xhtml|xml|foo|json|x\.y)(?=/|$)', '', path)
    return b if b != path else None
def norm(lines, path, base):
    return [l.replace(path, base) for l in lines]
inherited, new, base_diffs = [], [], []
for (path, who), (st, code, rest, probs) in cases.items():
    if st != "DIFF":
        continue
    b = base_of(path)
    if b is None:
        base_diffs.append((path, who, code, rest, probs))
        continue
    bc = cases.get((b, who + "-write")) or cases.get((b, who))
    if bc and bc[0] == "DIFF" and norm(probs, path, b) == bc[3]:
        inherited.append((path, who))
    else:
        new.append((path, who, code, rest, probs))
print(f"baseline (no suffix) DIFFs: {len(base_diffs)}")
print(f"suffixed DIFFs identical to their baseline's: {len(inherited)}")
print(f"other DIFFs: {len(new)}")
for p, w, c, r, probs in new:
    print(f"== {p} {w} [{c}]{r}")
    for l in probs[:4]:
        print(l[:400])
if "-b" in sys.argv:
    for p, w, c, r, probs in base_diffs:
        print(f"-- base {p} {w} [{c}]{r}")
        for l in probs[:3]:
            print(l[:300])

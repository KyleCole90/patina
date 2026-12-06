#!/usr/bin/env python3
"""dberr.py [--apply]: for sentinel sites tagged raised::db_err, swap
`.map_err(|_| Fallback("R"))` / `.map_err(|_e| Fallback("R"))` on the site line
for `.map_err(crate::api::raised::db_err)`. Prints what it can't rewrite."""
import sys, re, collections
ROOT = "/scratch/wt/w18-sentinels-a/"
apply = "--apply" in sys.argv
rows = [l.rstrip("\n").split("\t") for l in open("/scratch/w18-briefs/sites/sentinels-a.tsv")][1:]
by_file = collections.defaultdict(list)
for path, line, cat, ev, reason in rows:
    if cat == "sentinel" and "db_err" in ev.split(";")[0]:
        by_file[path].append((int(line), reason))
done = skipped = 0
for path, sites in by_file.items():
    src = open(ROOT + path).read().split("\n")
    for line, reason in sites:
        hits = [i for i, l in enumerate(src) if f'Fallback("{reason}")' in l]
        pat = re.compile(r'\.map_err\(\|_e?\|\s*Fallback\("' + re.escape(reason) + r'"\)\)')
        ok = [i for i in hits if pat.search(src[i])]
        if not ok:
            # map_err split over two lines: `.map_err(|_| {` ... skip, report
            print(f"SKIP {path}:{line} {reason}: {[src[i].strip() for i in hits][:2]}"); skipped += 1; continue
        for i in ok:
            src[i] = pat.sub(".map_err(crate::api::raised::db_err)", src[i]); done += 1
    if apply: open(ROOT + path, "w").write("\n".join(src))
print("rewrote", done, "skipped", skipped)

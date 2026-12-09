#!/usr/bin/env python3
"""Compare Gate 2 external vs rust rspec logs in a directory."""
import glob, os, re, sys

out_dir = sys.argv[1]
cs_file = "/home/kyle/dev/canvas-lms/rust/oracle/check-suite.txt"
cs_ids = set(open(cs_file).read().splitlines()) if os.path.exists(cs_file) else set()
ext_logs = sorted(glob.glob(os.path.join(out_dir, "external-*.log")))

def parse(path):
    if not os.path.exists(path):
        return None, [], []
    txt = open(path, errors="replace").read()
    m = re.findall(r'^(\d+ examples?, \d+ failures?(?:, \d+ pending)?)', txt, re.M)
    summary = m[-1] if m else "NO SUMMARY"
    fails = sorted(f.strip("'").removeprefix("./") for f in re.findall(r'^rspec (\S+)', txt, re.M))
    cs_fails = [f for f in fails if f in cs_ids]
    return summary, fails, cs_fails

all_ok = True
for ep in ext_logs:
    name = os.path.basename(ep).removeprefix("external-").removesuffix(".log")
    rp = os.path.join(out_dir, f"rust-{name}.log")
    es, ef, ecf = parse(ep)
    rs, rf, rcf = parse(rp)
    extra = sorted(set(rf) - set(ef))
    fixed = sorted(set(ef) - set(rf))
    status = "PENDING" if rs is None else ("OK" if not extra else "REGRESSION")
    if status == "REGRESSION":
        all_ok = False
    print(f"[{status:10s}] {name}")
    print(f"   external: {es} (check-suite fails: {len(ecf)})")
    print(f"   rust:     {rs} (check-suite fails: {len(rcf)})")
    if extra:
        print(f"   NEW FAILURES in rust ({len(extra)}): {extra[:10]}")
    if fixed:
        print(f"   fewer failures in rust ({len(fixed)}): {fixed[:5]}")
sys.exit(0 if all_ok else 1)

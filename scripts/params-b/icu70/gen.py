#!/usr/bin/env python3
"""Build crates/core/src/icu70_ces.bin from ICU 70's own collation elements.

  docker cp dump.c canvas-lms-web-1:/tmp/icudump.c
  docker exec canvas-lms-web-1 bash -c 'cd /tmp && gcc -O2 -o icudump icudump.c \
      -licui18n -licuuc -licudata && ./icudump ces > ces.txt && ./icudump contractions > con.txt'
  docker cp canvas-lms-web-1:/tmp/ces.txt . ; docker cp canvas-lms-web-1:/tmp/con.txt .
  docker exec -i canvas-lms-web-1 /tmp/icudump strces < con.txt > conces.txt
  gen.py ces.txt conces.txt COMPRESSIBLE_LEADS_HEX OUT.bin

Layout (little-endian u32s unless noted), read by icu_collation.rs:
  magic "ICU70CE2", then counts: runs, singles, ces, palette, contractions, ccc, digits
  compressible lead-byte bitmap (8 u32)
  runs:    start, n | step << 20, first primary   (one common CE per code point,
           primary k = inc3(first, k * step))
  singles: cp | n_ces << 24
  ces:     primary u32, palette index u16
  palette: non-primary 32-bit weights
  contractions: starter, next, third (0: none), n_ces, then n_ces (primary, non-primary)
  ccc:     code points with a nonzero combining class
  digits:  cp | value << 24
"""
import struct, sys

def ces(halves):
    out = []; i = 0
    while i < len(halves):
        f = halves[i]; s = 0
        if i + 1 < len(halves) and (halves[i + 1] & 0xc0) == 0xc0:
            s = halves[i + 1]; i += 1
        i += 1
        p = (f & 0xffff0000) | (s >> 16)
        sec = ((f >> 8) & 0xff) << 8 | ((s >> 8) & 0xff)
        ter = (f & 0xff) << 8 | (s & 0x3f)
        out.append((p, (sec << 16) | ter))
    return out

def inc3(base, comp, off):
    off += ((base >> 8) & 0xff) - 2
    prim = ((off % 254) + 2) << 8; off //= 254
    if comp:
        off += ((base >> 16) & 0xff) - 4; prim |= ((off % 251) + 4) << 16; off //= 251
    else:
        off += ((base >> 16) & 0xff) - 2; prim |= ((off % 254) + 2) << 16; off //= 254
    return prim | ((base & 0xff000000) + (off << 24))

ces_path, con_path, comp_hex, out_path = sys.argv[1:5]
TABLE = {}; CCC = []; DIGIT = []
for line in open(ces_path):
    a = line.split(); cp = int(a[0], 16); typ = int(a[1]); ccc = int(a[2]); dig = int(a[3])
    if ccc: CCC.append(cp)
    # unassigned and private use get unassignedPrimaryFromCodePoint, but for
    # the two special noncharacters; surrogates never reach the collator
    if typ == 18 or (typ in (0, 17) and cp not in (0xfffe, 0xffff)): continue
    if dig >= 0: DIGIT.append((cp, dig)); continue
    if 0xac00 <= cp <= 0xd7a3: continue  # Hangul syllables: L V T jamo
    TABLE[cp] = ces([int(x, 16) for x in a[4:]])
CON = []
for l in open(con_path):
    head, halves = l.split("|")
    cps = [int(x, 16) for x in head.split()]
    CON.append((cps + [0])[:3] + [ces([int(x, 16) for x in halves.split()])])
CON.sort()
COMP = set(int(x, 16) for x in comp_hex.split(','))

def simple(c):
    e = TABLE.get(c)
    return e is not None and len(e) == 1 and e[0][1] == 0x05000500 and (e[0][0] & 0xff) == 0 and (e[0][0] >> 8) & 0xff

cps = sorted(TABLE); runs = []; singles = []; i = 0
while i < len(cps):
    c = cps[i]
    if simple(c):
        p0 = TABLE[c][0][0]; comp = (p0 >> 24) in COMP; j = i + 1; step = None
        while j < len(cps) and cps[j] == c + (j - i) and simple(cps[j]):
            p = TABLE[cps[j]][0][0]
            if step is None:
                step = next((s for s in range(1, 4096) if inc3(p0, comp, s) == p), None)
                if step is None: break
            if inc3(p0, comp, step * (j - i)) != p: break
            j += 1
        if j - i >= 4:
            runs.append((c, j - i, p0, step)); i = j; continue
    singles.append(c); i += 1

palette = sorted(set(lo for c in singles for _, lo in TABLE[c])); pidx = {lo: k for k, lo in enumerate(palette)}
flat = [ce for c in singles for ce in TABLE[c]]
bitmap = [0] * 8
for b in COMP: bitmap[b >> 5] |= 1 << (b & 31)
out = bytearray(b"ICU70CE2")
out += struct.pack("<7I", len(runs), len(singles), len(flat), len(palette), len(CON), len(CCC), len(DIGIT))
out += struct.pack("<8I", *bitmap)
for s, n, p, st in runs:
    assert n < 1 << 20 and st < 1 << 12
    out += struct.pack("<3I", s, n | st << 20, p)
for c in singles: out += struct.pack("<I", c | len(TABLE[c]) << 24)
for p, lo in flat: out += struct.pack("<IH", p, pidx[lo])
for lo in palette: out += struct.pack("<I", lo)
for a, b, c, cs in CON:
    out += struct.pack("<4I", a, b, c, len(cs))
    for p, lo in cs: out += struct.pack("<2I", p, lo)
for c in CCC: out += struct.pack("<I", c)
for c, d in DIGIT: out += struct.pack("<I", c | d << 24)
open(out_path, "wb").write(out)
print(f"{len(out)} bytes: {len(runs)} runs, {len(singles)} singles, {len(flat)} ces, {len(palette)} palette")

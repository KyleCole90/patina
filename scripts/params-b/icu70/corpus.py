import random, sys
exec(open('ref.py').read())
random.seed(int(sys.argv[1]) if len(sys.argv)>1 else 1)
allcps=list(TABLE.keys())+list(DIGIT.keys())
pools=[list(range(0x20,0x7f)), list(range(0xc0,0x250)), list(range(0x300,0x370)), list(range(0x370,0x400)),
 list(range(0x400,0x530)), list(range(0x5d0,0x5eb)), list(range(0x620,0x64b))+list(range(0x660,0x66a)), list(range(0x900,0x970)),
 list(range(0xe01,0xe5c)), list(range(0x3041,0x3097))+list(range(0x30a1,0x30fb)), list(range(0x4e00,0x9fa0)), list(range(0xac00,0xd7a4)),
 list(range(0x1f600,0x1f650)), [0x30,0x31,0x32,0x39,0x35,0x660,0x661,0xff10,0xff11], [0x20,0x2d,0x27,0x2c,0x2e], allcps]
pools=[[c for c in p if c in TABLE or c in DIGIT or 0xac00<=c<=0xd7a3] for p in pools]
# contraction starters and continuations, combining marks, private use and
# unassigned code points (ref.py doesn't model these; the Rust test does)
con=[[int(x,16) for x in l.split()] for l in open('con.txt')]
pools += [sorted(set(c for l in con for c in l)), sorted(set(c for l in con for c in l)) + sorted(CCC)[:300],
          list(range(0xe000, 0xe100)), [0x378, 0x5ff, 0x2fffe, 0x50000, 0xfffe, 0xffff, 0x10ffff]]
if len(sys.argv)>3: pools=pools[-4:-2]
lines=[]
for n in range(int(sys.argv[2]) if len(sys.argv)>2 else 50000):
    k=random.randint(1,4); ps=[random.choice(pools) for _ in range(k)]
    s=''.join(chr(random.choice(random.choice(ps))) for _ in range(random.randint(1,14)))
    if random.random()<0.2: s=s.title()
    if random.random()<0.1: s=''.join(random.choice('0123456789') for _ in range(random.randint(1,30)))+s
    lines.append(s)
open('corpus_in.txt','w').write(''.join(s.encode().hex()+'\n' for s in lines))

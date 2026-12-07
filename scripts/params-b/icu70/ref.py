import sys, random, subprocess
def ces(halves):
    out=[]; i=0
    while i < len(halves):
        f=halves[i]; s=0
        if i+1 < len(halves) and (halves[i+1] & 0xc0)==0xc0:
            s=halves[i+1]; i+=1
        i+=1
        p=(f&0xffff0000)|(s>>16)
        sec=((f>>8)&0xff)<<8|((s>>8)&0xff)
        ter=(f&0xff)<<8|(s&0x3f)
        out.append((p,(sec<<16)|ter))
    return out
TABLE={}; CCC={}; DIGIT={}
for line in open('ces.txt'):
    a=line.split(); cp=int(a[0],16); typ=int(a[1]); ccc=int(a[2]); dig=int(a[3])
    if ccc: CCC[cp]=ccc
    if typ in (0,17,18): continue
    if dig>=0: DIGIT[cp]=dig; continue
    TABLE[cp]=ces([int(x,16) for x in a[4:]])
CON={}
for line in open('con.txt'):
    a=[int(x,16) for x in line.split()]
    CON.setdefault(a[0],set()).add(a[1])
COMPRESSIBLE=set(int(x,16) for x in open('compressible.txt').read().split()) if len(sys.argv)<2 or sys.argv[1]!='probe' else set()
NUMERIC=0x0f
def numeric_ces(digits):
    out=[]
    rem=digits
    while rem:
        while rem and rem[0]==0: rem=rem[1:]
        if not rem: rem=[0]
        head,rem=rem[:254],rem[254:]
        np=NUMERIC<<24
        if len(head)<=7:
            v=0
            for d in head: v=v*10+d
            fb=2; nb=74
            if v<nb: out.append(np|((fb+v)<<16)); continue
            v-=nb; fb+=nb; nb=40
            if v<nb*254: out.append(np|((fb+v//254)<<16)|((2+v%254)<<8)); continue
            v-=nb*254; fb+=nb; nb=16
            if v<nb*254*254:
                p=np|(2+v%254); v//=254; p|=(2+v%254)<<8; v//=254; p|=(fb+v%254)<<16
                out.append(p); continue
        n=len(head); pairs=(n+1)//2
        p=np|((132-4+pairs)<<16)
        while head[n-1]==0 and head[n-2]==0: n-=2
        it=iter(head[:n])
        if n&1: pair=next(it)
        else: pair=next(it)*10+next(it)
        pair=11+2*pair; shift=8
        rest=list(it)
        for i in range(0,len(rest)-1,2):
            l,r=rest[i],rest[i+1]
            if shift==0:
                p|=pair; out.append(p); p=np; shift=16
            else:
                p|=pair<<shift; shift-=8
            pair=11+2*(l*10+r)
        p|=(pair-1)<<shift; out.append(p)
    return [(p,0x05000500) for p in out]
def hangul(cp):
    i=cp-0xac00; l=0x1100+i//588; v=0x1161+(i%588)//28; t=0x11a7+i%28
    return TABLE[l]+TABLE[v]+(TABLE[t] if i%28 else [])
def elements(s):
    cps=[ord(c) for c in s]; out=[]; i=0
    while i<len(cps):
        c=cps[i]
        if c in CON and i+1<len(cps) and (cps[i+1] in CON[c] or cps[i+1] in CCC): return None
        if c in DIGIT:
            j=i; ds=[]
            while j<len(cps) and cps[j] in DIGIT: ds.append(DIGIT[cps[j]]); j+=1
            out+=numeric_ces(ds); i=j; continue
        if 0xac00<=c<=0xd7a3: out+=hangul(c)
        elif c in TABLE: out+=TABLE[c]
        else: return None
        i+=1
    return out
SEC_COMMON=[5,5+0x20,5+0x40,0x21]; TER_COMMON=[5,5+0x60,5+0xc0,0x61]
def w16(buf,w):
    buf.append(w>>8)
    if w&0xff: buf.append(w&0xff)
def flush(buf,common,w,W):
    if common:
        common-=1
        while common>=W[3]: buf.append(W[1]); common-=W[3]
        buf.append(W[0]+common if w<0x500 else W[2]-common)
    return 0
def key(s):
    els=elements(s)
    if els is None: return None
    els=els+[(1,0x01000100)]
    out=[]; secs=[]; ters=[]; prev=0; cs=0; ct=0
    for p,lo in els:
        if p>1:
            lead=p>>24; comp=lead in COMPRESSIBLE
            if not comp or lead!=(prev>>24):
                if prev:
                    if p<prev:
                        if lead>2: out.append(3)
                    else: out.append(0xff)
                out.append(lead); prev=p if comp else 0
            b=[(p>>16)&0xff,(p>>8)&0xff,p&0xff]
            if b[0]:
                out.append(b[0])
                if b[1]:
                    out.append(b[1])
                    if b[2]: out.append(b[2])
        if lo==0: continue
        s_=lo>>16
        if s_==0: pass
        elif s_==0x500: cs+=1
        else: cs=flush(secs,cs,s_,SEC_COMMON); w16(secs,s_)
        t=lo&0x3f3f
        if t==0x500: ct+=1
        else:
            ct=flush(ters,ct,t,TER_COMMON)
            if t>0x500: t+=0xc000
            w16(ters,t)
        if (lo>>24)==1: break
    return bytes(out+[1]+secs[:-1]+[1]+ters[:-1])

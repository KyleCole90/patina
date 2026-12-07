exec(open('ref.py').read())
ins=open('corpus_in.txt').read().split(); outs=open('corpus_out.txt').read().split('\n')
ok=bad=none=0; shown=0
for i,o in zip(ins,outs):
    s=bytes.fromhex(i).decode(); k=key(s)
    if k is None: none+=1; continue
    if k.hex()==o: ok+=1
    else:
        bad+=1
        if shown<8: shown+=1; print(repr(s), [hex(ord(c)) for c in s][:6], '\n  got ', k.hex(), '\n  want', o)
print('ok',ok,'bad',bad,'none',none)

import re,subprocess,sys,pathlib
root=pathlib.Path(sys.argv[1])/'crates'
srcs={str(p):p.read_text() for p in root.rglob('*.rs') if '/target/' not in str(p)}
consts={}
for f,s in srcs.items():
    for m in re.finditer(r'const (\w+): &(?:\'static )?str = "((?:[^"\\]|\\.)*)";',s):
        consts.setdefault(m.group(1),[]).append((f,m.group(2)))
def resolve(name,f):
    c=consts.get(name,[])
    if len(c)==1: return c[0][1]
    d=pathlib.Path(f).parent
    best=sorted(c,key=lambda x: -len(pathlib.os.path.commonpath([x[0],f])))
    return best[0][1] if best else None
out={}
def add(t,f): out.setdefault(t,set()).add(f.split('crates/')[1])
for f,s in srcs.items():
    for m in re.finditer(r'\bTAGS: &\[&(?:\'static )?str\] = &\[(.*?)\];',s,re.S):
        body=re.sub(r'//[^\n]*','',m.group(1))
        if 'concat!' in body:  # migrate operations
            blk=re.search(r'operations! \{(.*?)\n\}',s,re.S).group(1)
            classes=re.findall(r'"\d{14}" => "([^"]+)"',blk)
            for c in classes: add(f'DataFixup::{c}#run',f); add(f'DataFixup::{c}#process_range',f)
            body=re.sub(r'\$\(concat!.*?\)\*','',body,flags=re.S)
        for t in re.findall(r'"((?:[^"\\]|\\.)*)"',body): add(t,f)
        for ref in re.findall(r'(?:^|[\s,\[])((?:\w+::)*[A-Z_]*TAG)\b',body):
            mods=ref.split('::')[:-1]
            c=[x for x in consts.get(ref.split('::')[-1],[]) if all(('/'+m+'.rs' in x[0] or '/'+m+'/' in x[0]) for m in mods)] if mods else None
            v=c[0][1] if c else resolve(ref.split('::')[-1],f)
            add(v if v else '??'+ref,f)
# services.rs registered() inline lists
s=srcs[str(root/'web/src/job_handlers/services.rs')]
m=re.search(r'fn registered\(\).*?vec!\[(.*?)\]\s*\}',s,re.S)
for t in re.findall(r'"((?:[^"\\]|\\.)*)"',m.group(1)): add(t,str(root/'web/src/job_handlers/services.rs'))
add(consts['TAG'] and resolve('TAG',str(root/'web/src/job_handlers/services/web_snapshot.rs')),str(root/'web/src/job_handlers/services.rs'))
for t in re.findall(r'const INCOMING: &\[&str\] = &\[(.*?)\]',s): 
    for x in re.findall(r'"([^"]+)"',t): add(x,str(root/'web/src/job_handlers/services.rs'))
for t,fs in sorted(out.items()): print(t+'\t'+','.join(sorted(fs)))

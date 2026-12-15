#!/usr/bin/env python3
"""Print VERB\tPATH for every `.route(...)` call in the Rust web crates
(canvas-web and its split-out crates: pass each src/ dir).

Reads the axum routers as source text: the path is a string literal or a
`&format!` over `let` string bindings in the same file; the verbs are the
`get(`/`post(`/... calls in the method router argument.
"""
import re, sys, pathlib

srcs = [pathlib.Path(a) for a in sys.argv[1:]] or sorted(pathlib.Path("rust/crates").glob("web*/src"))
VERB = re.compile(r"(?<![\w:])(get|post|put|patch|delete|head|options)\(")
STR = re.compile(r'"((?:[^"\\]|\\.)*)"')

def balanced(text, i):
    depth = 0
    for j in range(i, len(text)):
        c = text[j]
        if c == '"':
            m = STR.match(text, j)
            if m: continue
        if c == "(": depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0: return text[i + 1:j]
    return None

def split_first_arg(args):
    depth = 0; ins = False
    for k, c in enumerate(args):
        if c == '"' and (k == 0 or args[k-1] != "\\"): ins = not ins
        if ins: continue
        if c in "([{": depth += 1
        elif c in ")]}": depth -= 1
        elif c == "," and depth == 0: return args[:k], args[k+1:]
    return args, ""

out = set()
for f in sorted(f for src in srcs for f in src.rglob("*.rs")):
    text = re.sub(r"\b(axum::)?routing::", "", f.read_text())
    lets = dict(re.findall(r'let\s+(\w+)\s*(?::\s*&str)?\s*=\s*"([^"]*)"', text))
    lets.update(re.findall(r'const\s+(\w+)\s*:\s*&str\s*=\s*"([^"]*)"', text))
    for m in re.finditer(r"\.route\(", text):
        args = balanced(text, m.end() - 1)
        if args is None: continue
        first, rest = split_first_arg(args)
        first = first.strip()
        s = STR.search(first)
        if not s:
            print(f"unparsed {f}: {first[:60]}", file=sys.stderr); continue
        path = s.group(1)
        if "format!" in first:
            path = re.sub(r"(?<!\{)\{(\w+)\}(?!\})", lambda x: lets.get(x.group(1), "{?" + x.group(1) + "}"), path)
            path = path.replace("{{", "{").replace("}}", "}")
            if "{?" in path: print(f"unresolved {f}: {path}", file=sys.stderr)
        for v in set(VERB.findall(rest)):
            out.add((v.upper(), path))
for v, p in sorted(out):
    print(f"{v}\t{p}")

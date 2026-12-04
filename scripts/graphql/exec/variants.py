#!/usr/bin/env python3
"""Variant documents for the GraphQL executor's gate 1.

Reads the known documents (`const DOC_*: &str = r#"..."#`) from the Rust
resolvers and prints, for each, documents Rust has no hash for:
  reorder:  every selection set reversed
  alias:    every existing alias renamed (Rails caps the alias count)
  subset:   the first leaf field of every set of 2 or more dropped
  typename: `__typename` added to every selection set
Usage: variants.py <src dir>  ->  JSON lines {op, kind, mutation, vars, doc}
"""
import glob, json, re, sys

TOK = re.compile(r'\s+|,|#[^\n]*|"""(?:\\"|.)*?"""|"(?:\\.|[^"\\])*"|\.\.\.|[!$&():=@\[\]{|}]|[-+.\w]+', re.S)

def lex(s):
    out, i = [], 0
    while i < len(s):
        m = TOK.match(s, i)
        if not m: raise ValueError(s[i:i+20])
        t = m.group(0); i = m.end()
        if not (t.isspace() or t == "," or t.startswith("#")): out.append(t)
    return out

class P:
    def __init__(s, toks): s.t, s.i = toks, 0
    def peek(s, k=0): return s.t[s.i+k] if s.i+k < len(s.t) else None
    def take(s): s.i += 1; return s.t[s.i-1]
    def balanced(s, o, c):
        out, d = [], 0
        while True:
            t = s.take(); out.append(t)
            d += (t == o) - (t == c)
            if d == 0: return out
    def dirs(s):
        out = []
        while s.peek() == "@":
            out += [s.take(), s.take()]
            if s.peek() == "(": out += s.balanced("(", ")")
        return out
    def selset(s):
        assert s.take() == "{"
        items = []
        while s.peek() != "}":
            if s.peek() == "...":
                head = [s.take()]
                if s.peek() == "on": head += [s.take(), s.take()]
                elif s.peek() not in ("@", "{"):
                    head.append(s.take()); head += s.dirs(); items.append(["spread", head, None, None]); continue
                head += s.dirs(); items.append(["inline", head, None, s.selset()])
            else:
                name = s.take(); alias = None
                if s.peek() == ":": s.take(); alias, name = name, s.take()
                rest = s.balanced("(", ")") if s.peek() == "(" else []
                rest += s.dirs()
                sub = s.selset() if s.peek() == "{" else None
                items.append(["field", [name] + rest, alias, sub])
        s.take(); return items
    def doc(s):
        defs = []
        while s.peek():
            head = []
            while s.peek() != "{":
                head.append(s.take())
            defs.append([head, s.selset()])
        return defs

def show(items):
    out = []
    for kind, head, alias, sub in items:
        h = tight(head) if kind != "field" else ((alias + ": ") if alias else "") + tight(head)
        out.append(h + (" " + show(sub) if sub is not None else ""))
    return "{ " + " ".join(out) + " }"

def walk(items, f):
    for it in items:
        if it[3] is not None: walk(it[3], f)
    f(items)

def reorder(items):
    items.reverse()
def alias(items):
    for it in items:
        if it[0] == "field" and it[2]: it[2] = "z_" + it[2]
def subset(items):
    leaves = [i for i, it in enumerate(items) if it[0] == "field" and it[3] is None]
    if len(items) >= 2 and leaves: del items[leaves[0]]
def typename(items):
    if not any(it[0] == "field" and it[1][0] == "__typename" and not it[2] for it in items):
        items.append(["field", ["__typename"], None, None])

def tight(toks):
    out = ""
    for t in toks:
        if out and not (out.endswith("$") or t in ("!", "]", ")", ":") or out.endswith(("[", "("))): out += " "
        out += t
    return out

def render(defs):
    return "\n".join(tight(h) + " " + show(s) for h, s in defs)

def main():
    seen = set()
    for f in sorted(glob.glob(sys.argv[1] + "/ops_*.rs")):
        src = open(f).read()
        for m in re.finditer(r'const (DOC_\w+): &str =\s*r(#+)"(.*?)"\2;', src, re.S):
            text = m.group(3)
            if text in seen: continue
            seen.add(text)
            try: defs = P(lex(text)).doc()
            except Exception as e: continue
            head = defs[0][0]
            if head[0] not in ("query", "mutation") or len(head) < 2: continue
            op = head[1]
            vars_, i = [], 0
            while i < len(head):
                if head[i] == "$" and i + 2 < len(head) and head[i + 2] == ":":
                    j = i + 3
                    while j < len(head) and head[j] not in ("$", ")", "=", "@"): j += 1
                    vars_.append((head[i + 1], "".join(head[i + 3:j]))); i = j
                else: i += 1
            for kind, fn in (("reorder", reorder), ("alias", alias), ("subset", subset), ("typename", typename)):
                d = [[h, json.loads(json.dumps(s))] for h, s in defs]
                for _, s in d: walk(s, fn)
                print(json.dumps({"op": op, "kind": kind, "mutation": head[0] == "mutation", "vars": vars_,
                                  "doc": render(d), "known": text, "const": m.group(1)}))
main()

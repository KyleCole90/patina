#!/usr/bin/env python3
"""Collect every GraphQL document the UI sends, as the server receives it.

Reads gql`...`/graphql`...` templates in ui/ and packages/ (tests, mocks and
stories excluded) plus the persisted .graphql queries. Interpolations are
dropped and each `...Fragment` spread is resolved by name, preferring a
definition in the same file, then the same ui/<kind>/<package>.
A `${cond ? 'a' : 'b'}` interpolation yields one document per branch.

Usage: extract.py <repo> > docs.json
"""
import json, re, subprocess, sys

repo = sys.argv[1]
EXCL = (".md", "Mocks.", ".test.", "/__tests__/", "/__mocks__/", ".stories.", "/jest/", "/test/", "/fixtures/")
files = subprocess.run(
    ["git", "-C", repo, "grep", "-lE", r"(gql|graphql)`", "--", "ui", "packages"],
    capture_output=True, text=True).stdout.split()
files = [f for f in files if not any(e in f for e in EXCL)]

TAG = re.compile(r"\b(gql|graphql)`")

def template(src, i):
    """src[i] is just after the opening backtick: return (parts, end)."""
    parts, buf = [], []
    while i < len(src):
        c = src[i]
        if c == "\\":
            buf.append(src[i + 1]); i += 2; continue
        if c == "`":
            parts.append(("s", "".join(buf))); return parts, i + 1
        if c == "$" and src[i + 1] == "{":
            parts.append(("s", "".join(buf))); buf = []
            depth, j = 1, i + 2
            while depth:
                ch = src[j]
                if ch == "{": depth += 1
                elif ch == "}": depth -= 1
                elif ch in "'\"":
                    k = j + 1
                    while src[k] != ch: k += 2 if src[k] == "\\" else 1
                    j = k
                j += 1
            parts.append(("e", src[i + 2:j - 1])); i = j; continue
        buf.append(c); i += 1
    raise ValueError("unterminated template")

COND = re.compile(r"^\s*[\w.?]+\s*\?\s*'([^']*)'\s*:\s*'([^']*)'\s*$")
IDENT = re.compile(r"^\s*([A-Za-z_]\w*)\s*$")

def consts(src):
    """`const NAME = <literal or !!flag>` at the top level of a file."""
    out = {}
    for m in re.finditer(r"^(?:export\s+)?const\s+(\w+)\s*=\s*(.+?)\s*$", src, re.M):
        name, v = m.groups()
        if re.fullmatch(r"-?\d+(\.\d+)?|true|false", v):
            out[name] = [v]
        elif re.fullmatch(r"'[^']*'|\"[^\"]*\"", v):
            out[name] = [v[1:-1]]
        elif v.startswith("!!"):
            out[name] = ["true", "false"]
    for m in re.finditer(r"^(?:export\s+)?const\s+(\w+)\s*=\s*`([^`$]*)`", src, re.M):
        out[m.group(1)] = [m.group(2)]
    return out

def variants(parts, known):
    out = [("", "")]
    for kind, v in parts:
        if kind == "s":
            out = [(t + v, note) for t, note in out]
            continue
        m, i = COND.match(v), IDENT.match(v)
        choices = m.groups() if m else known.get(i.group(1)) if i else None
        if choices:
            label = (v.split("?")[0] if m else v).strip()
            if len(choices) == 1:
                out = [(t + choices[0], note) for t, note in out]
            else:
                out = [(t + c, note + f"[{label}={c if not m else k == 0}]")
                       for t, note in out for k, c in enumerate(choices)]
    return out

DEF = re.compile(r"\b(query|mutation|subscription|fragment)\s+(\w+)")

def defs_of(text):
    out, depth, seg, i = [], 0, 0, 0
    while i < len(text):
        c = text[i]
        if c == "#":
            j = text.find("\n", i); i = len(text) if j < 0 else j; continue
        if c == '"':
            if text.startswith('"""', i):
                i = text.find('"""', i + 3) + 3; continue
            k = i + 1
            while text[k] != '"': k += 2 if text[k] == "\\" else 1
            i = k + 1; continue
        if c in "({[": depth += 1
        elif c in ")}]":
            depth -= 1
            if depth == 0 and c == "}":
                out.append(text[seg:i + 1].strip()); seg = i + 1
        i += 1
    return [d for d in out if d]

def head(d):
    m = DEF.match(d.lstrip())
    if m: return m.group(1), m.group(2)
    return ("query", "") if d.lstrip().startswith("{") else (None, None)

ops, frags = [], {}
def add(path, line, text, note, const=None):
    for d in defs_of(text):
        kind, name = head(d)
        if kind == "fragment":
            frags.setdefault(name, []).append((path, d))
        elif kind:
            ops.append({"file": path, "line": line, "kind": kind, "name": name, "variant": note,
                        "const": const, "body": d})

for f in files:
    src = open(f"{repo}/{f}", encoding="utf-8").read()
    known = consts(src)
    for m in TAG.finditer(src):
        try:
            parts, _ = template(src, m.end())
        except Exception as e:
            print(f"skip {f}: {e}", file=sys.stderr); continue
        line = src.count("\n", 0, m.start()) + 1
        before = src[max(0, m.start() - 200):m.start()]
        c = re.search(r"\b(?:const|let|var)\s+(\w+)\s*(?::[^=]*)?=\s*$", before)
        inline = re.search(r"(\w+)\s*(?:<[^(]*>)?\(\s*$", before)
        const = c.group(1) if c else f"({inline.group(1)}" if inline else None
        for text, note in variants(parts, known):
            add(f, line, text, note, const)
pq = subprocess.run(["git", "-C", repo, "ls-files", "ui/*.graphql", "packages/*.graphql"],
                    capture_output=True, text=True).stdout.split()
for f in pq:
    add(f, 1, open(f"{repo}/{f}", encoding="utf-8").read(), "")

# How each document constant is sent: apollo-client adds __typename to every
# selection set, executeQuery (graphql-request) sends the document as written.
ui = subprocess.run(["git", "-C", repo, "grep", "-lE", r"executeQuery|useQuery|useMutation|query:|mutation:|useLazyQuery|useSuspenseQuery",
                     "--", "ui", "packages"], capture_output=True, text=True).stdout.split()
ui = [f for f in ui if not any(e in f for e in EXCL)]
usage = {}
APOLLO = r"(useQuery|useMutation|useLazyQuery|useSuspenseQuery|useBackgroundQuery|readQuery|writeQuery)\s*(<[^>]*>)?\(\s*{n}\b|\b(query|mutation)\s*[:=]\s*\{{?\s*{n}\b"
PLAIN = r"(executeQuery|platformExecuteQuery|request)\s*(<[^(]*>)?\(\s*{n}\b"
srcs = {f: open(f"{repo}/{f}", encoding="utf-8").read() for f in ui}
def sent_as(const):
    if const and const.startswith("("):
        call = const[1:]
        return ["plain"] if "xecuteQuery" in call or call == "request" else ["apollo"] if call.startswith("use") else []
    if const in usage: return usage[const]
    kinds = set()
    if const:
        for text in srcs.values():
            if const not in text: continue
            if re.search(APOLLO.format(n=re.escape(const)), text): kinds.add("apollo")
            if re.search(PLAIN.format(n=re.escape(const)), text): kinds.add("plain")
    usage[const] = sorted(kinds)
    return usage[const]

def pkg(p): return "/".join(p.split("/")[:3])
SPREAD = re.compile(r"\.\.\.\s*(?!on\b)([A-Za-z_]\w*)")

def pick(name, path):
    cands = frags.get(name)
    if not cands: return None, f"missing fragment {name}"
    texts = {t for _, t in cands}
    for pref in (lambda p: p == path, lambda p: pkg(p) == pkg(path), lambda p: True):
        hit = [t for p, t in cands if pref(p)]
        if hit:
            return hit[0], (f"ambiguous fragment {name}" if len(texts) > 1 and len({*hit}) > 1 else None)

def with_typename(doc):
    """apollo-client's addTypenameToDocument: append `__typename` to every
    selection set except an operation's root, unless it selects one."""
    out, stack, paren, i = [], [], 0, 0
    while i < len(doc):
        c = doc[i]
        if c == '"':
            j = doc.find('"""', i + 3) + 3 if doc.startswith('"""', i) else i + 1
            if not doc.startswith('"""', i):
                while doc[j] != '"': j += 2 if doc[j] == "\\" else 1
                j += 1
            out.append(doc[i:j]); i = j; continue
        if c == "#":
            j = doc.find("\n", i); j = len(doc) if j < 0 else j
            out.append(doc[i:j]); i = j; continue
        if c == "(": paren += 1
        elif c == ")": paren -= 1
        elif c == "{" and not paren:
            start = "".join(out).rstrip()
            root = not stack and not re.search(r"\bfragment\s+\w+\s+on\s+\w+(\s*@[^{]*)?$", start)
            stack.append((root, len(out)))
        elif c == "}" and not paren:
            root, at = stack.pop()
            body = "".join(out[at + 1:])
            while re.search(r"\{[^{}]*\}", body):
                body = re.sub(r"\{[^{}]*\}", "", body)
            if not root and not re.search(r"(?<![\w.])__typename\b", body):
                out.append(" __typename ")
        out.append(c); i += 1
    return "".join(out)

out, seen = [], set()
for op in ops:
    body, need, done, warns = op["body"], [], [], []
    need = SPREAD.findall(body)
    parts = [body]
    while need:
        n = need.pop(0)
        if n in done: continue
        done.append(n)
        t, w = pick(n, op["file"])
        if w: warns.append(w)
        if t:
            parts.append(t); need += SPREAD.findall(t)
    doc = "\n\n".join(parts)
    key = (op["name"], doc)
    if key in seen: continue
    seen.add(key)
    out.append({**{k: op[k] for k in ("file", "line", "kind", "name", "variant", "const")},
                "sent": sent_as(op["const"]) if not op["file"].endswith(".graphql") else ["plain"],
                "warnings": warns, "doc": doc,
                "apollo_doc": with_typename(doc)})
json.dump(out, sys.stdout, indent=1)
print(f"{len(out)} documents, {len(frags)} fragment names", file=sys.stderr)

"""Modules, items and item-level references of a Rust crate, read as text.

No rustc: comments and literals are blanked, then `mod` declarations give the
module tree, top-level items are split at depth-0 `;`/`}`, and references are
resolved by name (`crate::`/`super::`/`self::` paths, `use` imports, globs and
re-exports). It over-approximates (any same-named item counts), which only
moves a little extra code into canvas-web-core; what it misses, the compiler
reports.
"""

import os
import re

def strip(src):
    """Blank comments, string and char literals, keeping offsets and newlines."""
    out = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            out.append(" " * (j - i))
            i = j
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            out.append(re.sub(r"[^\n]", " ", src[i:j]))
            i = j
        elif (c == "r" or (c == "b" and src.startswith("br", i))) and re.match(r'b?r#*"', src[i:i + 300]) and not (i and (src[i - 1].isalnum() or src[i - 1] == "_")):
            m = re.match(r'b?r(#*)"', src[i:])
            close = '"' + m.group(1)
            j = src.find(close, i + m.end())
            j = n if j < 0 else j + len(close)
            out.append('"' + re.sub(r"[^\n]", " ", src[i + 1:j - 1]) + '"')
            i = j
        elif c == '"' or (c == "b" and src.startswith('b"', i) and not (i and (src[i - 1].isalnum() or src[i - 1] == "_"))):
            j = i + (2 if c == "b" else 1)
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            j += 1
            out.append('"' + re.sub(r"[^\n]", " ", src[i + 1:j - 1]) + '"')
            i = j
        elif c == "'":
            m = re.match(r"'(\\.[^']*|[^\\'])'", src[i:i + 12])
            if m:
                out.append(" " * m.end())
                i += m.end()
            else:  # lifetime or label
                out.append(c)
                i += 1
        else:
            out.append(c)
            i += 1
    return "".join(out)


MOD_RE = re.compile(r"((?:#\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(\w+)\s*([;{])")
PATH_ATTR = re.compile(r'#\[path\s*=\s*"([^"]+)"\]')


class Module:
    def __init__(self, path, file, mod_rs, start=0, end=None):
        self.path = path  # tuple of names below the crate root
        self.file = file  # relative to src
        self.mod_rs = mod_rs  # children live in the file's own directory
        self.start, self.end = start, end  # byte span inside file (inline mods)
        self.children = {}
        self.uses = {}  # name -> absolute path tuple (from `use` statements)
        self.globs = []  # absolute module paths glob-imported (`use x::*`)
        self.parent = None
        self.cfg_test = False


class Crate:
    def __init__(self, src_dir):
        self.src = src_dir
        self.mods = {}  # path tuple -> Module
        self.files = {}  # file -> (stripped text, raw text)
        root = Module((), "lib.rs", True)
        self._load(root)

    def text(self, f):
        if f not in self.files:
            raw = open(os.path.join(self.src, f)).read()
            self.files[f] = (strip(raw), raw)
        return self.files[f][0]

    def _child_dir(self, m):
        d = os.path.dirname(m.file)
        if m.mod_rs:
            return d
        return os.path.join(d, os.path.splitext(os.path.basename(m.file))[0])

    def _load(self, m, inline_dir=None):
        self.mods[m.path] = m
        t = self.text(m.file)
        start = m.start
        end = len(t) if m.end is None else m.end
        base = inline_dir if inline_dir is not None else self._child_dir(m)
        i = start
        depth = 0
        while i < end:
            mm = MOD_RE.search(t, i, end)
            if not mm:
                break
            # only declarations at depth 0 of this module's body
            seg = t[i:mm.start()]
            depth += seg.count("{") - seg.count("}")
            if depth != 0:
                i = mm.end()
                if mm.group(3) == "{":
                    depth += 1
                continue
            attrs, name, kind = mm.group(1), mm.group(2), mm.group(3)
            cfg_test = "cfg(test)" in attrs
            pa = PATH_ATTR.search(self.files[m.file][1][mm.start():mm.end()])
            if kind == ";":
                if pa:
                    rel = os.path.normpath(os.path.join(base if inline_dir is not None else os.path.dirname(m.file), pa.group(1)))
                    c = Module(m.path + (name,), rel, True)
                else:
                    cand = os.path.join(base, name + ".rs")
                    if os.path.exists(os.path.join(self.src, cand)):
                        c = Module(m.path + (name,), cand, False)
                    else:
                        c = Module(m.path + (name,), os.path.join(base, name, "mod.rs"), True)
                c.parent, c.cfg_test = m, cfg_test or m.cfg_test
                m.children[name] = c
                self._load(c)
                i = mm.end()
            else:
                # inline module: find matching brace
                j, d = mm.end(), 1
                while d and j < len(t):
                    if t[j] == "{":
                        d += 1
                    elif t[j] == "}":
                        d -= 1
                    j += 1
                c = Module(m.path + (name,), m.file, False, mm.end(), j - 1)
                c.parent, c.cfg_test = m, cfg_test or m.cfg_test
                c.decl = (mm.start() + len(mm.group(0)) - len(mm.group(0).lstrip()), j)
                m.children[name] = c
                self._load(c, os.path.join(base, name))
                i = j
        self._parse_uses(m)

    def body_spans(self, m):
        """Spans of m's own text, excluding inline child modules."""
        t = self.text(m.file)
        s, e = m.start, len(t) if m.end is None else m.end
        holes = sorted(c.decl for c in m.children.values() if c.file == m.file and c.end is not None)
        out, cur = [], s
        for hs, he in holes:
            out.append((cur, hs))
            cur = he
        out.append((cur, e))
        return out

    def own_text(self, m):
        t = self.text(m.file)
        return "".join(t[a:b] if a < b else "" for a, b in self.body_spans(m))

    def _parse_uses(self, m):
        body = self.own_text(m)
        for um in re.finditer(r"\buse\s+([^;]+);", body):
            for path, alias in expand_use(um.group(1)):
                ab = self.absolutize(m, path)
                if ab is None:
                    continue
                if alias == "*":
                    m.globs.append(ab)
                else:
                    m.uses[alias] = ab

    def absolutize(self, m, path):
        """Path tuple as written in module m -> absolute tuple, or None if external."""
        if not path:
            return None
        if path[0] == "crate":
            return tuple(path[1:])
        if path[0] in ("self", "super"):
            cur = m.path
            p = list(path)
            if p[0] == "self":
                p = p[1:]
            while p and p[0] == "super":
                cur = cur[:-1]
                p = p[1:]
            return tuple(cur) + tuple(p)
        if path[0] in m.children:
            return m.path + tuple(path)
        if path[0] in m.uses:
            return m.uses[path[0]] + tuple(path[1:])
        return None


def expand_use(tree):
    """'a::{b, c::d as e, f::*}' -> [(('a','b'),'b'), (('a','c','d'),'e'), (('a','f'),'*')]"""
    tree = re.sub(r"\s+as\s+", "@", tree)
    tree = re.sub(r"\s+", "", tree).lstrip(":")
    out = []

    def rec(prefix, s):
        parts, d, cur = [], 0, ""
        for ch in s:
            if ch == "{":
                d += 1
            elif ch == "}":
                d -= 1
            if ch == "," and d == 0:
                parts.append(cur)
                cur = ""
            else:
                cur += ch
        parts.append(cur)
        for p in parts:
            if not p:
                continue
            if "{" in p:
                k = p.index("{")
                head = p[:k].rstrip(":")
                hp = tuple(x for x in head.split("::") if x)
                rec(prefix + hp, p[k + 1:p.rindex("}")])
                continue
            alias = None
            if "@" in p:
                p, alias = p.split("@", 1)
            segs = tuple(x for x in p.split("::") if x)
            if segs[-1] == "*":
                out.append((prefix + segs[:-1], "*"))
            elif segs[-1] == "self":
                full = prefix + segs[:-1]
                out.append((full, alias or full[-1]))
            else:
                out.append((prefix + segs, alias or segs[-1]))

    rec((), tree)
    return out


ITEM_KW = re.compile(
    r"\s*(?:#!?\[[^\]]*(?:\[[^\]]*\][^\]]*)*\]\s*)*"  # attributes
    r"(?:pub(?:\s*\([^)]*\))?\s+)?"
    r"(?:(?:default|unsafe|async|const|extern(?:\s*\"[^\"]*\")?)\s+)*"
    r"(fn|struct|enum|union|trait|impl|type|const|static|use|mod|macro_rules!|extern\s+crate|[A-Za-z_][\w:]*!)"
    r"\s*([A-Za-z_]\w*)?"
)


class Item:
    def __init__(self, mod, kind, name, start, end):
        self.mod, self.kind, self.name, self.start, self.end = mod, kind, name, start, end


def split_items(t, start, end):
    """Top-level items of t[start:end] as (start, end, kind, name)."""
    items = []
    i = start
    while i < end:
        # skip whitespace
        while i < end and t[i].isspace():
            i += 1
        if i >= end:
            break
        m = ITEM_KW.match(t, i)
        kind = m.group(1) if m else None
        name = m.group(2) if m else None
        # the end: `;` at depth 0, or the `}` back to depth 0 of a brace item
        # (`struct S { .. }` ends at its brace, `struct S(..);` at the `;`)
        j, d = (m.end() if m else i), 0
        brace_item = kind in ("fn", "trait", "impl", "enum", "union", "mod") or (kind and kind.endswith("!"))
        while j < end:
            ch = t[j]
            if ch in "([{":
                d += 1
            elif ch in ")]}":
                d -= 1
                if d == 0 and ch == "}" and (brace_item or kind == "struct"):
                    j += 1
                    break
            elif ch == ";" and d == 0:
                j += 1
                break
            j += 1
        items.append((i, j, kind, name))
        i = j
    return items


_GEN = r"(?:<(?:[^<>]|<(?:[^<>]|<[^<>]*>)*>)*>)?"
IMPL_HEAD = re.compile(r"impl\s*" + _GEN + r"\s*(?:!?([\w:]+)" + _GEN + r"\s+for\s+)?&?(?:'\w+\s+)?(?:mut\s+)?(?:dyn\s+)?([\w:]+)")
PATH_OR_IDENT = re.compile(r"(?<![\w:.'])((?:[A-Za-z_]\w*\s*::\s*)*[A-Za-z_]\w*)")


def build_items(c):
    """Fill m.items (list of Item) and m.by_name for every module; an inline
    module is an item of its parent too (kind imod, or tmod under cfg(test)),
    and an impl block hangs off its type and trait (`.impls`)."""
    for m in c.mods.values():
        t = c.text(m.file)
        m.items, m.by_name = [], {}
        for a, b in c.body_spans(m):
            for s, e, kind, name in split_items(t, a, b):
                if kind is None and t[s:e].strip() == "":
                    continue
                if kind in ("use", "mod") and not (kind == "mod" and t[s:e].rstrip().endswith("}")):
                    continue  # imports and file-module declarations aren't nodes
                if kind == "mod":
                    continue  # inline modules are modules of their own
                it = Item(m, kind, None if kind == "impl" else name, s, e)
                names = [it.name] if it.name else []
                if kind and kind.endswith("!") and kind != "macro_rules!":
                    it.name, names = None, macro_item_names(t[s:e])
                m.items.append(it)
                for nm in names:
                    m.by_name.setdefault(nm, []).append(it)
        for ch in m.children.values():
            if ch.file == m.file and ch.end is not None:
                it = Item(m, "tmod" if ch.cfg_test else "imod", ch.path[-1], ch.decl[0], ch.decl[1])
                it.child = ch
                m.items.append(it)
        m.items.sort(key=lambda it: it.start)
    for m in c.mods.values():
        t = c.text(m.file)
        for it in m.items:
            if it.kind != "impl":
                continue
            im = IMPL_HEAD.match(t, t.index("impl", it.start))
            if not im:
                continue
            for p in (im.group(1), im.group(2)):
                if not p:
                    continue
                segs = tuple(x for x in p.split("::") if x)
                ab = c.absolutize(m, segs) if len(segs) > 1 else m.path + segs
                for tgt in lookup(c, ab) if ab else []:
                    tgt.impls = getattr(tgt, "impls", []) + [it]


def lookup(c, ab, seen=None, via=None):
    """Absolute path (module path + item name...) -> items. `via` collects the
    (module path, name) imports the path goes through."""
    seen = seen or set()
    if ab in seen or not ab:
        return []
    seen.add(ab)
    cur = c.mods[()]
    i = 0
    while i < len(ab) and ab[i] in cur.children:
        cur = cur.children[ab[i]]
        i += 1
    if i == len(ab):
        return []  # a module, not an item
    name = ab[i]
    if name in cur.by_name:
        return cur.by_name[name]
    if name in cur.uses:
        if via is not None:
            via.append((cur.path, name))
        return lookup(c, cur.uses[name] + ab[i + 1:], seen, via)
    for g in cur.globs:
        r = lookup(c, g + (name,) + ab[i + 1:], seen, via)
        if r:
            return r
    return []


def item_refs(c, it, via=None):
    """Items referenced by item `it`; `via` collects the imports used on the way."""
    m = it.mod
    t = c.text(m.file)[it.start:it.end]
    out = []
    for name in format_args(c.files[m.file][1][it.start:it.end]):
        out += lookup(c, m.path + (name,), via=via)
    for pm in PATH_OR_IDENT.finditer(t):
        segs = tuple(s.strip() for s in pm.group(1).split("::"))
        if len(segs) == 1:
            out += lookup(c, m.path + segs, via=via)
            continue
        ab = c.absolutize(m, segs)
        if ab is None:
            out += lookup(c, m.path + segs[:1], via=via)  # `Type::assoc` for a type in scope
            continue
        # the path may name an item followed by an associated item (T::new)
        for k in range(len(ab), 0, -1):
            v = []
            r = lookup(c, ab[:k], via=v)
            if r:
                if via is not None:
                    via += v
                out += r
                break
    return out


def macro_item_names(text):
    """Names an item-position macro invocation likely defines."""
    k = min(i for i in (text.find("("), text.find("{"), text.find("[")) if i >= 0)
    body = text[k + 1:]
    if text[k] == "(":
        mm = re.match(r"\s*([A-Za-z_]\w*)", body)
        return [mm.group(1)] if mm else []
    names = re.findall(r"\bstatic\s+([A-Za-z_]\w*)", body)
    names += [w for w in re.findall(r"\b[a-z][a-z0-9]*_[a-z0-9_]*\b", body)]
    return sorted(set(names))


FORMAT_ARG = re.compile(r"(?<!\{)\{([A-Za-z_]\w*)(?:[:}])")


def format_args(raw):
    """Identifiers captured by inline format arguments (`"{name}"`), which strip() blanks."""
    return set(FORMAT_ARG.findall(raw))

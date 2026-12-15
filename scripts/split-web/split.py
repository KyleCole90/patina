#!/usr/bin/env python3
"""Split rust/crates/web (canvas-web) into per-area crates.

  python3 rust/scripts/split-web/split.py [repo-root]

Produces:
  rust/crates/web-core   canvas-web-core: everything outside src/routes/, plus
                         every route item another area crate uses (and what
                         those items use, transitively)
  rust/crates/web-<g>    canvas-web-<g>: the rest of the areas groups.txt maps
                         to <g>; depends on canvas-web-core only
  rust/crates/web        canvas-web: `app()` and the route table, which name
                         every area crate

Files keep their path under src/, so `crate::` paths still resolve: each area
crate glob-imports canvas-web-core at its root and in every module the two
share. Items moved into core become `pub`. No logic changes; the one hand fix
(api::reroute naming the route table) is a string replacement below.

Idempotent: a tree that already has rust/crates/web-core is left alone.
"""

import os
import re
import shutil
import subprocess
import sys
from collections import defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import modgraph as mg  # noqa: E402

ROOT = os.path.abspath(sys.argv[1]) if len(sys.argv) > 1 else subprocess.check_output(
    ["git", "-C", HERE, "rev-parse", "--show-toplevel"], text=True).strip()
RUST = os.path.join(ROOT, "rust")
CRATES = os.path.join(RUST, "crates")
WEB = os.path.join(CRATES, "web")
SRC = os.path.join(WEB, "src")
CORE = "core"
APP = "web"


def die(msg):
    sys.exit("split-web: " + msg)


def read_lines(name):
    path = os.path.join(HERE, name)
    if not os.path.exists(path):
        return []
    return [x for x in (line.split("#", 1)[0].strip() for line in open(path)) if x]


def read_map(name):
    return {k.strip(): v.strip() for k, _, v in (x.partition(":") for x in read_lines(name))}


def crate_dir(side):
    return WEB if side == APP else os.path.join(CRATES, "web-" + side)


def crate_name(side):
    return "canvas-web" if side == APP else "canvas-web-" + side


def lib_name(side):
    return crate_name(side).replace("-", "_")


# ---------------------------------------------------------------- analysis

def analyze():
    c = mg.Crate(SRC)
    mg.build_items(c)
    groups = read_map("groups.txt")
    areas = set(c.mods[("routes",)].children)
    missing = sorted(a for a in areas if a not in groups and not c.mods[("routes", a)].cfg_test)
    if missing:
        die("areas missing from groups.txt: " + ", ".join(missing))

    items = [it for m in c.mods.values() for it in m.items]

    def home(it):
        p = it.mod.path
        while p and c.mods[p].end is not None:  # inline module: its file module decides
            p = p[:-1]
        if p == ():
            return APP if it.name == "app" else CORE
        if p == ("routes",):
            return APP if it.name in ("table", "table_tests") else CORE
        if p[0] != "routes":
            return CORE
        return groups[p[1]]

    for it in items:
        it.home = home(it)

    # references; an inline module is one unit with its contents
    refs = {}
    owner = {}  # item inside an inline module -> the module's item

    def unit(it):
        while it in owner:
            it = owner[it]
        return it

    for it in items:
        if it.kind in ("imod", "tmod"):
            for sub in all_items(it.child):
                owner[sub] = it
    vias = {}
    for it in items:
        v = []
        rs = set(mg.item_refs(c, it, v))
        vias.setdefault(unit(it), set()).update(v)
        if it.kind in ("imod", "tmod") or it.mod.cfg_test:
            continue
        rs |= set(getattr(it, "impls", []))
        refs.setdefault(unit(it), set()).update(unit(r) for r in rs if not r.mod.cfg_test)
    for it in items:
        refs.setdefault(it, set())
        for imp in getattr(it, "impls", []):
            refs[it].add(unit(imp))

    # core.txt: items the analysis misses (`routes::area::module::item`, one a line)
    force = set()
    for path in read_lines("core.txt"):
        found = mg.lookup(c, tuple(path.split("::")))
        if not found:
            die("core.txt names nothing: " + path)
        force.update(unit(f) for f in found)

    seeds = [it for it in items if it.home == CORE and unit(it) is it and it.kind != "tmod" and not it.mod.cfg_test]
    seeds += sorted(force, key=id)
    for it in items:
        if unit(it) is not it or it.home in (CORE, APP):
            continue
        for r in refs[it]:
            if r.home not in (CORE, APP, it.home):
                seeds.append(r)
    core = set()
    stack = list(seeds)
    while stack:
        it = stack.pop()
        if it in core or it.home == APP:
            continue
        core.add(it)
        for r in refs[it]:
            if r.home == APP:
                if (it.mod.path, r.name) != (("api",), "table"):
                    die(f"core item {it.mod.path}::{it.name} uses the router item {r.name}")
                continue
            stack.append(r)
    return c, groups, items, refs, core, unit, vias


def all_items(m):
    out = []
    for it in m.items:
        out.append(it)
        if it.kind in ("imod", "tmod"):
            out += all_items(it.child)
    return out


# ---------------------------------------------------------------- emission

VIS_RESTRICTED = re.compile(r"\bpub\s*\(\s*(?:crate|super|self|in\s+[\w:\s]+?)\s*\)")
ATTRS = re.compile(r"(?:#\[[^\]]*(?:\[[^\]]*\][^\]]*)*\]\s*)*")
HEADER = re.compile(r"(?:\s|#!\[[^\]]*(?:\[[^\]]*\][^\]]*)*\])*")
PUBIFY_KINDS = {"fn", "struct", "enum", "union", "trait", "type", "const", "static", "imod"}


class Out:
    """Text of one source file being rebuilt for one crate."""

    def __init__(self, raw, stripped):
        self.raw, self.t = raw, stripped
        self.edits = []  # (offset, delete, insert)

    def vis_to_pub(self, a, b):
        for m in VIS_RESTRICTED.finditer(self.t, a, b):
            self.edits.append((m.start(), m.end() - m.start(), "pub"))

    def pub_at(self, s):
        """Make the item at s `pub` (s = start of its attributes)."""
        p = ATTRS.match(self.t, s).end()
        m = re.compile(r"pub\b(\s*\([^)]*\))?").match(self.t, p)
        if m:
            if m.group(1):
                self.edits.append((p, m.end() - p, "pub"))
        else:
            self.edits.append((p, 0, "pub "))

    def render(self, a, b):
        out, cur = [], a
        for off, dl, ins in sorted(e for e in self.edits if a <= e[0] < b):
            if off < cur:
                continue
            out.append(self.raw[cur:off])
            out.append(ins)
            cur = off + dl
        out.append(self.raw[cur:b])
        return "".join(out)


def pubify_inner(o, it):
    """Fields of a struct, items of an inherent impl: `pub` where they have none."""
    t = o.t
    if it.kind == "struct":
        m = re.compile(r"(?:pub(?:\s*\([^)]*\))?\s+)?struct\s+\w+\s*").match(t, ATTRS.match(t, it.start).end())
        i = m.end()
        if t[i] == "<":
            d = 0
            while True:
                d += {"<": 1, ">": -1}.get(t[i], 0)
                i += 1
                if d == 0:
                    break
        i = len(t[:i]) + len(t[i:]) - len(t[i:].lstrip())
        if t[i] == "(":
            close = matching(t, i)
            fields_at(o, i + 1, close, "(")
        else:
            k = t.find("{", i, it.end)
            if k >= 0:
                fields_at(o, k + 1, matching(t, k), "{")
    elif it.kind == "impl":
        h = mg.IMPL_HEAD.match(t, t.index("impl", it.start))
        if h and not h.group(1):
            k = brace_after_header(t, it.start, it.end)
            for s, e, kind, _ in mg.split_items(t, k + 1, it.end - 1):
                if kind in ("fn", "const", "type"):
                    o.pub_at(s)


def matching(t, i):
    """Index of the bracket closing the one at t[i]."""
    d = 0
    for j in range(i, len(t)):
        if t[j] in "([{":
            d += 1
        elif t[j] in ")]}":
            d -= 1
            if d == 0:
                return j
    return len(t)


def brace_after_header(t, a, b):
    d = 0
    for i in range(a, b):
        ch = t[i]
        if ch in "<(":
            d += 1
        elif ch in ">)":
            d -= 1
        elif ch == "{" and d <= 0:
            return i
    return b


def fields_at(o, a, b, kind):
    t = o.t
    d, start = 0, a
    for i in range(a, b + 1):
        ch = t[i] if i < b else ","
        if ch in "([{<":
            d += 1
        elif ch in ")]}>":
            if not (ch == ">" and t[i - 1] == "-"):
                d -= 1
        elif ch == "," and d == 0:
            seg_start = ATTRS.match(t, start + len(t[start:i]) - len(t[start:i].lstrip())).end()
            if t[seg_start:i].strip() and not re.match(r"pub\b", t[seg_start:i]):
                o.edits.append((seg_start, 0, "pub "))
            elif re.match(r"pub\s*\(", t[seg_start:i]):
                o.vis_to_pub(seg_start, i)
            start = i + 1


def segments(c, m):
    """(header_end, [(full_start, start, end, kind, name)], trailing) of file module m."""
    t = c.text(m.file)
    h = HEADER.match(t, 0).end()
    # back up to the start of the line so leading indentation of the first item stays with it
    while h > 0 and t[h - 1] in " \t":
        h -= 1
    segs = []
    prev = h
    for s, e, kind, name in mg.split_items(t, h, len(t)):
        segs.append((prev, s, e, kind, name))
        prev = e
    return h, segs, prev


def main():
    if os.path.exists(os.path.join(CRATES, "web-core")):
        print("split-web: rust/crates/web-core exists; already split")
        return
    c, groups, items, refs, core, unit, vias = analyze()
    sides = sorted(set(groups.values()))
    by_start = {(it.mod.file, it.start): it for it in items}

    def side_of(it):
        it = unit(it)
        return CORE if it in core else it.home

    # which modules exist in which crate
    present = defaultdict(set)  # side -> module paths
    for path, m in c.mods.items():
        if m.end is not None:
            continue
        if path == ():
            present[CORE].add(path)
            present[APP].add(path)
            continue
        if path[0] != "routes":
            present[CORE].add(path)
            continue
    present[CORE].add(("routes",))
    present[APP].add(("routes",))
    for it in items:
        if unit(it) is not it:
            continue
        p = it.mod.path
        s = side_of(it)
        if s == APP:
            continue
        while p:
            present[s].add(p)
            p = p[:-1]
    # file modules with nothing at all stay with their area
    for path, m in c.mods.items():
        if m.end is None and len(path) >= 2 and path[0] == "routes":
            g = groups[path[1]]
            if not any(path in present[s] for s in [CORE] + sides):
                q = path
                while q:
                    present[g].add(q)
                    q = q[:-1]

    # imports another module's items reach through: (module path, name) per crate
    need = defaultdict(set)

    def area_side(path):
        return groups[path[1]] if len(path) >= 2 and path[0] == "routes" else CORE

    for it in items:
        if unit(it) is not it:
            continue
        s = side_of(it)
        for mp, name in vias.get(it, ()):
            if s == APP:
                continue
            if s == CORE or area_side(mp) != s:
                if mp[:1] == ("routes",) and len(mp) >= 2 and area_side(mp) != CORE:
                    need[CORE].add((mp, name))
                    q = mp
                    while q:
                        present[CORE].add(q)
                        q = q[:-1]
            else:
                need[s].add((mp, name))

    def visible(side, ab):
        """Is absolute path ab resolvable in crate `side`?"""
        cur = c.mods[()]
        i = 0
        while i < len(ab) and ab[i] in cur.children:
            cur = cur.children[ab[i]]
            i += 1
            if not has_mod(side, cur.path):
                return False
        if i == len(ab):
            return True
        found = mg.lookup(c, ab)
        if not found:
            return True  # a variant, an associated item or something we can't see: keep
        return any(item_on(side, f) for f in found)

    def has_mod(side, path):
        if c.mods[path].end is not None:  # inline module: follows its item
            p = path
            while c.mods[p].end is not None:
                p = p[:-1]
            return has_mod(side, p) and any(
                it.kind in ("imod", "tmod") and it.child.path == path and item_on(side, it) for it in c.mods[path[:-1]].items)
        if path in present[side]:
            return True
        return side not in (CORE,) and path in present[CORE]

    def item_on(side, it):
        s = side_of(it)
        if s == side:
            return True
        if side != CORE and s == CORE:
            return True
        if it.kind == "macro_rules!" and it.home == side:
            return True
        return False

    def module_on(mod, side):
        """Is module `mod`'s code (a file module, or an inline one) emitted for `side`?"""
        if mod.cfg_test:
            return side not in (CORE, APP) or mod.path[:1] != ("routes",)
        p = mod.path
        while c.mods[p].end is not None:
            p = p[:-1]
        if side == APP:
            return p in ((), ("routes",))
        return p in present[side]

    def table_refs():
        t = next(it for it in items if it.mod.path == ("routes",) and it.name == "table")
        return {r for r in refs[t] if r.home not in (CORE, APP) and r not in core}

    pub_for_app = table_refs()
    out_files = {}  # new abs path -> text
    origin = {}  # new abs path -> original abs path

    def emit_module(m, side):
        """Text of file module m for crate `side`, or None if it has nothing there."""
        raw = c.files[m.file][1]
        o = Out(raw, c.text(m.file))
        h, segs, trail = segments(c, m)
        route = m.path[:1] == ("routes",) and len(m.path) >= 2
        parts = [raw[:h]]
        if side == CORE and route and m.path in present[groups[m.path[1]]]:
            # the module docs stay with the area's half; core's half points there
            area_file = os.path.join("rust/crates", "web-" + groups[m.path[1]], "src", m.file)
            inner = "".join(raw[x.start():x.end()] + "\n" for x in re.finditer(r"#!\[[^\n]*\]", c.text(m.file)[:h]))
            parts = [f"//! The part of `{'::'.join(m.path)}` other areas use; the rest is in\n"
                     f"//! {area_file}.\n" + inner + "\n"]
        if side not in (CORE, APP) and m.path in present[CORE] and route:
            parts.append("pub use canvas_web_core::" + "::".join(m.path) + "::*;\n")
        kept_text = []
        chosen = []
        for full, s, e, kind, name in segs:
            seg_text = c.text(m.file)[s:e]
            if kind == "use":
                chosen.append(("use", full, s, e))
                continue
            if kind == "mod" and not seg_text.rstrip().endswith("}"):
                child = m.children.get(name)
                if child is None or has_mod(side, child.path) and child.path in present[side]:
                    chosen.append(("mod", full, s, e, child))
                continue
            it = by_start.get((m.file, s))
            if it is None:
                die(f"{m.file}: unparsed text at byte {s}: {raw[s:s + 60]!r}")
            keep = side_of(it) == side
            if it.kind == "macro_rules!" and side == it.home and it in core:
                keep = any(side_of(x) == side and x.mod is m and it in refs[x] for x in m.items)
            if keep:
                chosen.append(("item", full, s, e, it))
                kept_text.append(seg_text)
        if not chosen or all(ch[0] == "use" for ch in chosen):
            if not (m.path == () or m.path == ("routes",)) and m.path not in present[side]:
                return None
        kept = " ".join(kept_text) + " ".join(
            c.text(m.file)[ch[2]:ch[3]] for ch in chosen if ch[0] == "mod")
        raw_kept = "".join(raw[ch[2]:ch[3]] for ch in chosen if ch[0] == "item")
        idents = set(re.findall(NAMES, kept)) | mg.format_args(raw) | {
            n for mp, n in need[side] if mp == m.path}
        for ch in chosen:  # `use a::b; use b::c;`: an import used by another import
            if ch[0] == "use":
                first = re.match(r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\s*\([^)]*\))?\s+)?use\s+(?:::)?([A-Za-z_]\w*)", c.text(m.file)[ch[2]:ch[3]])
                if first:
                    idents.add(first.group(1))
        for ch in chosen:
            if ch[0] == "use":
                _, full, s, e = ch
                u = render_use(c, m, o, s, e, side, idents, visible, lambda x: module_on(x, side), raw_kept)
                if u:
                    parts.append(gap(raw[full:s]))
                    parts.append(u)
            elif ch[0] == "mod":
                _, full, s, e, child = ch
                if side == CORE or (side != APP and child is not None and child.path in pub_mods):
                    o.pub_at(s)
                parts.append(gap(raw[full:s]) + o.render(s, e))
            else:
                _, full, s, e, it = ch
                if side == CORE:
                    o.vis_to_pub(s, e)
                    if route and it.kind.endswith(("task_local!", "thread_local!")):
                        for st in re.finditer(r"\bstatic\b", o.t[s:e]):
                            if not re.search(r"pub(\s*\([^)]*\))?\s+$", o.t[s:s + st.start()]):
                                o.edits.append((s + st.start(), 0, "pub "))
                    if route and it.kind in PUBIFY_KINDS:
                        o.pub_at(s)
                    if route and it.kind in ("struct", "impl"):
                        pubify_inner(o, it)
                    if route and it.kind == "imod":
                        for sub in all_items(it.child):
                            if sub.kind in PUBIFY_KINDS:
                                o.pub_at(sub.start)
                            if sub.kind in ("struct", "impl"):
                                pubify_inner(o, sub)
                elif it in pub_for_app and not it.kind.endswith("!"):
                    o.pub_at(s)
                parts.append(gap(raw[full:s]) + o.render(s, e))
        parts.append(raw[trail:])
        return re.sub(r"\n{3,}(?=(?:pub )?use |(?:pub(?:\([^)]*\))? )?mod )", "\n\n", "".join(parts))

    # modules on the path to an item the router names must be `pub`
    pub_mods = set()
    for it in pub_for_app:
        p = it.mod.path
        while len(p) > 2:
            pub_mods.add(p)
            p = p[:-1]

    def put(side, m, text):
        if text is None:
            return
        dst = os.path.join(crate_dir(side), "src", m.file)
        if dst in out_files and out_files[dst] != text:
            die(f"{m.file} is included twice and splits differently")
        out_files[dst] = text
        origin[dst] = os.path.join(SRC, m.file)

    for path, m in c.mods.items():
        if m.end is not None:
            continue
        if path == ():
            put(CORE, m, emit_module(m, CORE))
            continue
        if path[0] != "routes":
            put(CORE, m, emit_module(m, CORE))
            continue
        if path == ("routes",):
            put(CORE, m, emit_module(m, CORE))
            continue
        g = groups[path[1]]
        if path in present[CORE]:
            put(CORE, m, emit_module(m, CORE))
        if path in present[g]:
            put(g, m, emit_module(m, g))

    # the router crate: app() and the route table
    root, rmod = c.mods[()], c.mods[("routes",)]
    app_lib = emit_module(root, APP)
    app_lib = inject_after_header(app_lib, "pub use canvas_web_core::*;\n")
    out_files[os.path.join(WEB, "src", "lib.rs")] = app_lib
    origin[os.path.join(WEB, "src", "lib.rs")] = os.path.join(SRC, "lib.rs")
    used = {}
    for it in table_refs() | {r for r in refs[next(i for i in items if i.name == "table" and i.mod.path == ("routes",))]}:
        if it.home not in (CORE, APP) and len(it.mod.path) >= 2:
            used.setdefault(it.home, set()).add(it.mod.path[1])
    imports = "".join(
        "use {}::routes::{{{}}};\n".format(lib_name(g), ", ".join(sorted(a))) for g, a in sorted(used.items()))
    app_routes = emit_module(rmod, APP)
    app_routes = inject_after_header(app_routes, "use canvas_web_core::routes::*;\n" + imports)
    out_files[os.path.join(WEB, "src", "routes", "mod.rs")] = app_routes
    origin[os.path.join(WEB, "src", "routes", "mod.rs")] = os.path.join(SRC, "routes", "mod.rs")

    # area crates: lib.rs and routes/mod.rs
    for g in sides:
        lib = os.path.join(crate_dir(g), "src", "lib.rs")
        out_files[lib] = (f"//! canvas-web's `{g}` routes ({', '.join(sorted(a for a in groups if groups[a] == g))}).\n"
                          "//! Split out of canvas-web by rust/scripts/split-web; see rust/docs/group-worker.md.\n"
                          "//! A module whose shared items live in canvas-web-core glob-imports its core\n"
                          "//! half (`pub use canvas_web_core::routes::<area>::*`), so its own private\n"
                          "//! items shadow that glob by design.\n"
                          "#![allow(hidden_glob_reexports)]\n\n"
                          "pub use canvas_web_core::*;\n\npub mod routes;\n")
        decls = "".join(f"pub mod {a};\n" for a in sorted(groups) if groups[a] == g and ("routes", a) in present[g])
        out_files[os.path.join(crate_dir(g), "src", "routes", "mod.rs")] = (
            "pub use canvas_web_core::routes::*;\n\n" + decls)

    # data files (anything under src/ that isn't Rust) go with their area
    data = {}
    for dp, _, fs in os.walk(SRC):
        for f in fs:
            src = os.path.join(dp, f)
            rel = os.path.relpath(src, SRC)
            if f.endswith(".rs"):
                continue
            parts = rel.split(os.sep)
            side = CORE
            if parts[0] == "routes" and len(parts) > 2:
                side = groups[parts[1]]
            data[src] = os.path.join(crate_dir(side), "src", rel)

    def moved(p):
        p = os.path.normpath(p)
        if p in data:
            return data[p]
        for dst, src in origin.items():
            if src == p:
                return dst
        return p

    for dst, text in list(out_files.items()):
        if dst not in origin:
            continue
        out_files[dst] = fix_includes(text, origin[dst], dst, moved)
        crate = crate_dir_of(dst)
        out_files[dst] = re.sub(
            r'(env!\("CARGO_MANIFEST_DIR"\)\s*,\s*")(/[^"]*)"',
            lambda mm: mm.group(1) + "/" + os.path.relpath(
                moved(os.path.join(WEB, mm.group(2).lstrip("/"))), crate) + '"', out_files[dst])

    patch(out_files)

    # write: copy data, drop the old src/, write sources and manifests
    for src, dst in data.items():
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(src, dst)
    shutil.rmtree(SRC)
    for dst, text in out_files.items():
        write(dst, text)
    manifests(sides, groups)
    edit_scripts()
    report(sides)


def gap(text):
    """Whitespace and comments between items, with runs of blank lines cut to one."""
    return re.sub(r"\n[ \t]*\n(?:[ \t]*\n)+", "\n\n", text)


def crate_dir_of(path):
    rel = os.path.relpath(path, CRATES).split(os.sep)[0]
    return os.path.join(CRATES, rel)


INCLUDE = re.compile(r'(include_(?:str|bytes)!\(\s*")([^"]+)(")')


def fix_includes(text, src, dst, moved):
    def sub(mm):
        old_target = os.path.normpath(os.path.join(os.path.dirname(src), mm.group(2)))
        new_target = moved(old_target)
        rel = os.path.relpath(new_target, os.path.dirname(dst))
        return mm.group(1) + rel + mm.group(3)
    return INCLUDE.sub(sub, text)


def inject_after_header(text, line):
    h = HEADER.match(text, 0).end()
    # keep `//!` docs first: HEADER skips whitespace and inner attributes only
    m = re.match(r"(?:\s*//![^\n]*\n)*(?:\s*#!\[[^\n]*\n)*", text)
    h = m.end() if m else 0
    return text[:h] + ("\n" if h else "") + line + text[h:]


# names a scope can supply: not a path's later segment, a field or a method
NAMES = r"(?<![\w:.])[A-Za-z_]\w*"
reexported = {}  # module path -> names canvas-web-core's half re-exports
_named = {}


def named_in(c, m):
    """Identifiers module m's code (not its imports) names."""
    if m.path not in _named:
        text = re.sub(r"\buse\s+[^;]+;", " ", c.own_text(m))
        _named[m.path] = set(re.findall(NAMES, text)) | mg.format_args(c.files[m.file][1])
    return _named[m.path]


def named_below(c, m, side_has):
    """Identifiers named by the modules on this side that glob-import m (`use super::*`)."""
    out = set()
    for other in c.mods.values():
        if m.path in other.globs and other is not m and side_has(other):
            out |= named_in(c, other)
    return out


# Traits imported only for their methods, and the calls that need them. An
# import the original module never names is a trait used this way; one not
# listed here is always kept.
TRAIT_CALLS = {
    "IntoResponse": r"\.into_response\(",
    "Timelike": r"\.(?:hour|minute|second|nanosecond|num_seconds_from_midnight|with_(?:hour|minute|second|nanosecond))\(",
    "Datelike": r"\.(?:year|month0?|day0?|weekday|ordinal0?|iso_week|num_days_from_ce|with_(?:year|month0?|day0?|ordinal0?))\(",
    "Engine": r"\.(?:encode|decode)(?:_\w+)?\(",
    "Write": r"\b(?:write|writeln)!|\.write_(?:str|fmt|all|char)\(|\.flush\(",
    "Read": r"\.read(?:_to_string|_to_end|_exact)?\(",
    "TimeZone": r"\.(?:from_utc_datetime|from_local_datetime|with_ymd_and_hms|timestamp_opt|timestamp_millis_opt|offset_from_utc_datetime|offset_from_local_datetime|from_offset|ymd|ymd_opt)\(",
    "Digest": r"\b\w+::(?:new|digest)\(|\.(?:update|finalize|chain_update)\(",
}


def trait_used(name, text):
    pattern = TRAIT_CALLS.get(name)
    return pattern is None or re.search(pattern, text) is not None


def raw_below(c, m, side_has):
    """Source of the modules on this side that glob-import m."""
    return "".join(c.files[o.file][1] for o in c.mods.values() if m.path in o.globs and o is not m and side_has(o))


def render_use(c, m, o, s, e, side, idents, visible, side_has, raw_kept):
    """A `use` statement with the leaves crate `side` can't resolve dropped."""
    t = c.text(m.file)
    stmt = t[s:e]
    am = ATTRS.match(stmt)
    vm = re.match(r"(pub(?:\s*\([^)]*\))?\s+)?use\s+", stmt[am.end():])
    vis = (vm.group(1) or "").strip()
    pubish = bool(vis)
    body = stmt[am.end() + vm.end():].rstrip().rstrip(";")
    leaves = mg.expand_use(body)
    keep = []
    for path, alias in leaves:
        ab = c.absolutize(m, path)
        if ab is None:
            if path and path[0] in ("crate", "self", "super"):
                continue
            # another crate: keep it if the kept code names it, or if the
            # original module never named it (a trait used for its methods)
            if alias == "*" or alias in idents or alias in named_below(c, m, side_has):
                keep.append((path, alias))
            elif alias == "_" or alias not in named_in(c, m):
                if trait_used(path[-1], raw_kept) or trait_used(path[-1], raw_below(c, m, side_has)):
                    keep.append((path, alias))
            continue
        if not visible(side, ab):
            continue
        if alias == "*" or (pubish and side != APP):
            if side not in (CORE, APP) and alias in reexported.get(m.path, ()):
                continue  # canvas-web-core's half of this module re-exports it already
            if side == CORE and alias != "*":
                reexported.setdefault(m.path, set()).add(alias)
            keep.append((path, alias))
            continue
        target = mg.lookup(c, ab)
        if alias in idents or alias in named_below(c, m, side_has) or any(x.kind == "trait" for x in target) or alias == "_":
            keep.append((path, alias))
    if side == CORE:
        vis = re.sub(r"pub\s*\(.*\)", "pub", vis)
    if len(keep) == len(leaves):
        o2 = Out(c.files[m.file][1], t)
        if side == CORE:
            o2.vis_to_pub(s, e)
        return o2.render(s, e)
    if not keep:
        return ""
    attrs = c.files[m.file][1][s:s + am.end()]
    by_prefix = {}
    for path, alias in keep:
        leaf = "*" if alias == "*" else path[-1] + ("" if alias == path[-1] else " as " + alias)
        by_prefix.setdefault(path[:-1] if alias != "*" else path, []).append(leaf)
    lines = []
    for prefix, names in by_prefix.items():
        p = "::".join(prefix)
        tail = names[0] if len(names) == 1 else "{" + ", ".join(names) + "}"
        lines.append(f"{attrs}{vis + ' ' if vis else ''}use {p + '::' if p else ''}{tail};")
    return "\n".join(lines)


TABLE_CALL = "crate::routes::table()"
HOOK = (
    "\n/// The route table. canvas-web's `app()` sets it: `api::reroute` needs it,\n"
    "/// but the area crates that build it depend on this crate.\n"
    "pub static TABLE: std::sync::OnceLock<fn() -> axum::Router<crate::AppState>> = std::sync::OnceLock::new();\n"
)


def patch(out):
    api = os.path.join(CRATES, "web-core", "src", "api", "mod.rs")
    if out[api].count(TABLE_CALL) != 1:
        die("api/mod.rs no longer calls crate::routes::table() exactly once; update patch()")
    out[api] = out[api].replace(TABLE_CALL, '(crate::routes::TABLE.get().expect("canvas_web::app sets the route table"))()')
    rmod = os.path.join(CRATES, "web-core", "src", "routes", "mod.rs")
    out[rmod] = out[rmod].rstrip("\n") + "\n" + HOOK
    lib = os.path.join(WEB, "src", "lib.rs")
    sig = re.search(r"pub fn app\(state: AppState\) -> Router \{\n", out[lib])
    if not sig:
        die("canvas-web's app() signature changed; update patch()")
    out[lib] = out[lib][:sig.end()] + "    let _ = canvas_web_core::routes::TABLE.set(routes::table);\n" + out[lib][sig.end():]


SCRIPT_EDITS = [
    ("rust/scripts/commit-guard.sh",
     "cargo test -q -p canvas-web --lib -- table_tests introspection::tests",
     "cargo test -q -p canvas-web -p canvas-web-graphql --lib -- table_tests introspection::tests"),
    ("rust/scripts/route-coverage/run.sh",
     'python3 "$here/rust_routes.py" rust/crates/web/src > "$work/rust.tsv"',
     'python3 "$here/rust_routes.py" rust/crates/web*/src > "$work/rust.tsv"'),
    ("rust/scripts/route-coverage/rust_routes.py",
     '"""Print VERB\\tPATH for every `.route(...)` call in the Rust web crate.',
     '"""Print VERB\\tPATH for every `.route(...)` call in the Rust web crates\n(canvas-web and its split-out crates: pass each src/ dir).'),
    ("rust/scripts/route-coverage/rust_routes.py",
     'src = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "rust/crates/web/src")',
     'srcs = [pathlib.Path(a) for a in sys.argv[1:]] or sorted(pathlib.Path("rust/crates").glob("web*/src"))'),
    ("rust/scripts/route-coverage/rust_routes.py",
     'for f in sorted(src.rglob("*.rs")):',
     'for f in sorted(f for src in srcs for f in src.rglob("*.rs")):'),
    ("rust/scripts/graphql-introspection/regen.sh", "crates/web/src/routes/graphql/introspection",
     "crates/web-graphql/src/routes/graphql/introspection"),
    ("rust/scripts/graphql-introspection/fetch.py", "crates/web/src/routes/graphql/introspection",
     "crates/web-graphql/src/routes/graphql/introspection"),
    ("rust/scripts/graphql-introspection/http_diff.py", "crates/web/src/routes/graphql/introspection",
     "crates/web-graphql/src/routes/graphql/introspection"),
    ("rust/scripts/shared-errors/gen_pg_classes.py", "crates/web/src/pg_classes.rs", "crates/web-core/src/pg_classes.rs"),
]


def edit_scripts():
    """Point the scripts that name canvas-web's files or tests at their new crates."""
    for rel, old, new in SCRIPT_EDITS:
        p = os.path.join(ROOT, rel)
        text = open(p).read()
        if old not in text:
            die(f"{rel} no longer contains {old!r}; update SCRIPT_EDITS")
        write(p, text.replace(old, new))


def manifests(sides, groups):
    toml = open(os.path.join(WEB, "Cargo.toml")).read()
    if 'name = "canvas-web"' not in toml:
        die("crates/web/Cargo.toml is not canvas-web")
    core_dep = 'canvas-web-core = { path = "../web-core" }\n'

    def with_deps(name, extra):
        t = toml.replace('name = "canvas-web"', f'name = "{name}"', 1)
        return t.replace("[dependencies]\n", "[dependencies]\n" + extra, 1)

    write(os.path.join(CRATES, "web-core", "Cargo.toml"), with_deps("canvas-web-core", ""))
    for g in sides:
        write(os.path.join(crate_dir(g), "Cargo.toml"), with_deps(crate_name(g), core_dep))
    write(os.path.join(WEB, "Cargo.toml"), with_deps("canvas-web", core_dep + "".join(
        f'{crate_name(g)} = {{ path = "../web-{g}" }}\n' for g in sides)))
    ws = os.path.join(RUST, "Cargo.toml")
    w = open(ws).read()
    add = "".join(f'    "crates/web-{s}",\n' for s in ["core"] + sides)
    if '"crates/web",\n' not in w:
        die("workspace Cargo.toml has no crates/web member")
    write(ws, w.replace('    "crates/web",\n', '    "crates/web",\n' + add, 1))


def write(p, text):
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w") as f:
        f.write(text)


def report(sides):
    for s in ["core"] + sides + [APP]:
        d = crate_dir(s)
        n = 0
        for dp, _, fs in os.walk(os.path.join(d, "src")):
            for f in fs:
                if f.endswith(".rs"):
                    n += open(os.path.join(dp, f)).read().count("\n")
        print(f"{crate_name(s):28} {n:8} lines")


if __name__ == "__main__":
    main()

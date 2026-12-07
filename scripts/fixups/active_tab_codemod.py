#!/usr/bin/env python3
"""Codemod for `Page::active_tab: Option<Cow<'static, str>>`.

Reads `cargo build --message-format=json` from stdin and fixes every
mismatched-types error whose expected type is `Option<Cow<'_, str>>`:
a `Some(x)` span becomes `Some(x.into())`, any other expression gets
`.map(Into::into)`. Rerun the build and this script until no error is left.

  cargo build ... --message-format=json 2>/dev/null | active_tab_codemod.py ROOT
"""
import json, os, sys
from collections import defaultdict

root = sys.argv[1]
edits = defaultdict(set)
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") != "compiler-message":
        continue
    msg = m["message"]
    if (msg.get("code") or {}).get("code") != "E0308":
        continue
    text = json.dumps(msg)
    if "Cow<" not in text:
        continue
    # `expected Option<Cow<..>>` wants the option mapped; a bare `Cow` wants `.into()`
    opt = "Option<Cow<" in text or "Option<std::borrow::Cow<" in text
    for sp in msg["spans"]:
        if sp["is_primary"]:
            edits[os.path.join(root, sp["file_name"])].add((sp["byte_start"], sp["byte_end"], opt))

n = 0
for path, spans in edits.items():
    src = open(path, "rb").read()
    for start, end, opt in sorted(spans, reverse=True):
        expr = src[start:end].decode()
        if not opt:
            new = f"{expr}.into()"
        elif expr.startswith("Some(") and expr.endswith(")"):
            new = expr[:-1] + ".into())"
        elif expr == "None":
            continue
        else:
            wrap = expr.startswith(("if ", "match ")) or " " in expr.split("(")[0]
            new = f"({expr}).map(Into::into)" if wrap else f"{expr}.map(Into::into)"
            # a struct literal's `field,` shorthand needs its name back
            before = src[:start].rstrip()[-1:]
            after = src[end:].lstrip()[:1]
            if expr.isidentifier() and before in (b"{", b",") and after in (b",", b"}"):
                new = f"{expr}: {new}"
        src = src[:start] + new.encode() + src[end:]
        n += 1
    open(path, "wb").write(src)
print(f"{n} edits in {len(edits)} files")

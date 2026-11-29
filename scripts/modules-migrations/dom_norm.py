"""ENV and DOM normalizers, copied from modules-menu-tools/http_diff.py."""
import html.parser
import json
import re

ENV_RE = re.compile(r"\n\s*ENV = (\{.*?\});\n", re.S)
CSRF_META_RE = re.compile(r"^[A-Za-z0-9+/=_-]{40,}$")

def env_of(page):
    m = ENV_RE.search(page)
    return json.loads(m.group(1)) if m else None


def env_diff(a, b, path="ENV"):
    out = []
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(a) + [k for k in b if k not in a]:
            if k not in b:
                out.append(f"{path}.{k}: only in rails = {json.dumps(a[k])[:200]}")
            elif k not in a:
                out.append(f"{path}.{k}: only in rust = {json.dumps(b[k])[:200]}")
            else:
                out += env_diff(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append(f"{path}: len rails={len(a)} rust={len(b)}")
        for i in range(min(len(a), len(b))):
            out += env_diff(a[i], b[i], f"{path}[{i}]")
    elif a != b:
        out.append(f"{path}: rails={json.dumps(a)[:200]} rust={json.dumps(b)[:200]}")
    return out


class DomNorm(html.parser.HTMLParser):
    VOID = {"meta", "link", "br", "img", "input", "hr", "source", "area", "base", "col", "embed", "wbr"}

    def __init__(self, targets=None):
        super().__init__(convert_charrefs=True)
        self.targets = set(targets) if targets else None
        self.lines, self.depth, self.capture_depth = [], 0, (0 if targets is None else None)
        self.in_title, self.title = False, ""
        self.body_class = ""

    def handle_starttag(self, tag, attrs):
        attr_map = dict(attrs)
        if tag == "title":
            self.in_title = True
        if tag == "body":
            self.body_class = " ".join(attr_map.get("class", "").split())
        if self.targets is not None and self.capture_depth is None and attr_map.get("id") in self.targets:
            self.capture_depth = self.depth
        if self.capture_depth is not None:
            parts = []
            for k, v in sorted(attrs):
                v = " ".join((v or "").split())
                if tag == "input" and attr_map.get("name") == "authenticity_token" and k == "value":
                    v = "<csrf>"
                if tag == "meta" and k == "content" and CSRF_META_RE.match(v):
                    v = "<volatile>"
                parts.append(f'{k}="{v}"')
            rel = self.depth - self.capture_depth
            self.lines.append("  " * rel + f"<{tag} {' '.join(parts)}>".replace(" >", ">"))
        if tag not in self.VOID:
            self.depth += 1

    def handle_startendtag(self, tag, attrs):
        self.handle_starttag(tag, attrs)
        if tag not in self.VOID:
            self.depth -= 1

    def handle_endtag(self, tag):
        if tag == "title":
            self.in_title = False
        if tag not in self.VOID:
            self.depth = max(0, self.depth - 1)
            if self.targets is not None and self.capture_depth is not None and self.depth == self.capture_depth:
                self.capture_depth = None

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        if self.capture_depth is not None:
            text = " ".join(data.split())
            if text:
                rel = self.depth - self.capture_depth
                self.lines.append("  " * rel + text)


def parse_page(text, targets=("content", "breadcrumbs")):
    p = DomNorm(targets=targets)
    p.feed(text)
    return " ".join(p.title.split()), p.body_class, p.lines



#!/usr/bin/env python3
"""Parse `docker logs canvas-rust-test-server-<slot>` for Gate 3 served-by-Rust counts
on the `discussions` route group."""
import collections, re, sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
SERVED_RE = re.compile(r'served="(\w+)" method=(\w+) path="([^"]+)" status=(\d+)')
FALLBACK_RE = re.compile(r'fallback="([^"]+)" method=(\w+) path="([^"]+)"')

DISC_PATH_RE = re.compile(
    r"^/api/v1/announcements(\.json)?$|"
    r"^/api/v1/(courses|groups)/[^/]+/(discussion_topics|external_feeds|announcements)(/|\.json|$)|"
    r"^/(courses|groups)/[^/]+/(discussion_topics|announcements)(/|$)|"
    r"^/feeds/announcements/"
)

def is_disc(path: str) -> bool:
    return bool(DISC_PATH_RE.search(path))

def main():
    all_served = collections.Counter()
    disc_served = collections.Counter()
    disc_api_served = collections.Counter()
    disc_fallbacks = collections.Counter()
    disc_unmatched_proxy = collections.Counter()
    last_fb = None

    for raw in sys.stdin:
        line = ANSI.sub("", raw)
        mf = FALLBACK_RE.search(line)
        if mf:
            last_fb = (mf.group(1), mf.group(2), mf.group(3))
            if is_disc(mf.group(3)):
                disc_fallbacks[mf.group(1)] += 1
            continue
        ms = SERVED_RE.search(line)
        if not ms:
            continue
        who, method, path, status = ms.group(1), ms.group(2), ms.group(3), ms.group(4)
        if path == "/health_check":
            continue
        all_served[who] += 1
        if is_disc(path):
            disc_served[who] += 1
            if path.startswith("/api/"):
                disc_api_served[who] += 1
            if who == "proxy":
                if last_fb and last_fb[1] == method and last_fb[2] == path:
                    pass
                else:
                    # Unrouted HTML/API path proxied directly
                    norm = re.sub(r"/\d+", "/:id", path)
                    disc_unmatched_proxy[f"{method} {norm}"] += 1
        last_fb = None

    tot = sum(disc_served.values())
    rust_n = disc_served["rust"]
    api_tot = sum(disc_api_served.values())
    api_rust = disc_api_served["rust"]
    print(f"All requests:   {all_served['rust']}/{sum(all_served.values())} served by Rust")
    print(f"Discussions:    {rust_n}/{tot} ({(100.0*rust_n/tot if tot else 0):.1f}%) served by Rust")
    print(f"Discussions API:{api_rust}/{api_tot} ({(100.0*api_rust/api_tot if api_tot else 0):.1f}%) served by Rust")
    print("\nTop named fallbacks on discussions routes:")
    for reason, cnt in disc_fallbacks.most_common(25):
        print(f"  {cnt:4d}  {reason}")
    print("\nUnrouted (direct proxy) discussions paths:")
    for path, cnt in disc_unmatched_proxy.most_common(25):
        print(f"  {cnt:4d}  {path}")

if __name__ == "__main__":
    main()

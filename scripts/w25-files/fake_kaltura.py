#!/usr/bin/env python3
"""A fake Kaltura API v3 for gate 1 (slot 7): deterministic XML per entry.

Entries: e_ready (mp4 + mp3 + original flv), e_conv (one converting
flavor), e_none (no flavors), e_dl (mp4 with no playlist, download URL),
e_err (getByEntryId answers 503). Anything else: mediaGet finds nothing.
"""
import http.server, os, sys, urllib.parse

PLAY_BASE = os.environ.get("PLAY_BASE", "https://cdn.example.com")

FLAVORS = {
    "e_ready": [
        dict(id="f1", status="2", fileExt="mp4", containerFormat="isom", width="640", height="360", size="1000", bitrate="800", isOriginal="0", description=""),
        dict(id="f2", status="2", fileExt="mp3", containerFormat="mp3", width="0", height="0", size="200", bitrate="128", isOriginal="0", description=""),
        dict(id="f3", status="2", fileExt="flv", containerFormat="flash video", width="320", height="240", size="900", bitrate="400", isOriginal="1", description="has warnings"),
        dict(id="f4", status="4", fileExt="mp4", containerFormat="", width="0", height="0", size="0", bitrate="0", isOriginal="0", description=""),
        dict(id="f5", status="2", fileExt="webm", containerFormat="webm", width="1", height="1", size="1", bitrate="1", isOriginal="0", description=""),
    ],
    "e_conv": [dict(id="c1", status="1", fileExt="mp4", containerFormat="", width="0", height="0", size="0", bitrate="0", isOriginal="0", description="")],
    "e_none": [],
    "e_dl": [dict(id="d1", status="2", fileExt="mp4", containerFormat="isom", width="10", height="10", size="5", bitrate="900", isOriginal="0", description="")],
}
NO_PLAYLIST = {"d1"}
MEDIA = {
    "e_ready": dict(id="e_ready", name="Ready video", mediaType="1", status="2", duration="12"),
    "e_conv": dict(id="e_conv", name="Converting", mediaType="5", status="1", duration="0"),
    "e_none": dict(id="e_none", name="Nothing", mediaType="1", status="2", duration="1"),
    "e_dl": dict(id="e_dl", name="Download", mediaType="1", status="2", duration="3"),
}
CAPTIONS = {"e_ready": [dict(id="cap1", languageCode="en", status="2", label="English")]}


def xml_hash(d, tag):
    return f"<{tag}>" + "".join(f"<{k}>{v}</{k}>" for k, v in d.items()) + f"</{tag}>"


def wrap(inner):
    return f'<?xml version="1.0" encoding="utf-8"?><xml><result>{inner}</result><executionTime>0.01</executionTime></xml>'


class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        sys.stderr.write("%s %s\n" % (self.command, self.path))

    def reply(self, body, status=200):
        b = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", "text/xml")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        u = urllib.parse.urlsplit(self.path)
        if "/playManifest/" in u.path:
            flavor = u.path.rsplit("/", 1)[1]
            if flavor in NO_PLAYLIST:
                return self.reply("not found", 404)
            return self.reply(f'<?xml version="1.0"?><manifest><media url="{PLAY_BASE}/play/{flavor}.mp4"/></manifest>')
        q = dict(urllib.parse.parse_qsl(u.query, keep_blank_values=True))
        svc, act = q.get("service"), q.get("action")
        if svc == "session" and act == "start":
            return self.reply(wrap(f"KS-{q.get('type')}-{q.get('userId', 'none')}"))
        if svc == "flavorAsset" and act == "getByEntryId":
            e = q.get("entryId")
            if e == "e_err":
                return self.reply("busy", 503)
            items = "".join(xml_hash(f, "item") for f in FLAVORS.get(e, []))
            return self.reply(wrap(f"<objectType>array</objectType>{items}"))
        if svc == "flavorAsset" and act == "getDownloadUrl":
            return self.reply(wrap(f"https://dl.example.com/{q.get('id')}"))
        if svc == "media" and act == "get":
            m = MEDIA.get(q.get("entryId"))
            if not m:
                return self.reply('<?xml version="1.0"?><xml><result><error><code>ENTRY_ID_NOT_FOUND</code></error></result></xml>')
            return self.reply(wrap("".join(f"<{k}>{v}</{k}>" for k, v in m.items())))
        if svc == "captionAsset" and act == "list":
            items = "".join(xml_hash(c, "item") for c in CAPTIONS.get(q.get("filter[entryIdEqual]"), []))
            return self.reply(wrap(f"<objects>{items}</objects><totalCount>1</totalCount>"))
        if svc == "captionAsset" and act == "add":
            language = q.get("captionAsset[languageCode]", "")
            status = {"fr": "2", "es": "-1"}.get(language, "0")
            return self.reply(wrap(f"<id>capnew</id><languageCode>{language}</languageCode><status>{status}</status>"))
        if svc == "captionAsset" and act == "getUrl":
            return self.reply(wrap(f" https://captions.example.com/{q.get('captionAssetId')}.srt "))
        if svc == "captionAsset" and act == "serve":
            return self.reply(wrap("1\n00:00:01,000 --&gt; 00:00:02,000\nHello &amp;amp; bye\n"))
        return self.reply(wrap("<error><code>UNKNOWN</code></error>"))


http.server.ThreadingHTTPServer(("0.0.0.0", int(sys.argv[1]) if len(sys.argv) > 1 else 8080), H).serve_forever()

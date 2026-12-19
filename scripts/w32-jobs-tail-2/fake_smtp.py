#!/usr/bin/env python3
"""Loopback SMTP sink for the copyworker gate: accepts every message and
writes the envelope and DATA to OUT_DIR/<n>.eml, so the failure email Rails
and Rust send can be compared byte for byte. Runs on the gate's --internal
network only."""
import itertools
import os
import socketserver
import sys

OUT_DIR = sys.argv[2]
counter = itertools.count(1)


class Handler(socketserver.StreamRequestHandler):
    def say(self, line):
        self.wfile.write(line.encode() + b"\r\n")

    def handle(self):
        self.say("220 smtp.fake.test ESMTP")
        mail_from, rcpts = None, []
        while line := self.rfile.readline():
            cmd = line.decode(errors="replace").rstrip("\r\n")
            verb = cmd[:4].upper()
            if verb in ("EHLO", "HELO"):
                self.wfile.write(b"250-smtp.fake.test\r\n250 8BITMIME\r\n")
            elif verb == "MAIL":
                mail_from, rcpts = cmd[10:], []
                self.say("250 OK")
            elif verb == "RCPT":
                rcpts.append(cmd[8:])
                self.say("250 OK")
            elif verb == "DATA":
                self.say("354 go ahead")
                data = b""
                while (chunk := self.rfile.readline()) not in (b".\r\n", b""):
                    data += chunk[1:] if chunk.startswith(b"..") else chunk
                path = os.path.join(OUT_DIR, f"{next(counter):03d}.eml")
                with open(path, "wb") as f:
                    f.write(f"X-Envelope-From: {mail_from}\r\nX-Envelope-To: {','.join(rcpts)}\r\n".encode() + data)
                self.say("250 queued")
            elif verb == "QUIT":
                self.say("221 bye")
                return
            else:
                self.say("250 OK")


socketserver.ThreadingTCPServer.allow_reuse_address = True
socketserver.ThreadingTCPServer(("0.0.0.0", int(sys.argv[1])), Handler).serve_forever()

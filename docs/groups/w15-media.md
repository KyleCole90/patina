# w15 media (slot 1)

| Start UTC | End UTC | Rust added (crates) | Commits |
|---|---|---|---|
| 2026-11-30T21:20Z | 2026-11-30T22:29Z | +7 / -0 | `dad511d2c0d` |

**Ported** (cp14 requests moved): `dad511d2c0d` (5): `GET /some/image` (4) and `/courses/:id/pages/:id/some/image` (1). rce_next_spec inserts `<img src='some/image'/>`; Rails has no route there and renders its routing 404. Both paths now go to `chrome::routing_not_found_route` (an XHR or a token still goes to Rails, as before).

**Gates** (HEAD `34c8e70f54e` plus the change; HEAD had not moved)
1. Parity (`rust/scripts/media/run.sh img_setup.rb img_diff.py`): 6/6 identical (status, headers, ENV, title, DOM) for image, HTML and JSON Accept, anonymous, and a missing course.
2. rce_next_spec check-suite ids: 38/38 in external mode and 38/38 in Rust mode.
3. Served on the Rust run: 340 Rust, 0 proxied; all 7 `some/image` requests by Rust. The anonymous root case falls back with `page without a login` (page-shell's reason; no cp14 request is anonymous).
4. Negative control: a handler answering 200 "NEGCTL" fails parity 3/6. No spec example fails: the spec checks only that the `<a>` around the image survives, never the image's response.

**Blockers** (Kaltura, which the test setup doesn't have)
- `media_attachments_iframe/:id` (51) and `media_attachments/:id/info` (6): every cp14 request is a 500. The specs stub `CanvasKaltura::ClientV3` in-process; the external server calls the real client in `media_sources_json`, which raises in `ClientV3#initialize` and writes an ErrorReport with a Ruby backtrace. Reproduced on slot 1. The 401 refusals are portable but no cp14 request reaches them, so I left them.
- `kaltura startSession` (2) and `users#media_download Kaltura client` (1): both call the Kaltura client.

**Shared changes**: none. **Slowed by**: rebuilds under load (13 min cold build).

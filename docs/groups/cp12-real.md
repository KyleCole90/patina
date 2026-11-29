# cp12 rust-only failures (slot 1)

| Spec | Root cause | Commit |
|---|---|---|
| content_security_policy_spec [1:1:1] | Rust sent only `frame-ancestors`; Rails' `add_csp_for_root` also sends `frame-src 'self' blob: rldb: <domains>;` at render, so the browser never blocked the iframe and no flash showed | 970335fec9b (shared `page/` change: `Page.csp` is now `Option<csp::Policy>`, all 5 callers updated) |
| moderated_marking_spec [1:2:3:11:1] | Not reproduced on slot 1: it passed 3/3 on the pre-fix binary. The only diff on its requests was `grading_status` (Rust `needs_grading`, Rails `null`; computed before `apply_provisional_grade_filter!`) | 536d70fa5cb |

Gates (HEAD 536d70fa5cb build, slot 1):
1. HTTP parity, `rust/scripts/cp12-real/http_diff.sh`: 8 of 8 identical (moderate page, gradeable_students before and after, update_submission with `final: false` as the UI sends it, select, moderate page after, CSP wiki 302 + 200; DB rows for moderation_graders and provisional grades match). Normalized: per-fixture ids, `GRADERS` order (Rails `provisional_moderation_graders` has no ORDER BY), and the CSP header on JSON and 302 responses (Rails sends `frame-ancestors` there; browsers ignore it, so it is not ported).
2. Specs: each target 3/3 in external mode and 3/3 in rust mode, on both the base build and the HEAD build. Full CSP file: 2/2 in both modes.
3. Served: in these examples Rust served every request (moderate, gradeable_students, update_submission, select, wiki show), with 0 fallbacks.
4. Negative control: a build without the header prefix fails the CSP example with the cp12 error (`#flashalert_message_holder` not found).

Moderation open question: slot 10 (cp12 rerun, same binary 08:10) sent the same 5 requests, all 200, update→select within 23 ms, and still got "–". It looks like a timing race in the UI on a fast server, not a response difference.

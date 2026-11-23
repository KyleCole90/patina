# Route group `chrome`

**Ported (6 actions):** `release_notes#unread_count`, `release_notes#latest` (both empty while `ReleaseNote.enabled?` is false), `conversations#unread_count`, `content_shares#unread_count` (the caller's own shares), `lti/platform_storage#post_message_forwarding`, and `info#help_links` (default links). These 6 carry 23,144 of the group's 23,219 recorded requests.
**Left on Rails, each with a named fallback:** shares of another user (needs the other User `:read` rules), a forwarder token that isn't HS512 with only `parent_domain` (Rails tries more keys, checks `exp`, and answers 401 or 403), an XHR to the forwarder, custom help links, a non-English locale or an XHR that negotiates HTML (help_links), page views on, `ReleaseNote.enabled?`.
**Not registered:** `errors#create` (writes an `ErrorReport` with `http_env` and enqueues `send_to_external`), `microfrontends_release_tag_override#create`/`#destroy` (session writes), `horizon#validate_course` (the HTML 403 page), `plugins#show` (site admin page), and the 11 unrouted 404s. Together they are 75 requests.

## Gates
1. **HTTP parity** (`rust/scripts/chrome/http-diff.sh`, run twice: plain, then with feedback links and `ada_chatbot` on): 192 of 192 Rust-served responses identical in status, body bytes, ETag, and the content-type, cache-control, pragma, www-authenticate, and vary headers. The forwarder and help_links are also identical in CSP and the security headers. 52 cases fall back by design, and Rails answers them. Allowed differences: the JSON polls carry no CSP header, which a browser ignores on a fetch response. Rust also sets no `_normandy_session` or `log_session_id` cookie on test-pseudonym requests, the same as the other ported groups.
2. **Check suite** on 9 files, 79 examples: `errors_api`, `help_dialog`, `new_navigation`, `assignments_direct_share_import`, `account_direct_share_import`, `conversations_replying`, `blueprint_lock`, `announcements_teacher`, `dashboard_sidebar`. All 79 pass in Rails-only mode and with Rust in front. The group is hit by 482 files, so this is a sample: the primary file, the files that hit the rarely called ported actions (help_links, release_notes/latest), the share and inbox files, and the heaviest pollers. Nothing failed in both modes.
3. **Served by Rust** (13:21:21Z to 13:32:58Z): 324 chrome responses came from Rust and 2 fell back (`custom help links`). `error_reports` was proxied twice because it isn't registered.
4. **Negative control**: with the unread-share count off by one, `account_direct_share_import_spec.rb:56` and `:60` failed (`expected "3 unread shares." to include "2 unread shares."`). After the revert, gate 1 was 192/192 again.

## Cost
| | |
|---|---|
| Wall clock | 2026-11-23 12:50:11Z to 13:36Z (about 46 min) |
| Ruby covered (route-groups.md) | 2,035 raw, 1,304 code |
| Rust added | 481 (`routes/chrome.rs` 426, `db/chrome_counts.rs` 55), plus 199 lines of gate scripts |
| Commits | 9901fe80349, 16fdd68db90, 813ec050050, 25edf3bafe7, plus this report |
| Shared-layer change | 16fdd68db90: `CtxError::Unauthorized` renders through `api::Encoding`, so a bad-token 401 sends `application/json; charset=utf-8` as Rails does. This holds for every group. |

**What slowed me down:** other workers' uncommitted and half-registered modules broke `cargo build` in the shared checkout. I built in a private worktree at HEAD and dropped module lines whose files weren't committed yet. A cp onto the mounted binary failed with "text file busy". Matching Rails' `Vary` and `cache_buster` rules took three diff rounds. About 25 of the 46 minutes went to selenium runs.

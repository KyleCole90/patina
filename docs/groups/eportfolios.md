# Route group `eportfolios`

**Ported (19 of 25 actions):** all 7 `eportfolios_api` actions (`index`, `show`, `delete`, `pages`, `moderate`, `moderate_all`, `restore`), plus the JSON actions of `eportfolios` (`show`, `create`, `update`, `destroy`, `recent_submissions`), `eportfolio_categories` (`index`, `show`, `create`, `update`, `destroy`, `pages`), and `eportfolio_entries` (`create`, `update`, `destroy`). Implements `Eportfolio` policy, `ensure_defaults`, Psych YAML `content` encode/decode, ASCII `to_url` slugs, `acts_as_list` positions, `cache_buster`, and pagination.
**Not ported / Fallback (named):** HTML pages `eportfolios#user_index` (`eportfolio HTML page (user_index + rce_js_env)`), `eportfolios#show` HTML, `eportfolio_categories#show` HTML, and `eportfolio_entries#show` (`eportfolio HTML page (show + rce_js_env)`) — all need `rce_js_env` and full ERB views/partials; `eportfolio_entries#submission` (`submissions/show_preview HTML template`); `eportfolios#export` (`ContentZipper delayed job`); `recent_submissions` when non-empty (`submission_json serializer`); `parse_content` HTML/rich-text (`CanvasSanitize HTML sanitization`); private-link `session[:eportfolio_ids]`, `require_confirmed_email`, non-API 404 HTML pages, non-ASCII slugs, spam keyword checks, masquerading, student-view, method-override POSTs.
**Security fix:** `require_confirmed_email` now runs up front in `Env::new` before any resource lookup by reading `accounts.settings`, failing closed to Rails if the root account row is missing or the setting is truthy.

## Gates
1. **HTTP parity** (`rust/scripts/eportfolios/http_diff.sh`, slot 8): **346 of 346 reads** byte-identical (status, headers, ETag/304, body, including unconfirmed user hitting missing `/api/v1/eportfolios/999999` returning 401 unverified) and **21 of 21 writes** identical in response JSON and final `eportfolios`/`eportfolio_categories`/`eportfolio_entries` DB rows (allowed difference: ActiveRecord lazy attribute key order on non-API `as_json` updates).
2. **Check suite** (3 files, 50 examples, `both-modes.sh` SLOT=8): `eportfolios_api_spec` 29/29 external (44s) and 29/29 rust (13s); `eportfolios_content_spec` 5/5 external (40s) and 5/5 rust (42s); `eportfolios_spec` 16/16 external (81s) and 16/16 rust (74s). **50/50 pass in both modes, 0 failures.**
3. **Served by Rust** during gate 2: **158 of 201** eportfolios requests (78.6% overall; **29/29 = 100%** API). Proxied (43): `eportfolio HTML page (show + rce_js_env)` 26, `eportfolio HTML page (user_index + rce_js_env)` 2, `submissions/show_preview HTML template` 2, `ContentZipper delayed job` 1, `session eportfolio_ids` 1, `submission_json serializer` 1, `CanvasSanitize HTML sanitization` 1, plus 9 method-override POSTs (`_method=patch`/`delete`).
4. **Negative control:** forcing `api_moderate_action` to always write `"marked_as_safe"` failed `spec/apis/v1/eportfolios_api_spec.rb:329` (28/29). After revert, 29/29 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T15:24:32Z to 2026-11-23T15:52:00Z |
| Ruby lines covered | 1932 (1413 code), per `route-groups.md` |
| Rust added | 2293 (`db/src/eportfolios.rs` 547, `web/src/routes/eportfolios.rs` 1746); scripts 337 |
| Commits | `ac06e6970a0`, `09ea859ccd7`, `969497cd213`, `ad3895eec89`, `61636bc03fa`, `75fb274078e`, `0a3c813110b`, `d3b95811b38`, `02571d3bc6c`, and this report |
| Shared-layer changes | None (only `register-line.sh` entries in `db/src/lib.rs` and `web/src/routes/mod.rs`) |

**Blocked / slowed:** concurrent wave-1 `crates/jobs` manifest and `crates/policy` duplicate method conflicts (`coursework_facts.rs` vs `enrollment_facts.rs`/`group.rs`) broke workspace builds; worked around by building in a detached worktree `/scratch/wt/eportfolios` off `61636bc03fa`.

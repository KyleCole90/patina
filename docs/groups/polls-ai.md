# Route group `polls-ai`

**Ported (31 of 31 check-suite actions, plus 5 companion routes):** `polling/polls` (`index`, `show`, `create`, `update`, `destroy`), `polling/poll_choices` (`index`, `show`, `create`, `update`, `destroy`), `polling/poll_sessions` (`index`, `show`, `create`, `update`, `destroy`, `open`, `close`, `opened`, `closed`), `polling/poll_submissions` (`show`, `create`), `ai_experiences` (HTML `index`, `show`, `new`, `edit` + web/API JSON `index`, `show`, `create`, `update`, `destroy`), `ai_conversations` (`active_conversation`, `create`), `smart_search#search`. External AI/LLM services match Rails in test setup (no live calls: `smart_search#search` returns 403 without Bedrock credentials; `ai_conversations` returns `{}` or 503 when `llm_conversation_base_url` is unset, completing any active conversation on `create`).
**Not ported:** none (0 of 31).
**Fallbacks (named):** HTML 401/404 error pages (`ai_experiences unauthorized html`, `ai_experiences feature disabled html 404`, `ai_experiences not found html`), non-empty `context_file_ids` or existing `ai_experience_context_files` attachment URLs/sync (`ai_experience context_file_ids`, `ai_experience context_files attachment urls`, `sync_in_progress_index_statuses`, `sync_index_status`), configured `llm_conversation_base_url`, polling validation/uniqueness errors and malformed array params, masquerading, deleted course with token, non-numeric/cross-shard ids, missing `Account.site_admin`.

## Gates
- **Pre-gate (`cargo test -p canvas-web --lib table_tests`):** passed (`route_table_builds ... ok`, 0 route collisions) on `f18e537e874` + `polls-ai` changes.
1. **HTTP parity** (`rust/scripts/polls-ai/http_diff.sh`, slot 4): **282 of 282 identical** (`reads: 232/232`, `html: 9/9`, `writes: 41/41`), including headers, ETag/304, HTML `ENV`/title/bundles/content, and post-write DB state across all 6 tables. Allowed normalization: `total_results` and `results` map keys sorted because Rails `group(:poll_choice_id).count` omits `ORDER BY`. Rust served **383 of 386** requests (99.2%); the 3 fallbacks are HTML 401/404 (`ai_experiences unauthorized html` x2, `ai_experiences feature disabled html 404` x1).
2. **Check suite** (`rust/scripts/polls-ai/gate2.sh`, slot 4, 7 files, 100 check-suite examples), Rust vs Rails-only in one session: `polls_api` 17/17 and 17/17, `poll_choices_api` 18/18 and 18/18, `poll_sessions_api` 30/30 and 30/30, `poll_submissions_api` 5/5 and 5/5, `smart_search_api` 2/2 and 2/2, `ai_experiences_index` 14/14 and 14/14, `ai_experiences_create_edit_page` 14/14 and 14/14. Total: **100/100 Rust, 100/100 Rails-only** (0 failures in either mode).
3. **Served by Rust** during Gate 2: **151 of 154** `polls-ai` requests (**98.1%**): `polling` 70/70, `smart_search` 2/2, `ai_api` 25/25, `ai_web` 54/57. Only 3 fallbacks: `ai_experiences unauthorized html` (2), `ai_experiences feature disabled html 404` (1).
4. **Negative control:** forcing `handle_polls_index` to return `[]` failed all 3 `GET index` examples in `polls_api_spec.rb` (`:44`, `:54`, `:69`; 17 examples, 3 failures). After revert, 17/17 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T22:37:42Z to 2026-11-23T23:13:15Z (wave-3 completion on top of wave-2 code) |
| Ruby lines covered | 2881 (1461 code), per route-groups.md |
| Rust added | 3376 total (db 764, routes 2609, reg 3; wave-3 delta +18/-4); scripts 684 |
| Commits | wave 2: `83250a63e2c`, `9e0bf426c60`, `710401f3773`, `2041c7615cd`, `c2427be10b4`, `184a3408757`, `5a34a7c75aa`, `b2edc3c28ce`; wave 3: `6203704234e`, `d83fe01f227`, and this report |
| Shared-layer changes | None (module registrations only via `register-line.sh`). |

**What blocked or slowed me:** uncommitted `calendar` edits in the shared checkout and a brief `canvas-serializers` breakage on HEAD required building in a detached worktree (`/scratch/wt/polls_ai`), rebased onto `rust-port` (`f18e537e874`) once fixed. Gate 3 exposed 3 unnecessary fallbacks because the React form always sends `context_file_ids: []`; handling empty `context_file_ids` raised Gate 3 from 95.5% to 98.1%. Gate 1 also initially enrolled the test teacher in a second root account, tripping `brand account below the root`; moving `disabled_course` under the default root let Rust serve all teacher HTML 200s.

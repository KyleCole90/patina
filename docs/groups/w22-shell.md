# Wave 22: shell (slot 18)

Area: `web/src/page*`, `web/src/rescue*`, `routes/{misc,release_notes,gated,raw_request,info,page_views}`, `time_parse`, `security_yml`, `canvas_http`, and unowned `Fallback(` sites in `rust/crates`.

## Counts

| Metric | Before (`e132e0b48a8`) | After | Delta |
|---|---:|---:|---:|
| `Fallback(` in the area's files | 196 | 192 | -4 |
| `Fallback(` in `rust/crates` (all areas, this work only) | 4,052 | 4,048 | -4 |
| `Unported(` in the serializers and profile settings (avatars) | 3 | 0 | -3 |
| Unregistered GET probes Rails answers with its routing 404 (`/dashbo`, `/apagethatdoesnotexist`, any unrouted GET) | proxied | Rust | |
| Out-of-suite `non-numeric id` (`application_spec[1:10:2]`) | proxied | Rust | |

Per file: `page/shell.rs` 38 -> 36, `page/layout.rs` 14 -> 13, `routes/gated.rs` 3 -> 2; the rest of the area is unchanged.

## Changed

- **`4759e76b76d`** `rust: answer Rails' routing 404 for unrouted paths`
  - `route_actions::rails_routes_any` matches a path against every Rails route of any verb (from `route-actions.tsv` and `route-coverage.tsv`, plus the controller-less `gradebook2` redirect). Each route is its own small regex, because one `RegexSet` of all of them is over the regex crate's size limit.
  - `proxy::unmatched` is the router's fallback. A GET that no Rails route matches, with no `public/` file (`ActionDispatch::Static`: path, `.html`, `/index.html`), renders `chrome::routing_not_found_route`.
  - The routing 404 sets no cookies: `ShowExceptions` sits outside Rails' cookie and session middleware. A `proxy::RoutingError` response marker makes `session_sync` and `request_context` add none.
  - These cases still go to Rails: a `text/plain` Accept (`render_xhr_exception` JSON), `/api/respondus/soap*`, and paths with `%` or `..`.
- **`e9340e33aac`** `files: render the 404 for non-numeric file ids`
  - `files#show` with an id whose `to_i` is 0 or less is now RecordNotFound in Rust, logged out too.
  - The files 404 page now renders in Rails' `@context`:
    - For a user: the asset string, `context_*` flags, and `current_context` when logged in.
    - For a course teacher: the student view button (`STUDENT_VIEW_PAGES["files#show"]`).
  - Both gaps predate this work and affected numeric missing ids too.
- **`fc068241e3e`** `page: port avatars and mobile_device? in the shell`
  - `serializers::avatar::avatar_location` now mirrors Ruby 3.4's `URI::RFC3986_Parser`, `decode_www_form` and `encode_www_form`. It is checked against about 36 Ruby-captured pairs and a 600-case fuzz with 0 diffs. `None` means `URI.parse` raised, and callers then keep the URL (`rescue URI::InvalidURIError`).
  - The shell now renders avatars itself. Removed fallbacks: "avatar attachment url" and "gravatar avatar". Added: `avatar_location` under `file_association_access`, `gravatar_url`, and `AvatarHelper`'s same-domain thumbnail rewrite.
  - `UserView::avatar_url` (serializers) gets the same gravatar and rescue. `profile_settings` uses it, which removes its "custom avatar url" `Unported`. The course home's own-enrollment `OBSERVED_USERS_LIST` entry gains `avatar_url`. Both gaps were hidden while the shell fell back.
  - `page::mobile_device` (`params[:mobile]` or an iPod/iPhone/iPad/Android UA) removes the layout's `mobile_device?` fallback. It drops `use_dyslexic_font`, `widget_dashboard_overridable` and the k5 font CSS (course home and dashboard).
  - The modules keyboard-help HTML (course home and modules fragments) now keeps the ERB's whitespace. The course home differed from Rails on it.
  - `routes::users` is now `pub(crate)` so the shell can call `profile_api::file_association_access_any_ctx`.
- **`73451fa63fc`** `rust: port ada popup, study_assist and raw bodies`
  - `ada_chat_popup`, with `ada_chatbot` on, renders Rails' layout-less page: `X-Frame-Options: DENY`, plus `cache_buster`'s headers on non-XHR requests.
    - Logged-out JSON goes to Rails, which redirects to login.
    - Logged-in JSON with the flag on stays a fallback (Rails raises MissingTemplate).
  - `study_assist`, with the flag on, checks `participate_as_student` (403), then answers 503 (`CedarClient.enabled?` is false in OSS).
  - Career experience undestroy over an active row answers `RecordInvalid`'s 422 through `api::error::record_invalid`.
  - `raw_request`: `request_parameters` by content type. `inspect_json` drops nils from arrays (`NoNilParamEncoder`); the unit test's expectation was wrong.

## Gates

- **Gate 1** (`/scratch/wave22/shell/g1`, HTTP plus full DB row diff, logged out and unauthorized cases). Final binary results:

  | Set | Identical |
  |---|---|
  | unrouted | 29/29 |
  | nonnumeric | 30/30 |
  | avatars | 12/12 |
  | avatars_faa | 12/12 |
  | gated | 21/25 |
  | gated_off | 25/25 |
  | rawreq | 7/7 |
  | mobile | 25/25 |

  The 4 gated differences are explained. They are cold requests with no session cookie that log in with the test pseudonym header: Rails creates a `_normandy_session` and Rust does not. `session_sync` creates a new session only for layout pages, so this is a gap shared by every layout-less page. The same 4 requests made with a session cookie, as a browser has, are identical.
- **Gate 2** (`both-modes.sh`, slot 18, check-suite ids; 217 examples, 0 failures in either mode):
  - `admin_avatars` 17, `profile_admin` 5, `profile` 51
  - `custom_gradebook_column_data_api` 17, `user_content_post_processing` 12, `new_files` 39
  - `context_modules` 49, `courses_original` 26
  - `application_spec[1:10:2]` 1

  Full `application_spec`: the same 8 examples fail with Rails alone, so they are ignored. The Rust log shows `/dashbo`, `/apagethatdoesnotexist` and `/users/:id/files/apagethatdoesnotexist` with `served="rust"`.
- **Gate 4**: `gate4.sh` with the shell's gravatar `s=50 -> 49`. Gate 1 avatars went to 8/12: the 4 gravatar pages diff, and the tree was reverted.
- **Write safety**: `check.py` reports 131 flags before and after, with no new ones.

## Left

- **Found but not fixed**: the classic modules page (`/courses/:id/modules`) differs from Rails for a course with no wiki row. Rails creates the wiki, and Rust neither creates it nor writes the student's `asset_user_accesses`. The markup spacing also differs. These cases were kept out of gate 1. Owner: `modules`.
- **Shell new sessions**: a layout-less Rust page answering a cookie-less, header-authenticated request sets no `_normandy_session` (`session_sync`, shared infra). It affects only tests.
- **`widget_dashboard_user_preference` that isn't a boolean**: still a fallback. The dashboard action (calendar-dash) reads it as a boolean, so porting the layout side alone rendered the classic dashboard and wrote a Manually-Created Courses account.
- **Not ported**, each with its reason:
  - `send_broken_content!` (404 with a referer): needs `Context.find_asset_by_url` and the notification write.
  - External services: release notes (DynamoDB), mathman (Consul), `oembed_retrieve` (HTTP), page_views pv4.
  - YAML-shape guards: tab configuration, brand config chain and overrides, CSP, account settings that aren't a Hash.
  - Deployment config: `dashboard_url`, a time outside chrono's range, a missing jwt key.
  - Writes that cannot fall back: user without a uuid, release notes without site_admin.
  - In `env_helpers`, a conditional-release trigger with a letter grade and no standard emits a null `grading_scheme`; Rails emits the course, account or default scheme. Found while reading; not fixed.
- **Other owners**: "course state or root" (`page/context.rs`) belongs to courses. "page without a login" (`page/shell.rs`) belongs to auth, whose handlers call it.

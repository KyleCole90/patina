# w19 sentinels-c: the sentinel workers' leftovers

Slot 11. The worklist is the Left sections of w18-sentinels-a and w18-sentinels-b. Before each change, Rails' answers were probed on slot 11 with `RAILS_ONLY=1`: status, page, cache headers, error messages, and ErrorReport rows.

`Fallback(` sites: 6903 at d603baf3b80, 6869 after this work (-34). No cp18 spec traffic hits any of the 38 reasons that were removed or changed (`proxied-hits.py` on cp18-rust and cp18-proxied). The proxied count at these sites is 0 before and 0 after.

## Changed

| SHA | What |
|---|---|
| 09f9301098e | ErrorReport `request_parameters` for JSON bodies (`error_report::inspect_json` / `inspect_body`: Ruby `inspect`, `_json` for a non-object body, filtered keys). It is shared by `after_write::report`, `rescue.rs` (which used to fall back for a JSON body) and the HTML raise page. |
| 9a205210f65 | `Fallback::not_found_message_at` and `error_pages::render_404_message`: the explicit `render template: "shared/errors/404_message"`. The page keeps the context layout, the controller crumb (`ErrorCrumb`), the active tab and `js_env`. `cache_buster` headers apply except on an XHR or after a before_action halt (`ErrorAt::page_no_cache`). A referer still goes to Rails (`send_broken_content!`). |
| 60bb47114f1 | modules: `items_html`, `module_html`, `bulk_items_html` (modules_perf off and module not found), `choose_mastery_path` and `edit_mastery_paths` 404 pages. |
| f604c184797 | courses: the offline web export and notebook 404s use the shared helper. For `limit_user`, `@context.users.find` keeps rejected enrollments, so the user lookup now matches Rails' state filter. Rails updates every enrollment whose limit changes. A user who is not in the course gets the context 404. |
| 92f45fc077c | epub_exports: the HTML index's feature-off 404 page is rendered in a before_action. The JSON feature-off branch (`render status: :not_found` with no template) gives a MissingTemplate 500 in Rails, but Rust answered 404 `{}` at HEAD. index, create and show now hand that branch to Rails. |
| 46b1042bc2e | outcomes: the course and account outcomes index and show 401 pages carry the RCE `js_env` that Rails sets before `authorized_action`. Account 401s use `groups_collab::pages::render_unauthorized_in_account_env`. |
| 99a6bebb183 | late_policy create and update return LatePolicy's 422 errors with Rails' exact messages, in validator order. Decimals past the column scale and non-scalar params still go to Rails. |
| 65ad32adaeb | eportfolios: the too_long name error for eportfolio create and update (400), and for category create, category update and entry create (200 with errors). |
| f179f5a85ea | Raise sites with Rails' messages: planner override with no class (`constantize` for nil; a missing id is a 404), dashboard positions (`TypeError can't convert X into Integer`), and an unknown peer review (`asset` for nil). |
| fe5fa086cf4 | merge.rs: re-reads after the write answer `Fallback::AFTER_WRITE`. The NRPS Link header is ASCII by construction (`expect`). |
| 9e2cbcb8548 | wiki `front_page` with no front page: the course 401 page with WIKI_RIGHTS and the wiki data env. A logged-out viewer goes to login with no-store. The redirect to /pages keeps `cache_buster`'s headers (already wrong at HEAD). |
| 9c10778e639 | accounts: `page_account` returns the account row, so admin_tools, course_user_search, permissions, theme_editor, reports_tab, reports and confirm_delete_user drop their re-read fallbacks. |
| 7b3581695e4 | `rust/scripts/sentinels-c`: gate 1 seed extras and case sets (`run.sh SET`). |

## Gates

- **Gate 1** (HTTP plus full public-schema row diff, admin/teacher/student/outsider/logged out/XHR):

  | Set | Identical |
  |---|---|
  | x404 | 66/66 |
  | late_policy | 40/40 |
  | eportfolio | 12/12 |
  | raises | 13/17 |
  | front_page | 35/36 |
  | env401 | 20/24 |
  | limit_user | 14/18 |
  | accounts | 80/96 |

  The DIFFs that remain are listed under Left. All of them were already there at HEAD, outside the changed branches.
- **Gate 2**, rust mode, 31 check-suite spec files (954 examples) that hit the changed actions: all pass. Two `context_modules_teacher_spec` examples (pagination back, move tray) failed in the long run. They passed twice on rerun in rust mode and in external mode.
- **Gate 4**: one mutation drops the Modules crumb and changes a late_policy message. It took x404 to 23/42 and late_policy to 34/40, and the tree was reverted.
- `write-safety/check.py`: 0 fallbacks after a write.

## Left

- **delete_peer_review unknown request:** now noted as Rails' `NoMethodError`. The page raise path still forwards in-context 500 pages to Rails ("500 page in a context"), so the response is still proxied. Its ErrorReport differs only in X-Forwarded-For.
- **ErrorReport `path_parameters`:** Rails adds `format: nil` for routes with an optional `(.:format)` (for example the limit_user s1 XHR 403). `route_path_parameters` skips patterns with `(`. This is a shared fix for every report.
- **Outcomes show pages** (course and account, 200 for admins and teachers), already wrong at HEAD:
  - `outcome_results_total_pages` is 0 (Rails gives 1).
  - The `{{ id }}` result URL is not escaped.
  - Account show pushes `outcome_details` (Rails pushes `outcome_alignment_v2`).
  - No `asset_user_accesses` row is written.
- **Account pages:**
  - 401 page `<title>` whitespace.
  - The cookie-consent script on the reports and confirm_delete_user 200 pages.
  - The reports page does not write the `visited_tabs` preference.
  - `reports_tab` and `/accounts/:id` cache headers.

  All were already wrong at HEAD. This change only touched the account row lookup.
- **front_page tab check:** a student in a course whose pages tab `tabs_available` hides is redirected to the course in Rails (`render_tab_disabled`). `is_pages_tab_enabled` lets it through, which was already wrong at HEAD.
- **Still falling back:**
  - eportfolio entry update's too_long (a 422 RecordInvalid page).
  - `web_zip_exports` feature off: the API renders an HTML 404 page.
  - `public_feed` for a private eportfolio (406 for the owner, not a raise).
  - `front_page` 401 with a front-page URL set (the page carries a temp record's PAGE_RIGHTS).
  - The re-read clusters outside the accounts set (`left.tsv` in the log dir) and the wiki and LTI `js_env` 401s.

  Each of these needs page or record modelling beyond a sentinel swap.

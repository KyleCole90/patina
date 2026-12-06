# Wave 18: params-pages (slot 9)

Input: 291 sites in `/scratch/w18-briefs/sites/params-pages.tsv`. `Fallback(` count over `rust/crates`
went from 7,803 to 7,770 (-33) at base `7e65e79fcae`. Some sites kept a narrower fallback, such as
"missing X" becoming "non-hash X": Rails crashes on those values.

## Commits

- `a5431812189` shared: `Params::require` (Rails 8 blank rule; `false` counts as present),
  `ApiError::param_missing` (the 400 `"X is missing"` body), `paginate::invalid_page`
  (BookmarkedCollection's InvalidPage 400), `Ctx::user_id`, and `page::feed_problem` (the
  `shared/unauthorized_feed` 400 page, moved here from calendar/feed.rs).
- `6a8d5e8d686` ParameterMissing in 18 files:
  - Covers gradebook columns, column data, overrides, late policy, settings and filters;
    grading period sets and periods; LMGB; terms; pacing and blackout dates; CSP;
    account notifications; shared brand configs; sub-accounts; assignments; tokens;
    asset processors; public JWK; and the YouTube scan.
  - Uses Rails' check order:
    - Custom columns, shared brand configs and sub-accounts read the param before
      authorization.
    - Assignments update and grading period sets update read it after.
  - Also fixes three parity bugs:
    - `render_json_unauthorized` 403 had no-cache headers.
    - gradebook_settings `{}` answered 200.
    - A blank boolean wrote `false` where Active Record writes nil.
- `c94c14eeaa2` web-route bearer tokens:
  - `Ctx::build` reads tokens only on `/api/` paths, as Rails does, so 17 files had dead
    token checks or duplicate `require_session_user` copies. They are removed.
- `debb96d44be` feeds:
  - Bad, unpublished or unknown codes on 7 feed actions render the 400 page.
  - An unknown user code clears `@current_user`.
  - Announcements keep their active tab.
- `2b5eb706ca3` bookmarks:
  - A numeric `page` above 1 answers 400 for planner items, todo and enrollments.
  - Junk bookmarks mean the first page.
  - The planner Link header keeps `users/self`.
- Gate scripts (`rust/scripts/params-pages/`) and this doc.

## Gates

- **Gate 1** (`run.sh require|feeds|bearer|pages`, HTTP and full DB diff, with logged-out and
  refused users):
  - require 281/292. The remaining diffs are proxied or pre-existing:
    - grading_period_sets: terms saved with the param missing fall back.
    - The valid update with term changes enqueues `recompute_scores_for_batch`, where test-mode
      Rails runs it inline. Pre-existing.
    - CSP lock: Rails' Account save moves a singleton job's `run_at`. Pre-existing.
    - Real-clock `updated_at` noise in proxied cases.
  - feeds 52/54: in the forums feed, `sort_by(&:updated_at)` ties because seed timestamps
    are equal, and Ruby's sort is unstable. Pre-existing.
  - bearer 22/22.
  - pages 44/45: Rails differs from itself on `last_activity_at`.
- **Gate 2** (`gate2.sh`, check-suite ids, rust and external):
  - 36 spec files: 16 API files plus 20 selenium files, at least one for each touched action.
  - 1,384 examples per mode, 0 failures in either mode.
  - The traffic map listed 85 files. Most of them are assignment and gradebook selenium
    files that only send valid params.
- **Gate 4** (`mut.patch`, `param_missing` message): the mutant fails 6/6 400 cases and
  passes the 401/403 cases.

## Left, and why

- Format-suffix non-HTML pages: Rails answers MissingTemplate 500s, with ErrorReport text that
  embeds Ruby gem paths, or 406s.
- ICU non-ASCII sort: needs ICU 70 collation weights.
- SimpleBookmarker pagination (tokens, pseudonyms, graded_submissions, lti_apps): needs a
  bookmarker port.
- The web (HTML/XHR) ParameterMissing page.
- NoMethodError 500s (alerts, blackout `bulk_update` missing): need ErrorReport parity.
- i32 RangeError in module writes: 500 plus ErrorReport.
- Courses feed with a group membership code: Rails renders the refusal with the group as
  `@context`, including its navigation.
- Planner bookmark base64, label or leaf-shape failures, and string bookmarks on other
  collections.
- Non-hash values that crash Rails.
- Other local `ar_bool` copies (AGS scores, modules, assignments): not reviewed.

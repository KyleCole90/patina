# w18 html-content

The HTML content family: 161 triaged sites (sanitize, user-content rewrite,
Stringex/titleize, mini-markdown, minijinja, i18n templates, asset manifest,
format suffixes, mention spans).

## What changed

- `7d95634cb54` **Crass port; CanvasSanitize total.**
  - `crates/a11y/src/crass.rs` ports the Crass 1.0.6 tokenizer and parser, plus the Sanitize 7.0.0 `CSS#properties!` rules.
  - Sanitizer fixes:
    - Template contents are children.
    - Foreign attribute prefixes are kept.
    - Scripting is off (`<noscript>`).
    - Void elements and the pre newline apply to the HTML namespace only.
    - ASCII `\s` in the protocol and id checks.
    - definitionURL and font-weight removed from the allowlists, as in Ruby.
  - `tests/sanitize_corpus.rs` diffs 2,991 Rails outputs in canvas and default modes. Every case matches, except `<select>` input, which is refused because Gumbo keeps the old select content model.
- `3d05eef7ae9` **Stringex and titleize ports.**
  - `web/src/stringex.rs` ports `to_url` and `WikiPage.url_for`, using the unidecoder tables.
  - `web/src/inflector.rs` ports `titleize` with Canvas's acronyms.
  - They match Rails on 2,192 corpus cases (`rust/scripts/html-content/slug_corpus.rb`).
  - `i18n::mt_value` and `mt_literal` render `mt()` values the way i18nliner's `markdown_escape` does. A value renders as `h(squish(v))` unless it contains a backslash or is blank. Rails was probed in all 4 contexts used.
- `3226213d839` **Sanitize sites.**
  - Every sanitize site now calls `user_content::sanitize`.
  - Removed the plain-text skips, which were wrong: Rails escapes `>` and NBSP and drops control characters in plain text too. Quiz descriptions and question HTML had stored these raw.
  - `quizzes/grader.rs` now uses `Fallback` in place of its own error type.
- `23cbdd25c58` **Slug sites.**
  - Pages create, retitle, create-via-url, duplicate and revert, plus the HTML edit/show of nonexistent pages, now serve non-ASCII and punctuated titles in Rust (course and group).
  - Eportfolio categories and entries, and module item titles, also use the Stringex port.
  - The missing-page redirect builds Rails' double-escaped `Location`.
  - Eportfolio routes now read a browser-like `Accept` without XHR as HTML, as Rails does (it answers 302, not JSON).
- `ca344dfaa1f` **mt() sites.**
  - The courses#index invitation (course, section, email), the courses#show conference title and the self-enroll pages fall back only for a backslash or blank value.
  - Before, they fell back for any markdown character.

`Fallback(` count: 7,803 -> 7,758 (-45) on this change alone; rust-port was at 7,555 with every worker's commits when it landed.

## Gates

- **Gate 1** (`rust/scripts/html-content/run.sh all`, slot 6, 113 cases, full DB diff):
  - HTTP is identical in 113/113 cases; Rust served 101.
  - The 12 proxied cases:
    - Refused page edits (pre-existing fallbacks).
    - The backslash `mt` values (intended).
    - The `<math>`/`<template>` bodies, through the `api_user_content HTML rewrite` fallback.
    - The non-XHR eportfolio post.
  - Every sanitized or slugged stored value matches Rails. The remaining row diffs are pre-existing in write paths this change didn't touch (it only replaced the sanitize or slug call):
    - Rust writes `versions` rows to the parent table, while Rails writes `versions_0`.
    - Page and topic creates miss Rails' `asset_user_accesses` row.
    - Assignment and quiz-question creates don't touch `courses.updated_at`.
    - The first question added to an assignment-less quiz doesn't create the quiz's assignment, post policy and submissions.
    - Outcome subgroup create sets `root_learning_outcome_group_id`, where Rails leaves it NULL.
    - Topic create's `stream_items` YAML and materialized view differ.
  - The seed creates the frozen month's auditor partitions, as production's partitioner keeps them.
  - `diff.py` also masks per-run values (`secure_params` JWT, `lti_context_id`, `anonymous_id`) and whitespace between tags.
- **Gate 2** (slot 6, external and rust):
  - **API files:** the 19 check-suite API files that hit the changed routes, 2,497 examples per mode. External: 0 failures. Rust: 0 failures, except 6 in `groups_api_spec`. Those come from a pre-existing panic outside this change (`crates/policy/src/lib.rs:93`: "no enrollment_facts::Group rule names manage_sis", on `GET /api/v1/groups/:id/users`).
  - **Selenium:** 46 files and 378 examples, ranked by hits on the changed routes. The full selenium list (161 files, about 5,300 examples) was too long to run. External: 0 failures. Rust: 12 failures (Chrome "no such frame" errors, an infinite-scroll count, an assign-to save), and all 12 pass on a rust rerun.
- **Gate 4** (`gate4.sh`, `user_content::sanitize` returning its input): 46 HTTP diffs, against 0 for the real binary.
- **Write safety:** 0 fallbacks after a write.

## Left, and why

- **user-content-html-rewrite / api-user-content:**
  - `api_user_content` still falls back for MathML, `<template>` and other inputs its rewrite doesn't port.
  - Quiz question and answer rendering needs per-site prerendering through `user_content::rewrite`.
- **html-mention-span-parser:** needs libxml2 HTML4 (Nokogiri::HTML) round-trip parity, a second parser port.
- **page-non-html-format:** depends on `respond_to` per-format features, not on HTML.
- **minijinja-render, page-template-i18n, asset-manifest-lookup:** not started. Each is its own renderer, translation or manifest port.
- **Discussion topic 64KB/NUL validation guard:** still falls back.
- **courses#show conference:** the title now renders in Rust, but other conference fallbacks (time zone, rights) remain.
- **Sanitizer:** `<select>` input is refused because html5ever parses it unlike Gumbo. Inputs over 400 attributes or 10,000 levels deep (Ruby raises) go to Rails.

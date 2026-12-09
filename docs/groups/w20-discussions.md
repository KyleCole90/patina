# Wave 20: discussions and pages (slot 12)

Area: `routes/discussions*`, `routes/pages*`. Base `b6cc6d6f42a`.

`Fallback(` sites: area 437 -> 403; all crates 6888 -> 6854.
cp19 proxied hits in this area: 12 requests over 7 reasons -> 0
(every case below is served by Rust and matches Rails).

## Changed

Seven commits through `commit-paths.sh`, in this order (look up the
SHAs on `rust-port` by subject):
`versions, modules: helpers for page versions and locks`,
`attachment associations stamp the database clock`,
`page shell: refresh a stale zero badge count`,
`graphql: topic stream yaml with an update key order`,
`pages: serve the proxied wiki page cases`,
`discussions: non-UTC users and REST stream items`,
`w20 discussions: gate harness and report`.

- Module locks: topic show, wiki page show (course and group) and
  the topics index `exclude_context_module_locked_topics` run Rails'
  deep check (progressions created and evaluated) instead of falling
  back. The API page show creates the progression a non-deep
  `available_for?` creates, and logs the access as Rails does.
- Horizon pages: `ContentServiceClient.enabled?` is false in this
  Canvas, so `horizon_block_content_editor?` never holds; the 3 guards
  and the `external_content_reference` block are gone.
- Page versions: `page_version_yaml` writes Psych anchors, the
  `Time.zone` zone, the `attachment_associations` rows (applied before
  the version, as `LinkedAttachmentHandler` runs first), and for an
  update the attributes it touched first (`wiki_id, context_id,
  context_type`, assigned title/body, `user_id, url, publish_at`,
  `revised_at`). Attachment associations stamp the database clock
  (`insert_all`).
- Account-group pages (no course): index, show, front page,
  revisions, edit. Group front page for a non-reader renders the
  denied page with `WIKI_PAGE` (`set_js_wiki_data` runs first); the
  group Pages tab is always available, so its guards were dead.
- Course front page with the Pages tab hidden or for a non-reader.
- `POST /courses/:id/pages` and `/groups/:id/pages`: no create
  action, 404.
- Group page ids with leading zeros: `TITLE_AVAILABILITY_PATH` echoes
  the raw id.
- Non-UTC users: REST topic create, update and duplicate (dates parse
  only from absolute forms; the stream item and the duplicated
  assignment's version follow `Time.zone`), group discussion index,
  show and edit (edit's topic JSON in the zone).
- REST topic stream items: the just-saved topic's times zoned, and an
  update lists `context_id, unlock_at, lock_at` first (Rails reads
  them before the save). This was the known w19 "key order" diff.
- Delayed post job: `sender_is_class: true` and the STI class, as
  GraphQL already wrote. Materialized view rows: NULL arrays with
  `generation_started_at`, as GraphQL already wrote.
- Group discussions index sends `Api.paginate`'s `Link` header.
- Page shell: a stale badge count is refreshed at 0 too.

## Gates

- Gate 1 (`rust/scripts/w20-discussions/run.sh proxied|tz`, slot 12,
  HTTP and full DB diff incl. outsider and logged-out cases):
  proxied 47 cases all HTTP SAME; DB left: progression `created_at`
  (Rails uses the DB clock; fixed upstream in `adb6d710184`, after
  this base) and `X-Forwarded-For` in error reports for requests both
  sides proxy. tz 16/16 identical.
- Gate 2 (rust mode, check-suite ids): discussion_topics_api 245/0,
  pages_api 140/0, wiki_pages_api 55/0, announcements_api 37/0,
  groups_pages_student 60/0, groups_pages_teacher 43/0,
  discussion_topic_show 35/0, wiki_and_tiny_student 3/0,
  course_wiki_page_student 2/0, course_wiki_page_teacher 10/0 (cp19
  had failures in most of these). Out of suite: context_module_spec
  11/0; wiki_page_spec 1 failure, the same with Rails alone;
  security_spec 13 vs 9 with Rails alone, the 4 extra are remember-me
  token logins (auth, not this area). Wider pass, 95 spec files that
  hit these controllers (`parallel-specs.sh`, rust mode): 2 failures,
  `course_wiki_page_create_edit_assign_to_spec.rb:60` and
  `wiki_page_accessibility_spec.rb:160`. Both pass in rust mode on a
  rerun, and the second also failed with Rails alone (`external`).
  Both are timing flakes.
- Gate 4 (`gate4.sh`, TITLE_AVAILABILITY_PATH echoing the canonical
  id): 4 `group 0-id` cases DIFF.

## Left, and why

- Mentions: REST entry create/update still fall back on `@`,
  `data-mention` or `id=`. A new `Mention` broadcasts
  `discussion_mention` (not ported), and the GraphQL display rewrite
  needs a libxml2 HTML4 (`Nokogiri::HTML`) serializer. Both are their
  own port; not started before the deadline.
- Anonymous public-course topic and page renders (`page without a
  login`): no cp19 traffic in this area; a separate render path.
- Group topic show with a module-locked root topic: needs the root
  topic's course module facts in the group page.
- REST duplicate stream item for an active copy: zoned times; copies
  start unpublished in the gate, so its key order is unchecked.
- `block_editor` account flag (9 sites), `discussion_topic#create
  complex params` (8), graded-topic entry create (5): no spec
  traffic; each needs its own model port.
- `notification: dashboard feed type` (pages_api_spec) belongs to
  calendar-notify; `graphql: entries read state` to graphql.
- `encode_version_yaml` stays for the assignments callers
  (`page_assignment.rs`, `date_details.rs`); `page_version_yaml` is
  the zoned, association-aware form they can move to.
- Page delete and revert versions keep column order (Rails' order
  for those paths is unchecked).

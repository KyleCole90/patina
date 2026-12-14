# Wave 25: shell, dashboard, multi-shard

Owner: w25-shell-dashboard (slot 12). Area: `web/src/page/**`,
`routes/dashboard*`, and every multi-shard (Switchman) site.

## Result

Landed in:

- 0e35299c8db `Cargo.lock: add the redcarpet crate`
- 2fd21f66c6c `web: render RCE tool descriptions with Redcarpet`
- 687a8b1fde2 `web: route other-shard ids, port dashboard raises`
- this report, with a fix to the gate seed

`Fallback(` sites (`git grep -c 'Fallback(' -- rust/crates/web/src`):

| Scope | Before (c920e64973f) | After |
|---|---|---|
| `web/src/page/**` | 30 | 29 |
| `routes/dashboard/**` | 37 | 24 |
| Multi-shard sites, all areas | 24 | 6 |
| All of `web/src` | 891 | 861 |

Both columns count this work alone, on its base. 687a8b1fde2 by itself
takes rust-port from 729 to 701 sites. At this report, rust-port has 685
in all of `web/src`, 26 in `page/**`, and 24 in `routes/dashboard/**`.

The new crate is `rust/crates/redcarpet`.

Proxied requests in the check suite: not re-measured. The ported sites fire
only on inputs the suite doesn't send: shard rows, rows that only direct SQL
makes, and Markdown tool descriptions. Gate 2 (below) found no failures in
rust mode.

## What changed

- **Multi-shard.** The environment-wide guards are gone:
  - accounts (6);
  - calendar (`ensure_single_shard`, 36 calls);
  - inbox (2);
  - self groups;
  - `conferences#for_user`;
  - K5 page views;
  - audit (10 callers).

  They proxied every request once any `switchman_shards` row existed, which
  Switchman's test helper always creates. In OSS every user lives on the
  default shard, so Rails differs only when a request names an id on another
  shard. A new request layer (`web/src/shard.rs`) proxies exactly those
  requests. It checks the path, query, and body (up to 1 MiB) for a 14+ digit
  id or an `S~L` id whose shard exists and isn't the default. An id on a
  missing shard stays whole and gets a 404, as `Shard.local_id_for` does.
- **Global ids on the default shard.**
  - `resolve_account` takes `<default shard id>·10^13 + id`.
  - `includes[]=global_id` prints the real global id.
  - Audit labels pseudonyms by `global_id`, and copied/reset course events
    link by `Shard.relative_id_for`. Linked courses come in heap order, as
    Rails' `Course.where(id:)` has no ORDER BY.
  - `user_list` v1 prints `Shard.default.as_json`.
  - `session_sync::global_base` caches the default shard id for the life of
    the process, so the Rust server must restart after the shard rows change.
- **`ensure_web_session_cookie`** is deleted, with its 19 calls; 5fad1bea22b
  (cp24) made it redundant. auth-ldap's queued `providers.rs` still called it,
  so the coordinator had auth-ldap drop that call.
- **Redcarpet.** `editor_button_json` renders a tool's description with
  `Redcarpet::Render::HTML.new(link_attributes: {target: "_blank"})`, then
  sanitizes it.
  - The `redcarpet` crate compiles the gem's own C core: redcarpet 3.6.1,
    MIT, `c/COPYING`. It skips the Ruby glue and adds a 40-line shim.
  - Its output is byte-identical to the gem's on a 21-case corpus covering
    lists, code, autolinks, raw HTML, references, tables, Unicode, and CRLF.
- **Dashboard raises.** Rows that only direct SQL makes now raise the error
  Rails raises, probed on Rails first:
  - stream items:
    - a topic or announcement context of an unknown class;
    - a nil context;
    - a user or account context;
    - a nil asset;
    - a conversation with no asset or author;
    - a missing course;
  - activity stream: the same rows;
  - planner notes and items: unknown, non-constant, or course-less linked
    types, and the `linked_object_type` inclusion error on update;
  - anonymous peer reviews with a nil `anonymous_id`.

  The stream-items and planner-items 500s keep `stale?`'s
  `max-age=0, private, must-revalidate` and the paginated `Link` header, using
  `after_write::note_after_stale`.
- **Sidebar to-do.** The teacher to-do list now renders `needs_reviewing`
  (peer reviews):
  - the A2 or submissions URL;
  - the reviewee name, anonymity, and pronouns;
  - the due date or "No Due Date".

  Two or more reviews still proxy, because Rails takes them without an ORDER
  BY.
- **Other fixes found by the gate.**
  - `/api/v1/accounts/:id/courses` pagination links echo the raw id (`self`).
  - A logged-out `/search/rubrics` skips the cache buster and the session
    cookie.

## Gates

- **Gate 1.** Script: `rust/scripts/w25-shell-dashboard/run.sh SET`. It seeds
  with `seed.rb`, compares both servers on HTTP responses including
  `set-cookie` names, and compares DB rows on writes.
  - `shard` (the default shard plus `canvas_test_shard_1`): 174 of 178 identical.
  - `noshard`: 165 of 169 identical.
  - `review_*` (7 sets): all identical.
  - `odd_*` (19 sets): all identical.
  - The remaining diffs predate this work:
    - `appointment_groups#edit` renders no `INST.editorButtons` for
      `@group.contexts_for_user(user).first` (owner: calendar).
    - `/courses/:id/assignments` prints `grading_scheme` 0.94 as
      0.9399999999999999 (owner: assignments).
  - `rust/scripts/w24-auth-api/run.sh cookie` (`EXTRA_SEED=cookie_seed.rb`),
    on the build without the helper: 6 of 6 identical, so a cookieless login
    still gets `_normandy_session`.
  - `seed.rb` now drops a leftover `canvas_test_shard_1` schema with the shard
    row, so `shard` can follow `noshard`.
- **Gate 2.** `both-modes.sh --only "external rust"` on the check-suite
  examples of:
  - accounts, roles, and admins APIs;
  - the three audit APIs;
  - calendar events and appointment groups;
  - stream items and todo items;
  - conversations and search;
  - the dashboard sidebar, to-do, recent activity, and dashboard selenium
    specs;
  - calendar planner notes;
  - the student planner.

  Result: 0 failures in both modes on 18 files (1,038
  examples). The accounts, roles, admins, and authentication audit
  APIs ran on the build before the dashboard and audit course fixes,
  which do not touch them; the rest ran on the final build. One
  student planner example failed once on a click intercepted by an
  overlay and passed when rerun.
- **Gate 4.** The mutant drops Redcarpet's `target="_blank"`, and gate 1
  `noshard` fails on the course pages that carry the tool: 161 of 169 identical; course home and
  course assignments differ for teacher and s1. Reverted, rebuilt, and
  `cargo test -p redcarpet` passes.

## Left

- `dashboard_sidebar`:
  - ungraded quizzes: the submitting list needs a quiz row type;
  - two or more peer reviews, and moderation items: Rails has no ORDER BY;
  - peer review sub-assignment ties;
  - checkpoint and sub-assignment rows without a parent: corrupt rows, not
    probed;
  - a `coming_up` context.
- Page views pv4 (activity, `page_views`, `custom_data`): needs a pv4 client
  and a fake service.
- Cross-shard data:
  - `activity_stream` and `dashboard_stream_items` items stored on another
    shard;
  - user merge and split across shards (`associate_with_shard` and
    `relative_id_for` writes);
  - jobs2 non-default job shards.

  Rust's SQL names `public.` tables, so it can't read another shard's schema.
- `web/src/page/**`: most sites are callers' opt-ins:
  - `context.rs`: any_root, k5, horizon;
  - `shell.rs`: locale and UTC.

  Their callers' owners decide. Also left in `web/src/page/**`:
  - tab labels in a locale;
  - tabs whose tool settings raise in the layout;
  - the user uuid save and the browser_locale save;
  - session state.
- The `mt` markdown titles (`courses#index` invitations, `self_enrollments`,
  conference notices) are I18n `mt`, not Redcarpet. They belong to their
  areas.

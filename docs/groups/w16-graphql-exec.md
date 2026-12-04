# w16 graphql-exec

## What changed

Commits, in landing order (the queue lands them as one stack):

1. `30896008433` web: add async-graphql-parser (new crate)
2. `6c47695845d` web: add async-graphql-value (new crate)
3. `11103172c4b` web: name the Ruby exception an after_write raises
4. `ec93a40759a` graphql: run any projection of a known document, which also
   carries the gate 1 resolver fixes below
5. `11d2b737031` graphql: UpdateDiscussionTopic on a post_delayed topic

### post_delayed topics (`11d2b737031`)

The last GraphQL request the cp16 check suite proxied: the edit page saving a
topic created with a future date. Rust now follows Rails' state rules for it.
`published: true` makes the topic active before the dates run; without it the
topic stays post_delayed. Stream items and a new file's lock follow the date.
A kept file on a state change still goes to Rails.

Gate 1: `rust/scripts/graphql/w15/udt.sh` cases t6-t11 on slot 9 gave 13/13
identical responses, 0 DB diffs, and a 302 on both servers when logged out.
Gate 2: discussions edit and new page specs, 129/129 in both modes.

### The executor (`routes/graphql/exec.rs`)

Before this change, a resolver ran only when the request's document hashed
exactly to the one it was written for. Now, when no resolver claims the
request, `exec::plan` parses the request and compares it field by field with
every registered document (`doc::known_docs`). The request may reorder fields,
add aliases, use fragments, select a subset, or add `__typename`. If it does
nothing else, the matching known document runs with the same variables, and
the JSON is reshaped to the request's keys, order, typenames and error paths.

The executor also enforces these checks:

- Rails' anti-abuse limits: 20 aliases, 5 directives and 5000 tokens, or the
  known document's own counts when a `graphql_tuning` plugin setting exists.
- Single operation, declared and used variables and fragments, and variable
  types equal to the known document's.
- `@include` and `@skip` are the only allowed directives.

A request that fails any check still falls back before running anything. A
reshape miss on a mutation is `Fallback::after_write`.

### Resolver fixes found by the gate

- NextSubmission: ids now follow GraphQLNodeLoader, including invalid input
  and UnsupportedTypeError.
- peerReviewStatus: now gated as in Rails.
- CommentBank pageInfo: the typename now matches Rails.
- Gradebook outcomes: now create the course root outcome group like Rails.
- Course and assignment root ids: now follow
  parse_relay_or_legacy_id (`helpers::root_id_arg`).

## Gates

- **Gate 1 (slot 9):** `rust/scripts/graphql/exec/gate1.sh` ran every known
  document plus its variants (reorder, alias, subset, `__typename`) as a
  teacher, a student, an outsider and logged out. Normal ids: 1648/1648
  identical, 1318 served by Rust. Bad ids "", 1.5 and 12abc: 1648/1648 each.
  Fixture row counts were equal on both sides.
- **Gate 2:** 9 check-suite files that hit /api/graphql passed 256/256 on
  Rails and 255/256 on Rust. The one Rust miss is a known flaky
  speedgrader_comment_library URI::InvalidURIError. It also fails on the
  graphql-b binary, which does not include this work.
- **Gate 4:** with the reshape disabled, gate 1 drops to 1081/1648 identical.
- **Write safety:** `check.py` reports 0 fallbacks after a write.

## Counts

There were 1110 `Fallback(` sites in routes/graphql at the start and 1115
after this work. The increase comes from new named pre-write reasons. The 56
"unrecognized query document" sites now proxy only when no known document
covers the request.

## What's left

The one-off reasons in w16-graphql-a/b were not ported. In frequency order:

- CreateDiscussionEntry on a graded topic
- unparseable prefs YAML
- site_admin lookup
- grading standard YAML shape
- discussion entry mentions

Other gaps:

- `__typename` on the abstract Node root, and `__type`, still fall back.
- Some known documents (for example CourseRubrics and SharedCourseRubric)
  still fall back inside their own resolvers.

Cargo.lock: the new crates need the coordinator to commit Cargo.lock.

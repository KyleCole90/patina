# Wave 26 GraphQL

Across `routes/graphql.rs` and `routes/graphql/` in `web-graphql` and `web-core`, literal `Fallback(` sites fell from 44 at `4a8bbeffaa5` to 11. This includes the checkpoint planner in `a0be0663802` and removal of a grading error pattern in `e14940db34b`. Three remaining closures have 13 callers.

## Changes

* `9d1af810862`, `daec56bf7f7`, `1a4dfd4665a` shared file access and Kaltura calls, scoped inbox flags and handled captions, alignments, quiz items, peer reviews, comment counts, locks and invalid contexts.
* `554b3bd5863`, `b06e9b34bed`, `2ab2999fa25`, `6d1e055f254` shared scans, override validation, regrading and participant notices for topic edits, sections, dates, visibility and stream items.
* `70329d7c9d6`, `1d03bd7906e` shared InstFS signing for module and peer thumbnails, preserved redirect sessions and limited anonymous projections to permitted documents. Only unmatched requests try another resolver.
* `46c1642d23b`, `b069aa67fac`, `9a36dfdd40e`, `4dd3354cf98` shared assignment scans, group audiences and date permissions. Publication checks assignment visibility and draft policy. Later validation errors preserve assignment deletion and its version.
* `4f068b86ad0`, `84c9edbd78d` preserved timezone references in originality webhooks and enabled shared submission handling on first graded replies.

## Verification on slot 7

* Gate 1 compared HTTP and public database rows with `scripts/graphql/w26`. Services matched 26/26 using Kaltura and Outcomes fakes. Peer and context batches served 20/21 and 30/30 in Rust. Eight matching 500s differed in error metadata. Signed thumbnails then matched 12/12 and public projections 9/9, all native. Checks decoded claims and redirect sessions and normalized Ruby hash and variable job WAL positions.
* Older w25, w22 and w23 batches matched 36/36, 15/15 and 42/48 with 36, 5 and 35 native. Six matching 500s differed in error reports.
* After merging assignment and scan changes through `e14940db34b`, then override handling from `e9a18880123` and the split in `8559a3a9dd0`, rebuilt and repeated the affected Gate 1 batches. Rust served 83/87. Exact matches were 29/31 topic edits, 24/27 states, 24/24 broadcasts and 5/5 first replies. Five matching 500s differed only in error metadata. Rails handled three old or deleted links and one graded announcement. Standalone scans matched 200/403/401 for teacher, outsider and signed-out.
* Gate 2 covered 1,996 unique examples in 78 files across both modes. No GraphQL proxies in the passing Rust runs. `b3edb4ddbd4` waits for formatted dates and validation. The coordinator landed the Selenium changes. Planner, dropdown and group-name failures passed on reruns. After the split 236 examples passed with 1,051 native GraphQL requests.
* Gate 4 detected media, alignment, peer, context, scan, signing, login, projection, permission, removal, broadcast and submission mutations. The first section mutant survived so the next changed section results and scan rows. Serving-side checks caught identical proxied responses. Database checks caught missing stream items and wrong job sender despite HTTP 200. After the split both invalid override probes caught a missing course timestamp update, including the case where negative points take precedence. Verified source restoration.

## Dependencies

* Assignments, discussions and courses own restoration of old or deleted links, detached graded announcements, blueprint and checkpoint updates, group parent callbacks and cascades across submissions, rubrics, mastery paths and group moves.
* Modules and gradebook (other) need per-student SIS publication on completion. The course exporter in `7728283072c` marks all real enrollments pending and passes no user filter.
* Auth owns scoped developer-key checks on the JSON suffix. Resolver owners must supply missing node types, coercion and fields before dispatcher guards can distinguish valid Rails documents from invalid requests. Mutation projection misses after dispatch stay local.

| UTC start to verification | Ruby group lines | Rust additions / deletions | Cost and safety |
|---|---:|---:|---|
| Dec 14 18:30 to Dec 15 21:12 | 30,855 across GraphQL | 1531 / 977 | Build queues and concurrent assignment edits dominated. No new crates. Write safety flagged 77 unrelated sites before the split. Explicit checks on the split crates found six unrelated core page sites and none in GraphQL or assignments. Logs in `/scratch/wave26/graphql/`. |

# Wave 28 miscellaneous web proxies

All 16 assigned direct forwards are gone. Literal `Fallback(` sites in the touched
files stayed at zero. No new dependencies.

- 834d16fa761 handles course and account submission aliases. Missing assignment
  IDs use the action's parameter or record error in the resolved context.
- 027ce7b4168 keeps calendar deletion and group creation on the shared request
  path above 1 MiB and renders IMS errors locally. It uses the buffered body
  handling from 175c6955836. These forms still buffer the body in memory.
- f6f1b6e7ced resolves XHR course and catalog requests, quiz glob suffixes,
  missing schemas, unknown profile pages and ePortfolio string-ID requests.
  The shared page dispatcher recognizes the affected formats. The course show
  action reuses the web course serializer without update-only fields.
- 6ea6b533373 handles group file HTML, assessment previews and typed downloads.
  The shared file renderer loads the group and its permissions. Deletion
  preserves late context errors without replaying a committed write.

## Checks

- Slot 5 matched Rails for 104/104 HTTP cases including 24 write comparisons
  against public schema rows. All ran in Rust. Use the invocation in
  `rust/scripts/w28-proxies-misc/cases.py` with the shared errors seed.
- Four IMS re-registration checks matched including invalid JSON, missing
  credentials, missing contract and a successful write. The fixture account
  sequence started at 5 million to keep normalization IDs distinct from
  course and tool IDs. The initial overlapping IDs produced a false row diff.
- The traffic selection covered 98 files with 2,404 check-suite examples.
  Two additional LTI traffic files had no suite IDs. External Rails passed
  2,401 and Rust passed 2,403 on first run. Rust passed all three Rails
  failures. The remaining student planner footer click interception passed
  unchanged in both modes on rerun. Captured suite and retry logs contained
  23,871 Rust responses and zero proxy responses.
- Gate 4 detected the changed course submission show response (400 to 404)
  and body. Reverted the mutation. Write safety found zero post-write exits.
- Rebuilt after merging shared request handling, quiz routes, worker exports
  and course callbacks. Repeated the HTTP and IMS comparisons. After merging
  serializer changes, repeated the HTTP comparisons and both group file
  browser specs (103 passing, 850 Rust responses, no proxies).

The remaining shared page and router handoffs are tracked in
[w28-proxies-core.md](w28-proxies-core.md). No unassigned direct calls
were found. The tests cover the selected triggers and observed traffic.

| UTC | Ruby lines | Rust added / removed | Main waits |
| --- | --- | --- | --- |
| Dec 16 13:48 to Dec 17 01:14 | Cross-controller branches, no route group | 275 / 149 | Build queue, rebases, Selenium |

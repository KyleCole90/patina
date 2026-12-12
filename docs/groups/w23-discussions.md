# Wave 23 discussions and user content

No implementation commit landed. The coordinator stopped the wave before
Rust gate 2. The area still has 259 `Fallback(` sites, unchanged from
d6b92e350f3 (236 discussions and 23 user content). The cp22-rust and
cp22-proxied logs had 94,410 Rust requests and five proxies across Canvas,
zero proxies in this area. The area remains at zero in those runs. The
route inventory had no missing discussion, announcement or feed routes.

## Ungated work

The local patch at `/scratch/wave23/discussions/ungated.patch` is based on
76f35a0aca6. It reduces the count to 70 in the patch only. It includes
topic-scoped entry writes, validation, graded submission and stream
callbacks, summaries, access checks, course and group pages, messageable
users, file links, mobile content and 431 seeded cases. All remain to land.

The last completed gate 1 build matched 421 of 431 HTTP and full database
comparisons. Ten differences involved group XHR breadcrumbs, the student
view button on a search error, Office headers, rollback of invalid topic
uploads and two proxied web reply upload errors. The patch includes
subsequent fixes and upstream merges. The last build was interrupted
before it verified them. Gate 4 caught a deliberately broken topic check
on entry deletion. Rails gate 2 passed 2,099 examples across 75 files.
Rust gate 2 remains unrun. Logs and spec batches are under
`/scratch/wave23/discussions`.

## Dependencies remaining in the patch

- Assignments and grading own grouped assignment lifecycle, checkpoints,
  differentiated dates, rubric cascades, locks and module progression.
- Calendar-dash owns mention, group and broken-link notifications.
- Files owns attachment replacement, thumbnails and media processing.
- Groups and accessibility own HTML parser and sanitizer edge cases.
- Auth and shell own method overrides, credential loading and page errors.
  Pages-k5 owns anonymous course layouts. LTI owns asset processors.

Rebuild against current rust-port, rerun the 431 comparisons, and verify
both spec modes before landing any code.

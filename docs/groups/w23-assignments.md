# Wave 23 assignments, slot 6

No implementation landed. The coordinator stopped the wave during gate 2.
From d6b92e350f3 to wrap-up, assignments stayed at 178 lines containing
`Fallback(` (179 occurrences). No registrations missing. cp22 had zero
owned fallback reasons and one assignment page proxy from LTI, already
fixed by 296660da2d6. Those counts are unchanged by this work.

The draft at `/scratch/wave23/assignments/ungated.patch` applies to
073b043b6fa (verified with git apply --check). It reduces the count to
140 lines (141 occurrences). It covers date validation, quiz and topic
saves, annotations, checkpoint propagation, duplicate and alignment
retries, late policy, editor errors, menu tools and rubric ownership.
It includes shared grading and discussion stream changes. Resume gate 2
before landing. Other work remains in LTI launches, localized templates,
moderation, regrading, broadcasts, destroy cascades and checkpoint creation.

Gate 1 matched 103 writes and 40 reads directly, including full row diffs
with generated file UUIDs, submission IDs and clock values normalized.
Gate 4 caught the changed disabled-quiz message. Rails ran 3,488 examples
in 130 files with 3 failures. Rust finished 1,459 in 36 files with one
failure in module selective release. All 1,350 observed assignment requests
ran in Rust. The merged helper signatures rebuilt, but the repeat gate
and route tests remain pending. Write safety flagged only base bookmarks.

| UTC on 2026-12-12 | Ruby lines | Rust lines landed |
|---|---:|---:|
| 05:09–15:24 | 22,827 (13,955) | 0 |

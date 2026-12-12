# Wave 23 grading, modules and rubrics

No implementation landed. The coordinator stopped the wave before the
Rust-mode check-suite run. The owned paths have **180 → 180** literal
`Fallback(` sites from the original d6b92e350f3 through a9aa8c831af.
Both cp22-rust and cp22-proxied had zero owned hits at baseline. The
landed change is documentation only, so those counts are unchanged.
No owned controller had an unregistered route.

## Recovery

The local patch `/scratch/wave23/grading/w23-grading.patch` is relative
to a9aa8c831af and includes the new files and gate fixtures. Reverse
application checked against the worker tree. Logs and batch lists are
under `/scratch/wave23/grading/`. The patch has **25** remaining sites.
It still needs a build and both-mode verification before landing.

The patch covers the missing wiki and course update on the classic
modules page, K–5, mastery paths, locks, module publication and copies,
assignment versions, pacing and late policies, grading and submission
callbacks, comment streams, notices, rubric writes, alignments, outcome
imports and rollups. It includes shared error rendering after writes.

## Evidence before shutdown

- Gate 4 caught the disabled wiki creation in both courses and wikis.
  The reverted build restored both rows. Parsed module markup matched
  in the no-wiki cases, with whitespace differences in the raw HTML.
- The last complete gate 1 run matched 658 of 715 HTTP and database
  comparisons. Remaining differences included HTML formatting, shared
  LTI and context fallbacks, wiki version and stream YAML key order,
  authorization errors and comment timestamps. Later fixes and six
  additional rubric-copy cases are unverified. The final build was
  stopped during compilation. The new linkification unit test did not run.
- Gate 2 Rails completed 3,984 examples in the first suite and 1,714
  additional examples, with eight and one failures respectively.
  The Rust run never started. The write-safety check previously found
  only the three existing bookmarks warnings.

## Remaining dependencies in the patch

- Assignments owns the remaining copy dependencies for plagiarism,
  processors, external tools and complex sub-assignments. Courses owns
  grade export on module completion.
- LTI tools owns asset processor platform delivery. The shared
  notification planner needs recipient, channel and policy handling
  for grade notices. These account for the remaining grade error paths.
- External integrations remain for PV5, Academic Benchmark, Outcomes
  Service, New Quizzes, rubric generation, VeriCite and Turnitin.
- Submission comment PDFs need font subsetting for non-WinAnsi text.
  Adding a crate such as `subsetter` needs approval.
- Recheck shared shell, login, LTI launch and quiz fallbacks against
  the current branch, plus discussion stream serialization order.

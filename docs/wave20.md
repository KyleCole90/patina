# Wave 20

Checkpoint 19 (cp19.md) left 6,888 `Fallback(` sites, 69 proxied
requests in the check suite (62 of them `jwts refresh token`), 384
in the 107 files outside it, and 255 Rails routes Rust never
registers. Kyle's goal: the port at 100%, with nothing proxied to
Rails, before any benchmark.

Wave 20 gives every area an owner. Each worker drives its area's
proxied reasons, unregistered routes and `Fallback(` sites to zero,
in that order, and names the owner of anything it can't finish.

## Workers (slot)

| Worker | Slot | Area |
|---|---|---|
| auth-jwt | 1 | auth, web/api, services JWT, jwts refresh |
| lti-reg | 2 | LTI registrations, deployments, controls |
| lti-tools | 3 | rest of LTI, dev_keys |
| graphql-a | 4 | graphql files A-M |
| graphql-b | 5 | graphql files N-Z |
| assignments | 6 | assignments |
| submissions | 7 | submissions, speedgrader, gradebook |
| courses | 9 | courses, enrollments, sections |
| users | 10 | users, dashboard |
| quizzes | 11 | quizzes |
| discussions | 12 | discussions, pages |
| files | 13 | files, migrations, job enqueue |
| groups | 14 | groups_collab, eportfolios, accessibility |
| calendar-notify | 15 | calendar, broadcast notifications |
| modules | 16 | modules, pacing, grading_config |
| accounts-shell | 17 | accounts, registration, sis_jobs, page shell |
| rubrics-misc | 18 | outcomes_rubrics, rubric routes, other areas |

All workers run Opus at medium. Briefs: /scratch/w20-briefs/.
Rules: wave17.md, plus each worker re-reads the Rails action
before changing a site. Checkpoint 20 runs when the wave ends.

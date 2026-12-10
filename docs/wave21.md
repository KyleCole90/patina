# Wave 21

Checkpoint 20 (cp20.md) left 6,722 `Fallback(` sites, 13 proxied
requests in the check suite (9 of them `observer picker outside a
course`), 168 in the 107 files outside it (about 80 of them the LTI
registration services), and 131 Rails routes Rust never registers.
Kyle's goal is unchanged: the port at 100%, with nothing proxied to
Rails, before any benchmark.

Wave 21 keeps wave 20's area owners. Each worker drives its area's
proxied reasons, unregistered routes and `Fallback(` sites to zero,
in that order, and names the owner of anything it can't finish.

## Workers (slot)

| Worker | Slot | Area |
|---|---|---|
| auth-jwt | 1 | auth, web/api, login, otp, SNS |
| lti-reg | 2 | LTI registration services, deployments, controls |
| lti-tools | 3 | rest of LTI, dev_keys |
| graphql-a | 4 | graphql files A-M |
| graphql-b | 5 | graphql files N-Z |
| assignments | 6 | assignments |
| submissions | 7 | submissions, speedgrader, gradebook |
| courses | 9 | courses, enrollments, sections |
| users | 10 | users, dashboard |
| quizzes | 11 | quizzes |
| discussions | 12 | discussions, pages, user-content rewriting |
| files | 13 | files, migrations, canvadoc previews |
| groups | 14 | groups_collab, eportfolios, accessibility |
| calendar-notify | 15 | calendar, broadcast notifications |
| modules | 16 | modules, pacing, grading_config |
| accounts-shell | 17 | accounts, registration, sis_jobs, page shell |
| rubrics-misc | 18 | outcomes_rubrics, rubric routes, other areas |

All workers run Gemini 4 Neon at high thinking. Briefs:
/scratch/w21-briefs/. Rules: wave17.md, plus the wave 20 commit
lessons in the common brief (merge onto HEAD before each request,
dependent changes in one request, at most 2 queued at once).
Checkpoint 21 runs when the wave ends.

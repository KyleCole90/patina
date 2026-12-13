# Wave 24

Checkpoint 23 (cp23.md) reached 0 proxied requests in the check
suite and in the 107 files outside it, with 0 unregistered routes.
1,257 `Fallback(` sites remain: code paths the specs never reach
that would still hand a request to Rails. Kyle wants them all
removed before any benchmark. New crates are allowed from this
wave on.

Wave 24 runs 14 area owners on Opus (medium effort), rebalanced by
the cp23 counts. Each drives its paths to zero `Fallback(` and names
the owner of anything it can't finish.

## Workers (slot, cp23 sites)

| Worker | Slot | Area | Sites |
|---|---|---|---:|
| auth-routes | 1 | routes/auth | 170 |
| auth-api | 2 | web/api, session, web/auth, security | 69 |
| lti-quizzes-pages | 4 | LTI, dev_keys, quizzes, respondus, pages, k5 | 36 |
| graphql | 5 | graphql | 60 |
| assignments | 6 | assignments | 139 |
| grading | 7 | submissions, gradebook, grading, modules, rubrics | 27 |
| courses | 9 | courses, sections | 183 |
| users-accounts | 10 | users, profile, enrollments, accounts, sis_jobs | 62 |
| discussions | 12 | discussions, user_content | 70 |
| files | 13 | files, migrations, file_store | 164 |
| groups | 14 | groups_collab, eportfolios, accessibility | 74 |
| calendar | 15 | calendar, inbox, notifications | 59 |
| dashboard | 16 | dashboard | 55 |
| shell | 18 | web/page, chrome, rescue, misc, db, unowned | 89 |

Briefs: /scratch/w24-briefs/. Rules: wave17.md and the lessons in
the common brief (waves 19-23). Checkpoint 24 runs when the wave
ends.

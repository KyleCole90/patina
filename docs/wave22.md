# Wave 22

Checkpoint 21 (cp21.md) left 4,052 `Fallback(` sites, 3 proxied
requests in the check suite (all `graphql: UpdateDiscussionTopic
assignment dates differ`), 8 in the 107 files outside it, and no
unregistered Rails routes. Kyle's goal is unchanged: the port at
100%, with nothing proxied to Rails, before any benchmark.

Wave 22 runs 17 area owners on Claude Opus at medium effort, with
areas rebalanced by the cp21 `Fallback(` counts. Each worker drives
its area's proxied reasons and `Fallback(` sites to zero, and names
the owner of anything it can't finish.

## Workers (slot)

| Worker | Slot | Area |
|---|---|---|
| auth | 1 | auth, web/api, session, security |
| lti-reg | 2 | LTI registrations, deployments, controls, reg/IMS services |
| lti-launch | 3 | LTI launches, authorize, deep linking, return pages |
| lti-tools | 4 | rest of LTI, dev_keys |
| graphql | 5 | all graphql files |
| assignments | 6 | assignments |
| grading | 7 | submissions, gradebook, modules, pacing, rubrics |
| courses | 9 | courses, enrollments, sections |
| users | 10 | users, profile |
| quizzes | 11 | quizzes, respondus, polls |
| discussions | 12 | discussions, user-content rewriting |
| files | 13 | files, migrations, file store |
| groups | 14 | groups_collab, eportfolios, accessibility |
| calendar-dash | 15 | calendar, dashboard, inbox, notifications |
| pages-k5 | 16 | wiki pages, context pages, k5, chrome |
| accounts | 17 | accounts, registration, sis_jobs, feature flags |
| shell | 18 | page shell, rescue, misc, everything unowned |

Briefs: /scratch/w22-briefs/. Rules: wave17.md, the wave 20
commit lessons, and the wave 21 lessons in the common brief (run
the guard yourself when a request fails; meet a shared helper's
preconditions). Checkpoint 22 runs when the wave ends.

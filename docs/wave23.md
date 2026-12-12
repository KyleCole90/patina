# Wave 23

Checkpoint 22 (cp22.md) left 3,541 `Fallback(` sites, 1 proxied
request in the check suite (`inline_view with a CSRF token`), 3 in
the 107 files outside it (2 reasons, one of them the Rails-only
`media_download.mp4`), and no unregistered Rails routes. Kyle's goal
is unchanged: the port at 100%, with nothing proxied to Rails, before
any benchmark.

Wave 23 runs the same 17 area owners on Codex gpt-6.3-astra at high
reasoning effort. Each worker drives its area's proxied reasons and
`Fallback(` sites to zero, and names the owner of anything it can't
finish.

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

Briefs: /scratch/w23-briefs/. Rules: wave17.md, the commit lessons
in the common brief (waves 19-22). Checkpoint 23 runs when the wave
ends; wave 24 then rebalances areas by the cp23 counts.

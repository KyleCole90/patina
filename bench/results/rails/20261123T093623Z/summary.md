# Bench results: rails 20261123T093623Z

**Verdict: VALID**

Startup: 37.58 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus1-warmup (warmup) | 979 | 16.3 | 14.3 | 211.6 | 321.2 | 0 | 0.80 | 0.12 | 0.01 | 0.02 | 25 | 1090, 762 | 19083 | valid |
| vus1-1 | 6025 | 20.1 | 14.5 | 159.5 | 244.3 | 0 | 0.82 | 0.10 | 0.01 | 0.02 | 25 | 1126, 762 | 20287 | valid |
| vus1-2 | 5999 | 20.0 | 14.7 | 161.7 | 260.7 | 0 | 0.82 | 0.10 | 0.01 | 0.02 | 25 | 1126, 800 | 22121 | valid |
| vus1-3 | 6722 | 22.4 | 12.9 | 148.8 | 180.3 | 0 | 0.82 | 0.10 | 0.01 | 0.02 | 25 | 1139, 1065 | 22812 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 1 | 3 | 20.1 [20.0-22.4] | 14.5 [12.9-14.7] | 159.5 [148.8-161.7] | 244.3 [180.3-260.7] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 1 users |
|---|---|
| release_notes_unread | 7.5 / 13.5 / 22.0, 3488 |
| graphql_course_work | 56.0 / 80.3 / 167.2, 3545 |
| conversations_unread | 7.4 / 12.8 / 26.9, 2958 |
| content_shares_unread | 9.6 / 16.2 / 26.5, 2356 |
| planner_items | 13.9 / 131.5 / 215.4, 1126 |
| calendar_events | 149.0 / 252.9 / 388.6, 1022 |
| course_sections | 11.6 / 29.5 / 35.6, 556 |
| assignment_groups | 139.8 / 218.3 / 395.1, 500 |
| course_users | 126.4 / 251.9 / 344.0, 478 |
| gradebook | 67.5 / 128.9 / 180.1, 407 |
| modules_page | 84.2 / 194.7 / 268.2, 343 |
| gradebook_submissions | 147.1 / 248.9 / 358.3, 344 |
| dashboard | 46.2 / 86.2 / 151.0, 275 |
| dashboard_cards | 22.3 / 47.1 / 59.8, 237 |
| course_home | 115.8 / 245.4 / 369.5, 177 |
| assignment_page | 103.9 / 208.0 / 281.6, 162 |
| discussion_page | 85.0 / 136.9 / 189.4, 132 |
| modules_api | 83.3 / 134.2 / 169.7, 130 |
| pages_api | 42.2 / 58.1 / 59.0, 117 |
| create_discussion_entry | 71.7 / 175.3 / 231.0, 129 |
| assignments_index | 66.9 / 110.1 / 170.6, 74 |
| grade_submission | 94.1 / 135.6 / 176.9, 71 |
| course_enrollments | 163.2 / 236.0 / 254.3, 43 |
| account_users | 63.0 / 92.5 / 110.3, 36 |
| discussion_topics_api | 81.2 / 164.4 / 190.3, 40 |

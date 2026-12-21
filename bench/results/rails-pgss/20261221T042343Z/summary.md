# Bench results: rails-pgss 20261221T042343Z

**Verdict: VALID**

Startup: 38.52 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 703 | 66.6 | 394.3 | 1540.8 | 2086.7 | 0 | 19.38 | 1.92 | 0.09 | 0.05 | 25 | 1047, 919 | 22206 | valid |
| vus32-1 | 3438 | 112.5 | 176.2 | 844.4 | 1148.9 | 0 | 20.53 | 1.78 | 0.12 | 0.07 | 25 | 1083, 1061 | 25524 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 112.5 [112.5-112.5] | 176.2 [176.2-176.2] | 844.4 [844.4-844.4] | 1148.9 [1148.9-1148.9] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 24.9 / 505.7 / 629.5, 639 |
| graphql_get_assignments | 533.1 / 1080.1 / 1247.5, 621 |
| conversations_unread | 24.0 / 482.6 / 603.1, 556 |
| content_shares_unread | 32.0 / 505.5 / 662.9, 436 |
| planner_items | 142.8 / 774.4 / 955.5, 215 |
| calendar_events | 458.8 / 974.6 / 1360.3, 181 |
| course_sections | 39.8 / 510.5 / 617.2, 104 |
| assignment_groups | 493.2 / 1095.3 / 1162.9, 92 |
| course_users | 404.6 / 934.6 / 1166.6, 95 |
| gradebook | 285.3 / 749.7 / 868.2, 78 |
| modules_page | 379.4 / 945.8 / 1047.9, 88 |
| gradebook_submissions | 489.0 / 1091.3 / 1356.3, 60 |
| dashboard | 182.7 / 653.8 / 733.3, 39 |
| dashboard_cards | 95.5 / 562.0 / 629.2, 36 |
| course_home | 376.9 / 994.5 / 1363.0, 48 |
| assignment_page | 533.7 / 1107.0 / 1745.9, 25 |
| discussion_page | 336.3 / 1027.6 / 1478.4, 34 |
| modules_api | 259.2 / 674.1 / 815.5, 19 |
| pages_api | 116.6 / 488.4 / 593.7, 20 |
| create_discussion_entry | 317.9 / 712.1 / 789.2, 16 |
| assignments_index | 234.3 / 590.0 / 632.2, 10 |
| grade_submission | 368.9 / 1017.9 / 1171.2, 11 |
| course_enrollments | 556.7 / 1190.1 / 1278.3, 4 |
| account_users | 261.1 / 273.0 / 275.5, 6 |
| discussion_topics_api | 221.2 / 578.2 / 626.0, 5 |

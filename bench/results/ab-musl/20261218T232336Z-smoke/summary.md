# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: ab-musl 20261218T232336Z-smoke

**Verdict: VALID**

Startup: 0.14 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 322 | 41.5 | 88.7 | 5738.9 | 6958.2 | 0 | 17.75 | 0.60 | 0.01 | 0.02 | 1 | 314, 314 | 287 | valid |
| vus32-1 | 799 | 32.5 | 86.4 | 6286.7 | 13200.5 | 0 | 19.76 | 0.46 | 0.01 | 0.01 | 1 | 316, 316 | 297 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 32.5 [32.5-32.5] | 86.4 [86.4-86.4] | 6286.7 [6286.7-6286.7] | 13200.5 [13200.5-13200.5] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 26.6 / 63.5 / 84.8, 133 |
| graphql_get_assignments | 221.8 / 444.0 / 511.9, 137 |
| conversations_unread | 29.4 / 81.1 / 96.1, 124 |
| content_shares_unread | 32.4 / 75.1 / 102.9, 119 |
| planner_items | 134.0 / 305.0 / 375.1, 56 |
| calendar_events | 6061.6 / 6552.2 / 6634.9, 38 |
| course_sections | 218.0 / 505.2 / 552.9, 25 |
| assignment_groups | 7863.0 / 8717.1 / 8778.9, 19 |
| course_users | 326.8 / 683.9 / 696.8, 23 |
| gradebook | 625.3 / 816.3 / 986.8, 23 |
| modules_page | 1066.8 / 1505.3 / 1523.0, 21 |
| gradebook_submissions | 15428.2 / 22151.7 / 22396.8, 13 |
| dashboard | 399.2 / 909.3 / 937.7, 12 |
| dashboard_cards | 137.0 / 324.7 / 382.1, 9 |
| course_home | 1132.7 / 2001.9 / 2154.3, 9 |
| assignment_page | 424.4 / 1252.4 / 1385.0, 9 |
| discussion_page | 602.5 / 707.6 / 709.8, 6 |
| modules_api | 477.1 / 477.1 / 477.1, 1 |
| pages_api | 184.1 / 527.3 / 577.1, 7 |
| create_discussion_entry | 1207.1 / 1312.7 / 1322.1, 3 |
| assignments_index | 745.5 / 931.0 / 947.5, 2 |
| grade_submission | 1545.5 / 2477.6 / 2601.5, 4 |
| course_enrollments | 174.5 / 174.5 / 174.5, 1 |
| account_users | 1234.2 / 1248.8 / 1250.1, 3 |
| discussion_topics_api | 1849.9 / 1889.1 / 1892.6, 2 |

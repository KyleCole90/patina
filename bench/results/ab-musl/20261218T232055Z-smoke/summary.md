# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: ab-musl 20261218T232055Z-smoke

**Verdict: VALID**

Startup: 0.18 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 321 | 41.6 | 94.0 | 5706.4 | 6947.1 | 0 | 17.78 | 0.61 | 0.01 | 0.02 | 1 | 309, 309 | 283 | valid |
| vus32-1 | 796 | 32.6 | 89.8 | 6179.9 | 13114.8 | 0 | 19.83 | 0.46 | 0.01 | 0.01 | 1 | 312, 312 | 293 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 32.6 [32.6-32.6] | 89.8 [89.8-89.8] | 6179.9 [6179.9-6179.9] | 13114.8 [13114.8-13114.8] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 25.5 / 64.0 / 77.2, 133 |
| graphql_get_assignments | 223.0 / 446.8 / 490.6, 137 |
| conversations_unread | 28.3 / 75.0 / 102.7, 124 |
| content_shares_unread | 30.1 / 78.3 / 104.5, 118 |
| planner_items | 131.3 / 308.6 / 323.5, 56 |
| calendar_events | 5950.5 / 6578.4 / 6626.6, 38 |
| course_sections | 218.7 / 439.3 / 483.9, 25 |
| assignment_groups | 7830.2 / 8741.5 / 8745.5, 19 |
| course_users | 319.9 / 682.2 / 688.4, 22 |
| gradebook | 622.1 / 998.4 / 1024.5, 23 |
| modules_page | 1022.6 / 1632.6 / 1674.7, 21 |
| gradebook_submissions | 15397.4 / 22005.1 / 22326.7, 13 |
| dashboard | 372.7 / 760.1 / 936.1, 11 |
| dashboard_cards | 150.7 / 287.7 / 325.4, 9 |
| course_home | 1065.3 / 2021.4 / 2177.9, 9 |
| assignment_page | 441.4 / 1114.2 / 1234.9, 9 |
| discussion_page | 579.7 / 960.0 / 1023.6, 6 |
| modules_api | 525.4 / 525.4 / 525.4, 1 |
| pages_api | 187.0 / 479.3 / 524.3, 7 |
| create_discussion_entry | 1096.7 / 1204.1 / 1213.6, 3 |
| assignments_index | 726.1 / 893.3 / 908.2, 2 |
| grade_submission | 1551.0 / 2441.1 / 2553.1, 4 |
| course_enrollments | 169.8 / 169.8 / 169.8, 1 |
| account_users | 1239.5 / 1320.2 / 1327.4, 3 |
| discussion_topics_api | 1845.3 / 1850.6 / 1851.1, 2 |

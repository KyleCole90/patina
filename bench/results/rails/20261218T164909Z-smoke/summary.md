# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rails 20261218T164909Z-smoke

**Verdict: VALID**

Startup: 76.79 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 47 | 7.3 | 717.7 | 2782.8 | 3844.1 | 0 | 3.39 | 0.28 | 0.02 | 0.01 | 25 | 1049, 769 | 19271 | valid |
| vus8-1 | 325 | 15.2 | 276.0 | 1610.3 | 2390.2 | 0 | 4.27 | 0.42 | 0.03 | 0.02 | 25 | 1049, 790 | 20496 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 15.2 [15.2-15.2] | 276.0 [276.0-276.0] | 1610.3 [1610.3-1610.3] | 2390.2 [2390.2-2390.2] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 34.5 / 110.6 / 263.9, 54 |
| graphql_get_assignments | 872.8 / 1591.0 / 2211.4, 70 |
| conversations_unread | 40.7 / 96.7 / 472.7, 50 |
| content_shares_unread | 52.8 / 119.0 / 161.1, 45 |
| planner_items | 537.5 / 1679.1 / 1810.1, 20 |
| calendar_events | 713.5 / 1782.9 / 1912.4, 16 |
| course_sections | 101.7 / 428.9 / 754.2, 14 |
| assignment_groups | 1070.5 / 1332.2 / 1411.3, 13 |
| course_users | 946.8 / 1473.3 / 1520.8, 6 |
| gradebook | 888.6 / 2242.7 / 2381.2, 6 |
| modules_page | 1288.3 / 1365.2 / 1372.0, 3 |
| gradebook_submissions | 766.0 / 996.0 / 996.4, 6 |
| dashboard | 486.8 / 569.6 / 581.1, 5 |
| dashboard_cards | 282.4 / 282.4 / 282.4, 1 |
| course_home | 0.0 / 0.0 / 0.0, 0 |
| assignment_page | 1661.1 / 1712.4 / 1722.2, 5 |
| discussion_page | 1888.6 / 2454.0 / 2504.3, 2 |
| modules_api | 1454.8 / 2391.3 / 2395.4, 5 |
| pages_api | 180.9 / 180.9 / 180.9, 1 |
| create_discussion_entry | 1815.4 / 1815.4 / 1815.4, 1 |
| assignments_index | 681.8 / 681.8 / 681.8, 1 |
| grade_submission | 0.0 / 0.0 / 0.0, 0 |
| course_enrollments | 0.0 / 0.0 / 0.0, 0 |
| account_users | 338.4 / 338.4 / 338.4, 1 |
| discussion_topics_api | 0.0 / 0.0 / 0.0, 0 |

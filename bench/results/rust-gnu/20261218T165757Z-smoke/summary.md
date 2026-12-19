# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rust-gnu 20261218T165757Z-smoke

**Verdict: VALID**

Startup: 1.81 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 221 | 38.7 | 77.8 | 798.8 | 1412.3 | 0 | 0.75 | 0.91 | 0.01 | 0.05 | 1 | 359, 359 | 359 | valid |
| vus8-1 | 967 | 47.1 | 57.3 | 785.2 | 1447.3 | 0 | 1.03 | 1.09 | 0.02 | 0.05 | 1 | 377, 377 | 377 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 47.1 [47.1-47.1] | 57.3 [57.3-57.3] | 785.2 [785.2-785.2] | 1447.3 [1447.3-1447.3] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 10.4 / 19.7 / 29.5, 179 |
| graphql_get_assignments | 82.6 / 141.2 / 187.5, 187 |
| conversations_unread | 13.1 / 21.9 / 24.8, 168 |
| content_shares_unread | 13.0 / 22.8 / 25.8, 123 |
| planner_items | 87.9 / 187.3 / 246.1, 58 |
| calendar_events | 613.5 / 825.0 / 871.2, 51 |
| course_sections | 105.1 / 152.5 / 193.2, 31 |
| assignment_groups | 734.8 / 881.0 / 968.5, 32 |
| course_users | 131.8 / 192.1 / 235.6, 18 |
| gradebook | 277.3 / 436.9 / 455.0, 17 |
| modules_page | 563.6 / 1414.8 / 1619.9, 20 |
| gradebook_submissions | 1457.6 / 1774.9 / 1793.9, 18 |
| dashboard | 238.3 / 319.0 / 322.3, 15 |
| dashboard_cards | 99.1 / 117.6 / 120.2, 6 |
| course_home | 677.0 / 809.7 / 827.1, 6 |
| assignment_page | 485.6 / 889.1 / 954.3, 6 |
| discussion_page | 333.1 / 1022.7 / 1029.2, 7 |
| modules_api | 696.6 / 964.3 / 983.0, 6 |
| pages_api | 128.6 / 205.8 / 211.1, 6 |
| create_discussion_entry | 798.1 / 1001.7 / 1018.5, 4 |
| assignments_index | 221.2 / 221.2 / 221.2, 1 |
| grade_submission | 1283.2 / 1399.7 / 1410.0, 3 |
| course_enrollments | 227.6 / 227.6 / 227.6, 1 |
| account_users | 144.8 / 149.9 / 150.4, 3 |
| discussion_topics_api | 354.3 / 354.3 / 354.3, 1 |

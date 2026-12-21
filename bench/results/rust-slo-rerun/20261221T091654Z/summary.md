# Bench results: rust-slo-rerun 20261221T091654Z

**Verdict: VALID**

Startup: 0.13 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus192-warmup (warmup) | 15521 | 502.1 | 162.6 | 1613.6 | 3754.6 | 0 | 10.30 | 8.09 | 0.08 | 0.21 | 1 | 535, 535 | 535 | valid |
| vus192-1 | 61067 | 504.9 | 162.0 | 1610.3 | 3763.8 | 0 | 10.59 | 8.18 | 0.09 | 0.21 | 1 | 557, 557 | 557 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 192 | 1 | 504.9 [504.9-504.9] | 162.0 [162.0-162.0] | 1610.3 [1610.3-1610.3] | 3763.8 [3763.8-3763.8] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 192 users |
|---|---|
| release_notes_unread | 37.8 / 41.1 / 42.6, 11880 |
| graphql_get_assignments | 224.0 / 232.9 / 237.9, 11487 |
| conversations_unread | 45.0 / 48.7 / 50.5, 9750 |
| content_shares_unread | 41.4 / 44.7 / 46.6, 7503 |
| planner_items | 163.6 / 172.8 / 176.4, 3459 |
| calendar_events | 1581.7 / 1611.7 / 1636.6, 3284 |
| course_sections | 311.8 / 322.8 / 330.7, 1853 |
| assignment_groups | 1876.3 / 1963.1 / 2032.2, 1530 |
| course_users | 357.8 / 371.1 / 377.9, 1419 |
| gradebook | 679.9 / 697.5 / 712.6, 1223 |
| modules_page | 818.3 / 840.1 / 857.2, 1244 |
| gradebook_submissions | 3780.0 / 3964.3 / 4018.3, 1131 |
| dashboard | 588.8 / 604.5 / 619.7, 890 |
| dashboard_cards | 243.4 / 254.6 / 260.2, 751 |
| course_home | 1204.4 / 1227.5 / 1245.3, 650 |
| assignment_page | 878.9 / 905.3 / 918.1, 477 |
| discussion_page | 555.0 / 578.7 / 596.6, 456 |
| modules_api | 381.7 / 393.1 / 401.0, 390 |
| pages_api | 397.2 / 408.3 / 415.6, 369 |
| create_discussion_entry | 854.9 / 909.3 / 938.4, 374 |
| assignments_index | 562.0 / 579.6 / 584.1, 298 |
| grade_submission | 1955.0 / 2003.0 / 2045.2, 236 |
| course_enrollments | 341.8 / 353.7 / 357.6, 166 |
| account_users | 292.0 / 301.0 / 306.6, 123 |
| discussion_topics_api | 655.9 / 671.3 / 679.1, 124 |

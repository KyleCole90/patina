# Bench results: rails-slo-rerun 20261221T061804Z

**Verdict: VALID**

Startup: 37.89 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus12-warmup (warmup) | 1930 | 63.8 | 34.2 | 541.3 | 959.8 | 0 | 10.40 | 1.00 | 0.06 | 0.04 | 25 | 1082, 1018 | 22165 | valid |
| vus12-1 | 9952 | 82.7 | 25.9 | 434.3 | 571.2 | 0 | 10.64 | 0.95 | 0.07 | 0.05 | 25 | 1135, 1082 | 23905 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 12 | 1 | 82.7 [82.7-82.7] | 25.9 [25.9-25.9] | 434.3 [434.3-434.3] | 571.2 [571.2-571.2] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 12 users |
|---|---|
| release_notes_unread | 16.0 / 21.6 / 30.9, 1870 |
| graphql_get_assignments | 397.9 / 517.3 / 834.2, 1874 |
| conversations_unread | 15.9 / 21.9 / 32.0, 1619 |
| content_shares_unread | 20.5 / 27.8 / 41.1, 1250 |
| planner_items | 29.1 / 230.0 / 346.3, 559 |
| calendar_events | 327.8 / 401.3 / 703.8, 526 |
| course_sections | 23.3 / 33.1 / 48.5, 321 |
| assignment_groups | 306.4 / 405.6 / 646.7, 274 |
| course_users | 238.3 / 332.3 / 463.3, 231 |
| gradebook | 125.0 / 227.9 / 354.5, 187 |
| modules_page | 132.1 / 388.0 / 556.4, 191 |
| gradebook_submissions | 257.0 / 357.2 / 750.8, 181 |
| dashboard | 99.3 / 154.1 / 306.4, 135 |
| dashboard_cards | 43.6 / 77.2 / 89.6, 129 |
| course_home | 168.6 / 372.5 / 476.1, 114 |
| assignment_page | 197.9 / 321.4 / 855.0, 67 |
| discussion_page | 152.3 / 286.1 / 540.5, 76 |
| modules_api | 120.6 / 207.4 / 317.2, 62 |
| pages_api | 65.5 / 98.5 / 103.7, 63 |
| create_discussion_entry | 114.7 / 167.7 / 216.2, 68 |
| assignments_index | 116.5 / 169.2 / 436.8, 45 |
| grade_submission | 179.8 / 395.9 / 485.1, 35 |
| course_enrollments | 365.8 / 436.0 / 459.1, 27 |
| account_users | 118.6 / 168.9 / 320.1, 23 |
| discussion_topics_api | 130.7 / 172.5 / 187.7, 25 |

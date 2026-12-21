# Bench results: rails-slo-rerun 20261221T055015Z

**Verdict: VALID**

Startup: 37.05 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 1453 | 48.0 | 31.8 | 459.2 | 858.2 | 0 | 6.89 | 0.72 | 0.05 | 0.04 | 25 | 1088, 768 | 20762 | valid |
| vus8-1 | 7509 | 62.5 | 23.5 | 374.2 | 446.3 | 0 | 7.05 | 0.69 | 0.05 | 0.04 | 25 | 1135, 1043 | 22499 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 62.5 [62.5-62.5] | 23.5 [23.5-23.5] | 374.2 [374.2-374.2] | 446.3 [446.3-446.3] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 14.3 / 19.7 / 33.8, 1393 |
| graphql_get_assignments | 343.6 / 420.4 / 749.1, 1425 |
| conversations_unread | 14.0 / 19.1 / 33.3, 1226 |
| content_shares_unread | 18.1 / 24.7 / 38.2, 926 |
| planner_items | 25.6 / 206.4 / 242.9, 438 |
| calendar_events | 288.0 / 348.0 / 430.2, 391 |
| course_sections | 20.2 / 36.1 / 48.8, 244 |
| assignment_groups | 269.6 / 401.0 / 635.0, 215 |
| course_users | 204.9 / 292.2 / 451.7, 163 |
| gradebook | 109.4 / 193.1 / 308.5, 143 |
| modules_page | 119.9 / 370.1 / 684.3, 147 |
| gradebook_submissions | 228.6 / 335.1 / 555.8, 138 |
| dashboard | 86.2 / 122.2 / 256.3, 114 |
| dashboard_cards | 37.4 / 75.3 / 116.5, 94 |
| course_home | 159.1 / 345.7 / 451.8, 84 |
| assignment_page | 173.5 / 326.4 / 561.9, 53 |
| discussion_page | 132.7 / 197.1 / 414.8, 51 |
| modules_api | 103.2 / 172.8 / 248.2, 53 |
| pages_api | 57.8 / 81.9 / 103.2, 53 |
| create_discussion_entry | 102.6 / 174.5 / 262.9, 49 |
| assignments_index | 97.4 / 129.3 / 668.0, 31 |
| grade_submission | 156.5 / 250.1 / 295.0, 29 |
| course_enrollments | 326.6 / 402.2 / 425.2, 19 |
| account_users | 96.0 / 103.6 / 105.8, 11 |
| discussion_topics_api | 123.9 / 156.0 / 164.4, 19 |

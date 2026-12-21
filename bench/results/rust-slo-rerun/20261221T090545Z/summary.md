# Bench results: rust-slo-rerun 20261221T090545Z

**Verdict: VALID**

Startup: 0.12 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus24-warmup (warmup) | 14531 | 480.1 | 23.2 | 215.7 | 501.5 | 0 | 8.32 | 7.29 | 0.05 | 0.18 | 1 | 368, 368 | 368 | valid |
| vus24-1 | 58469 | 486.7 | 23.8 | 216.3 | 503.2 | 0 | 8.49 | 7.45 | 0.05 | 0.18 | 1 | 380, 380 | 380 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 24 | 1 | 486.7 [486.7-486.7] | 23.8 [23.8-23.8] | 216.3 [216.3-216.3] | 503.2 [503.2-503.2] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 24 users |
|---|---|
| release_notes_unread | 3.4 / 4.7 / 5.4, 11119 |
| graphql_get_assignments | 27.4 / 30.8 / 32.4, 10921 |
| conversations_unread | 4.2 / 5.8 / 6.5, 9379 |
| content_shares_unread | 3.7 / 5.1 / 5.9, 7171 |
| planner_items | 24.2 / 27.3 / 28.6, 3310 |
| calendar_events | 206.1 / 214.7 / 218.1, 3143 |
| course_sections | 30.3 / 34.3 / 36.1, 1817 |
| assignment_groups | 243.2 / 256.6 / 264.7, 1521 |
| course_users | 41.8 / 45.9 / 47.8, 1358 |
| gradebook | 72.8 / 78.8 / 81.2, 1195 |
| modules_page | 110.2 / 118.0 / 122.4, 1143 |
| gradebook_submissions | 505.0 / 530.5 / 538.9, 1097 |
| dashboard | 74.8 / 80.6 / 82.9, 949 |
| dashboard_cards | 36.6 / 40.4 / 42.1, 694 |
| course_home | 163.8 / 173.1 / 178.0, 693 |
| assignment_page | 105.0 / 111.5 / 114.3, 433 |
| discussion_page | 65.5 / 74.5 / 82.4, 429 |
| modules_api | 47.3 / 51.7 / 55.1, 410 |
| pages_api | 44.0 / 48.1 / 50.5, 392 |
| create_discussion_entry | 142.2 / 159.2 / 171.3, 358 |
| assignments_index | 64.7 / 69.3 / 73.1, 303 |
| grade_submission | 312.2 / 332.0 / 341.1, 229 |
| course_enrollments | 37.3 / 41.1 / 41.5, 142 |
| account_users | 59.0 / 63.7 / 65.4, 126 |
| discussion_topics_api | 91.8 / 98.2 / 99.8, 137 |

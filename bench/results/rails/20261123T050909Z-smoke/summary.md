# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rails 20261123T050909Z-smoke

**Verdict: VALID**

Startup: 43.60 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus8-warmup (warmup) | 229 | 42.2 | 70.7 | 729.2 | 1107.2 | 0 | 6.06 | 0.73 | 0.04 | 0.03 | 25 | 1027, 772 | 19578 | valid |
| vus8-1 | 1044 | 51.3 | 45.7 | 544.6 | 853.3 | 0 | 6.64 | 0.68 | 0.06 | 0.03 | 25 | 1073, 880 | 21321 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 8 | 1 | 51.3 [51.3-51.3] | 45.7 [45.7-45.7] | 544.6 [544.6-544.6] | 853.3 [853.3-853.3] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 8 users |
|---|---|
| release_notes_unread | 19.7 / 42.2 / 134.3, 195 |
| graphql_course_work | 134.1 / 347.2 / 500.0, 201 |
| conversations_unread | 20.0 / 39.0 / 150.4, 180 |
| content_shares_unread | 25.0 / 57.0 / 98.1, 131 |
| planner_items | 227.5 / 495.7 / 892.7, 62 |
| calendar_events | 431.2 / 740.0 / 835.0, 55 |
| course_sections | 39.7 / 100.0 / 319.1, 36 |
| assignment_groups | 479.7 / 619.7 / 728.1, 32 |
| course_users | 380.6 / 650.4 / 685.9, 20 |
| gradebook | 255.8 / 619.7 / 1100.4, 19 |
| modules_page | 486.1 / 821.3 / 878.3, 24 |
| gradebook_submissions | 421.1 / 866.9 / 1143.1, 18 |
| dashboard | 148.1 / 314.1 / 320.9, 18 |
| dashboard_cards | 88.4 / 182.4 / 204.7, 6 |
| course_home | 481.0 / 1432.2 / 1558.0, 8 |
| assignment_page | 597.1 / 779.6 / 782.4, 6 |
| discussion_page | 514.4 / 1010.8 / 1115.1, 7 |
| modules_api | 186.5 / 312.9 / 320.9, 6 |
| pages_api | 128.4 / 262.9 / 273.3, 7 |
| create_discussion_entry | 284.2 / 397.2 / 405.1, 4 |
| assignments_index | 913.3 / 913.3 / 913.3, 1 |
| grade_submission | 331.6 / 349.3 / 350.9, 3 |
| course_enrollments | 498.0 / 498.0 / 498.0, 1 |
| account_users | 183.0 / 284.9 / 294.0, 3 |
| discussion_topics_api | 263.6 / 263.6 / 263.6, 1 |

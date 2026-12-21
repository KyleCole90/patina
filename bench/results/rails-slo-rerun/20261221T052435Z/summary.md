# Bench results: rails-slo-rerun 20261221T052435Z

**Verdict: VALID**

Startup: 37.67 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus4-warmup (warmup) | 868 | 28.8 | 35.4 | 425.2 | 756.4 | 0 | 3.42 | 0.37 | 0.02 | 0.03 | 25 | 1062, 767 | 19825 | valid |
| vus4-1 | 4621 | 38.5 | 20.5 | 298.3 | 413.0 | 0 | 3.50 | 0.35 | 0.02 | 0.03 | 25 | 1143, 769 | 21312 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 4 | 1 | 38.5 [38.5-38.5] | 20.5 [20.5-20.5] | 298.3 [298.3-298.3] | 413.0 [413.0-413.0] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 4 users |
|---|---|
| release_notes_unread | 11.0 / 17.2 / 32.2, 800 |
| graphql_get_assignments | 255.2 / 384.0 / 637.2, 860 |
| conversations_unread | 10.7 / 16.1 / 32.0, 760 |
| content_shares_unread | 14.3 / 21.4 / 35.1, 580 |
| planner_items | 20.4 / 188.7 / 371.0, 277 |
| calendar_events | 209.8 / 314.2 / 480.8, 270 |
| course_sections | 15.6 / 33.0 / 42.8, 141 |
| assignment_groups | 200.5 / 323.8 / 388.7, 135 |
| course_users | 158.5 / 253.7 / 440.5, 116 |
| gradebook | 106.4 / 205.5 / 545.0, 95 |
| modules_page | 146.5 / 326.0 / 405.8, 92 |
| gradebook_submissions | 176.3 / 300.6 / 385.3, 79 |
| dashboard | 69.8 / 149.2 / 226.1, 72 |
| dashboard_cards | 30.2 / 61.0 / 73.9, 65 |
| course_home | 148.6 / 271.5 / 349.4, 51 |
| assignment_page | 157.4 / 498.7 / 597.5, 27 |
| discussion_page | 124.6 / 217.6 / 326.2, 30 |
| modules_api | 95.0 / 197.6 / 287.7, 39 |
| pages_api | 46.9 / 68.8 / 108.7, 35 |
| create_discussion_entry | 83.7 / 143.2 / 155.6, 26 |
| assignments_index | 98.0 / 154.1 / 180.8, 17 |
| grade_submission | 123.3 / 343.2 / 474.0, 17 |
| course_enrollments | 228.4 / 312.5 / 316.3, 17 |
| account_users | 83.2 / 91.1 / 91.8, 3 |
| discussion_topics_api | 92.9 / 131.4 / 155.7, 17 |

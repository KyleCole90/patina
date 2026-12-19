# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: ab-gnu 20261218T232219Z-smoke

**Verdict: VALID**

Startup: 0.12 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 2499 | 476.4 | 30.0 | 293.5 | 672.5 | 0 | 7.38 | 6.43 | 0.05 | 0.19 | 1 | 371, 371 | 371 | valid |
| vus32-1 | 9800 | 484.3 | 30.0 | 292.2 | 676.5 | 0 | 8.27 | 6.77 | 0.05 | 0.19 | 1 | 389, 389 | 389 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 484.3 [484.3-484.3] | 30.0 [30.0-30.0] | 292.2 [292.2-292.2] | 676.5 [676.5-676.5] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users |
|---|---|
| release_notes_unread | 5.3 / 6.9 / 7.6, 1883 |
| graphql_get_assignments | 38.1 / 42.2 / 44.2, 1800 |
| conversations_unread | 6.5 / 8.1 / 9.0, 1603 |
| content_shares_unread | 5.9 / 7.6 / 8.6, 1214 |
| planner_items | 30.9 / 34.6 / 36.4, 584 |
| calendar_events | 280.3 / 292.3 / 300.8, 496 |
| course_sections | 46.0 / 50.3 / 52.1, 300 |
| assignment_groups | 331.6 / 350.4 / 360.4, 264 |
| course_users | 58.5 / 63.5 / 69.2, 228 |
| gradebook | 105.6 / 115.2 / 121.9, 196 |
| modules_page | 149.0 / 206.6 / 215.0, 201 |
| gradebook_submissions | 681.6 / 719.9 / 731.1, 172 |
| dashboard | 102.4 / 110.1 / 114.1, 152 |
| dashboard_cards | 47.3 / 52.2 / 53.6, 131 |
| course_home | 220.0 / 233.2 / 239.5, 107 |
| assignment_page | 148.1 / 178.6 / 185.4, 68 |
| discussion_page | 99.4 / 114.6 / 117.3, 76 |
| modules_api | 65.7 / 119.6 / 123.2, 65 |
| pages_api | 61.8 / 66.7 / 71.6, 57 |
| create_discussion_entry | 176.5 / 193.0 / 198.2, 62 |
| assignments_index | 90.7 / 101.1 / 102.6, 42 |
| grade_submission | 397.4 / 415.7 / 429.7, 32 |
| course_enrollments | 52.8 / 59.0 / 59.2, 24 |
| account_users | 72.0 / 78.0 / 79.1, 29 |
| discussion_topics_api | 120.6 / 123.7 / 125.0, 14 |

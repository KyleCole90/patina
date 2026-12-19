# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: cause-gnu 20261219T002539Z-smoke

**Verdict: VALID**

Startup: 0.11 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus1-warmup (warmup) | 247 | 49.4 | 7.9 | 79.3 | 176.6 | 0 | 0.45 | 0.36 | 0.00 | 0.04 | 1 | 244, 244 | 244 | valid |
| vus1-1 | 1118 | 55.9 | 7.0 | 77.3 | 176.8 | 0 | 0.50 | 0.40 | 0.00 | 0.04 | 1 | 244, 244 | 244 | valid |
| vus4-warmup (warmup) | 777 | 152.9 | 11.3 | 109.6 | 240.9 | 0 | 1.50 | 1.40 | 0.01 | 0.09 | 1 | 266, 266 | 266 | valid |
| vus4-1 | 2964 | 147.2 | 11.5 | 115.0 | 246.8 | 0 | 1.71 | 1.45 | 0.01 | 0.09 | 1 | 268, 268 | 268 | valid |
| vus32-warmup (warmup) | 2751 | 522.3 | 29.4 | 270.3 | 608.0 | 0 | 7.67 | 7.65 | 0.05 | 0.21 | 1 | 382, 382 | 382 | valid |
| vus32-1 | 10178 | 501.4 | 29.9 | 272.3 | 628.7 | 0 | 8.96 | 7.82 | 0.06 | 0.19 | 1 | 398, 398 | 398 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 1 | 1 | 55.9 [55.9-55.9] | 7.0 [7.0-7.0] | 77.3 [77.3-77.3] | 176.8 [176.8-176.8] |
| 4 | 1 | 147.2 [147.2-147.2] | 11.5 [11.5-11.5] | 115.0 [115.0-115.0] | 246.8 [246.8-246.8] |
| 32 | 1 | 501.4 [501.4-501.4] | 29.9 [29.9-29.9] | 272.3 [272.3-272.3] | 628.7 [628.7-628.7] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 1 users | 4 users | 32 users |
|---|---|---|---|
| release_notes_unread | 0.8 / 1.4 / 1.7, 182 | 1.3 / 2.8 / 3.7, 585 | 4.5 / 6.1 / 7.1, 1971 |
| graphql_get_assignments | 8.9 / 10.9 / 11.4, 197 | 14.1 / 18.5 / 20.5, 527 | 35.3 / 39.7 / 41.7, 1808 |
| conversations_unread | 1.0 / 1.7 / 2.0, 193 | 1.7 / 3.4 / 4.3, 438 | 5.7 / 7.5 / 8.4, 1614 |
| content_shares_unread | 0.9 / 1.7 / 2.1, 156 | 1.5 / 3.3 / 3.9, 346 | 5.0 / 6.7 / 7.7, 1281 |
| planner_items | 8.5 / 9.6 / 10.5, 63 | 13.2 / 18.0 / 19.3, 188 | 30.9 / 34.9 / 36.6, 557 |
| calendar_events | 67.2 / 74.7 / 77.4, 60 | 101.8 / 113.5 / 116.5, 172 | 261.5 / 272.5 / 275.8, 568 |
| course_sections | 7.2 / 9.3 / 9.6, 39 | 13.7 / 18.5 / 21.3, 102 | 40.0 / 44.9 / 46.7, 363 |
| assignment_groups | 80.2 / 86.8 / 99.2, 39 | 118.1 / 131.3 / 134.7, 90 | 308.0 / 325.6 / 337.6, 228 |
| course_users | 11.6 / 15.8 / 16.2, 28 | 20.1 / 26.2 / 30.9, 77 | 54.0 / 59.1 / 61.0, 227 |
| gradebook | 25.2 / 32.8 / 40.4, 26 | 33.3 / 46.0 / 50.3, 57 | 97.0 / 103.4 / 105.6, 219 |
| modules_page | 62.6 / 71.4 / 71.8, 14 | 67.5 / 102.6 / 106.5, 57 | 140.4 / 152.0 / 196.8, 215 |
| gradebook_submissions | 176.6 / 190.3 / 200.3, 24 | 246.0 / 259.7 / 273.6, 69 | 628.7 / 661.7 / 670.0, 204 |
| dashboard | 24.5 / 26.2 / 26.6, 12 | 38.6 / 45.1 / 48.0, 40 | 95.6 / 102.5 / 104.5, 138 |
| dashboard_cards | 15.3 / 16.6 / 16.9, 12 | 20.1 / 24.8 / 26.4, 39 | 44.5 / 50.8 / 52.2, 122 |
| course_home | 57.5 / 62.0 / 66.7, 17 | 86.9 / 100.2 / 108.4, 28 | 208.3 / 221.6 / 227.7, 113 |
| assignment_page | 37.6 / 47.9 / 48.6, 8 | 55.8 / 72.5 / 79.3, 29 | 137.7 / 148.0 / 166.9, 89 |
| discussion_page | 27.1 / 31.3 / 31.5, 8 | 40.6 / 52.1 / 54.1, 24 | 90.6 / 104.3 / 106.1, 79 |
| modules_api | 37.2 / 46.5 / 47.2, 10 | 25.9 / 51.6 / 55.1, 19 | 60.5 / 67.3 / 82.1, 67 |
| pages_api | 11.8 / 14.8 / 15.5, 12 | 21.0 / 29.5 / 30.4, 20 | 57.3 / 63.0 / 64.5, 69 |
| create_discussion_entry | 51.5 / 61.7 / 64.4, 9 | 77.9 / 92.3 / 103.4, 21 | 181.8 / 201.4 / 209.4, 70 |
| assignments_index | 24.4 / 24.4 / 24.4, 1 | 29.2 / 37.0 / 37.6, 11 | 85.4 / 92.2 / 94.7, 47 |
| grade_submission | 110.5 / 112.9 / 113.1, 2 | 168.4 / 186.3 / 189.3, 12 | 398.2 / 420.4 / 422.9, 46 |
| course_enrollments | 9.5 / 12.7 / 13.1, 4 | 19.1 / 20.0 / 20.1, 6 | 47.6 / 51.0 / 52.6, 25 |
| account_users | 0.0 / 0.0 / 0.0, 0 | 34.9 / 36.9 / 37.2, 4 | 68.8 / 74.6 / 74.9, 22 |
| discussion_topics_api | 35.1 / 35.8 / 35.9, 2 | 43.5 / 43.7 / 43.8, 3 | 116.5 / 120.9 / 121.6, 36 |

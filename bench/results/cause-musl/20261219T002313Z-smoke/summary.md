# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: cause-musl 20261219T002313Z-smoke

**Verdict: VALID**

Startup: 0.14 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus1-warmup (warmup) | 213 | 42.0 | 8.1 | 106.4 | 259.9 | 0 | 0.50 | 0.32 | 0.00 | 0.03 | 1 | 199, 199 | 199 | valid |
| vus1-1 | 917 | 45.7 | 7.2 | 99.3 | 246.2 | 0 | 0.55 | 0.33 | 0.00 | 0.03 | 1 | 199, 199 | 198 | valid |
| vus4-warmup (warmup) | 532 | 102.4 | 12.3 | 192.9 | 462.6 | 0 | 1.87 | 0.93 | 0.01 | 0.07 | 1 | 219, 219 | 217 | valid |
| vus4-1 | 1917 | 95.7 | 13.1 | 202.4 | 514.3 | 0 | 2.08 | 0.97 | 0.01 | 0.06 | 1 | 220, 220 | 216 | valid |
| vus32-warmup (warmup) | 298 | 35.6 | 97.2 | 6426.2 | 7155.7 | 0 | 18.79 | 0.68 | 0.00 | 0.01 | 1 | 323, 323 | 306 | valid |
| vus32-1 | 742 | 30.8 | 103.5 | 6256.8 | 18871.1 | 0 | 20.49 | 0.48 | 0.00 | 0.01 | 1 | 328, 328 | 301 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 1 | 1 | 45.7 [45.7-45.7] | 7.2 [7.2-7.2] | 99.3 [99.3-99.3] | 246.2 [246.2-246.2] |
| 4 | 1 | 95.7 [95.7-95.7] | 13.1 [13.1-13.1] | 202.4 [202.4-202.4] | 514.3 [514.3-514.3] |
| 32 | 1 | 30.8 [30.8-30.8] | 103.5 [103.5-103.5] | 6256.8 [6256.8-6256.8] | 18871.1 [18871.1-18871.1] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 1 users | 4 users | 32 users |
|---|---|---|---|
| release_notes_unread | 1.0 / 1.9 / 3.4, 153 | 1.6 / 3.7 / 5.6, 385 | 19.9 / 196.2 / 262.6, 149 |
| graphql_get_assignments | 9.8 / 12.5 / 17.8, 158 | 17.2 / 28.4 / 35.7, 352 | 215.6 / 669.8 / 939.2, 117 |
| conversations_unread | 1.1 / 2.0 / 2.4, 166 | 1.9 / 4.7 / 6.3, 287 | 21.2 / 120.5 / 197.5, 129 |
| content_shares_unread | 1.1 / 2.1 / 2.3, 126 | 1.8 / 3.8 / 4.6, 217 | 15.7 / 153.8 / 297.7, 93 |
| planner_items | 8.9 / 10.1 / 16.8, 51 | 15.5 / 25.4 / 33.2, 116 | 162.0 / 372.9 / 739.1, 40 |
| calendar_events | 85.2 / 92.7 / 93.6, 46 | 172.7 / 242.7 / 284.7, 105 | 5987.2 / 6868.8 / 7026.0, 28 |
| course_sections | 7.6 / 11.6 / 13.0, 30 | 15.3 / 25.4 / 29.1, 68 | 206.6 / 915.8 / 1024.8, 40 |
| assignment_groups | 105.2 / 122.7 / 136.3, 34 | 204.4 / 307.8 / 353.1, 54 | 7894.8 / 8791.5 / 9052.8, 14 |
| course_users | 14.2 / 26.9 / 31.0, 22 | 25.2 / 38.5 / 43.2, 53 | 354.1 / 622.0 / 653.9, 11 |
| gradebook | 28.8 / 37.7 / 39.0, 23 | 40.1 / 52.6 / 65.3, 37 | 405.3 / 1011.4 / 1415.1, 21 |
| modules_page | 70.4 / 73.9 / 73.9, 9 | 87.0 / 126.6 / 155.1, 45 | 732.1 / 2489.0 / 2880.8, 14 |
| gradebook_submissions | 246.7 / 277.4 / 299.3, 18 | 514.4 / 774.0 / 803.0, 39 | 18695.9 / 22272.1 / 22638.7, 16 |
| dashboard | 25.2 / 28.5 / 28.8, 12 | 47.5 / 62.8 / 70.0, 25 | 221.8 / 1365.0 / 1702.1, 9 |
| dashboard_cards | 15.8 / 16.3 / 16.4, 9 | 23.1 / 30.9 / 34.2, 19 | 125.5 / 238.3 / 242.0, 8 |
| course_home | 60.0 / 81.5 / 83.8, 15 | 110.9 / 146.7 / 152.9, 21 | 627.1 / 2740.9 / 3099.7, 7 |
| assignment_page | 43.3 / 58.1 / 59.8, 6 | 72.6 / 106.5 / 118.6, 21 | 709.3 / 1240.5 / 1415.5, 10 |
| discussion_page | 27.7 / 40.6 / 41.4, 5 | 53.5 / 66.7 / 70.4, 16 | 1067.2 / 1264.9 / 1275.8, 4 |
| modules_api | 46.8 / 53.0 / 53.9, 9 | 26.9 / 75.3 / 77.5, 12 | 120.7 / 216.1 / 229.2, 4 |
| pages_api | 12.7 / 23.7 / 27.0, 9 | 26.1 / 43.7 / 44.1, 10 | 259.8 / 494.6 / 550.8, 7 |
| create_discussion_entry | 56.0 / 84.4 / 84.6, 9 | 92.9 / 128.4 / 142.2, 10 | 953.1 / 2344.1 / 2632.0, 6 |
| assignments_index | 27.8 / 27.8 / 27.8, 1 | 34.0 / 50.4 / 54.1, 11 | 359.6 / 505.6 / 518.6, 2 |
| grade_submission | 126.2 / 127.2 / 127.3, 2 | 204.8 / 231.1 / 231.4, 8 | 1928.9 / 3838.2 / 3839.5, 7 |
| course_enrollments | 9.2 / 9.7 / 9.8, 2 | 24.6 / 24.9 / 25.0, 3 | 321.6 / 486.3 / 501.0, 2 |
| account_users | 0.0 / 0.0 / 0.0, 0 | 36.0 / 37.3 / 37.4, 2 | 1219.4 / 1227.2 / 1227.9, 3 |
| discussion_topics_api | 39.4 / 42.2 / 42.5, 2 | 57.9 / 57.9 / 57.9, 1 | 2102.7 / 2102.7 / 2102.7, 1 |

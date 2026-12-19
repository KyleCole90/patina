# Bench results: pool-48 20261218T235055Z

**Verdict: VALID**

Startup: 0.15 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 5104 | 502.6 | 30.0 | 275.1 | 625.1 | 0 | 8.47 | 7.79 | 0.05 | 0.20 | 1 | 377, 377 | 377 | valid |
| vus32-1 | 30921 | 512.8 | 30.2 | 273.1 | 630.9 | 0 | 9.04 | 8.05 | 0.06 | 0.20 | 1 | 391, 391 | 391 | valid |
| vus128-warmup (warmup) | 5400 | 507.9 | 108.0 | 1064.3 | 2425.0 | 0 | 9.72 | 7.87 | 0.08 | 0.22 | 1 | 464, 464 | 464 | valid |
| vus128-1 | 30751 | 507.4 | 109.0 | 1065.7 | 2480.0 | 0 | 10.33 | 8.26 | 0.08 | 0.21 | 1 | 493, 493 | 493 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 512.8 [512.8-512.8] | 30.2 [30.2-30.2] | 273.1 [273.1-273.1] | 630.9 [630.9-630.9] |
| 128 | 1 | 507.4 [507.4-507.4] | 109.0 [109.0-109.0] | 1065.7 [1065.7-1065.7] | 2480.0 [2480.0-2480.0] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 4.5 / 6.1 / 6.9, 5907 | 23.9 / 26.7 / 28.0, 5835 |
| graphql_get_assignments | 35.3 / 39.5 / 41.7, 5778 | 146.1 / 153.3 / 156.4, 5840 |
| conversations_unread | 5.7 / 7.5 / 8.5, 4919 | 28.7 / 31.6 / 33.2, 4865 |
| content_shares_unread | 5.0 / 6.8 / 7.5, 3879 | 26.3 / 29.2 / 30.3, 3800 |
| planner_items | 31.0 / 34.9 / 37.0, 1730 | 109.2 / 116.5 / 120.1, 1755 |
| calendar_events | 262.1 / 273.0 / 278.0, 1656 | 1039.9 / 1061.2 / 1076.3, 1609 |
| course_sections | 40.3 / 44.9 / 46.6, 953 | 198.8 / 207.7 / 212.4, 907 |
| assignment_groups | 309.1 / 327.5 / 335.5, 795 | 1231.0 / 1282.6 / 1318.2, 807 |
| course_users | 54.5 / 59.6 / 63.1, 710 | 232.2 / 242.3 / 247.2, 700 |
| gradebook | 96.7 / 105.4 / 107.8, 619 | 439.3 / 453.2 / 458.5, 658 |
| modules_page | 140.7 / 152.2 / 194.4, 614 | 540.4 / 555.8 / 565.6, 626 |
| gradebook_submissions | 635.2 / 665.3 / 677.1, 558 | 2489.6 / 2605.9 / 2649.2, 573 |
| dashboard | 95.6 / 102.7 / 104.3, 495 | 384.7 / 396.2 / 401.4, 409 |
| dashboard_cards | 44.3 / 49.6 / 52.0, 395 | 160.9 / 170.2 / 173.4, 401 |
| course_home | 210.0 / 221.7 / 225.8, 363 | 799.6 / 819.9 / 832.1, 355 |
| assignment_page | 137.6 / 148.2 / 164.1, 223 | 573.2 / 592.9 / 597.5, 294 |
| discussion_page | 88.2 / 102.6 / 107.7, 226 | 361.2 / 377.0 / 386.5, 221 |
| modules_api | 61.3 / 67.8 / 122.0, 225 | 249.6 / 259.7 / 266.5, 217 |
| pages_api | 57.4 / 63.2 / 64.2, 184 | 257.6 / 267.3 / 271.2, 196 |
| create_discussion_entry | 182.0 / 199.3 / 206.6, 199 | 578.7 / 620.9 / 637.3, 202 |
| assignments_index | 84.8 / 90.9 / 93.1, 156 | 364.6 / 376.9 / 380.4, 140 |
| grade_submission | 398.5 / 420.1 / 426.5, 116 | 1317.4 / 1354.8 / 1361.6, 132 |
| course_enrollments | 48.5 / 53.6 / 55.5, 73 | 221.2 / 231.6 / 232.7, 65 |
| account_users | 69.3 / 74.4 / 75.3, 73 | 199.6 / 209.7 / 211.4, 87 |
| discussion_topics_api | 117.1 / 122.9 / 128.2, 75 | 434.0 / 446.3 / 451.0, 57 |

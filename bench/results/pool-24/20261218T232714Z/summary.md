# Bench results: pool-24 20261218T232714Z

**Verdict: VALID**

Startup: 0.15 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 4829 | 469.3 | 29.9 | 292.8 | 679.1 | 0 | 7.89 | 6.62 | 0.05 | 0.18 | 1 | 379, 379 | 379 | valid |
| vus32-1 | 27987 | 464.7 | 31.2 | 311.2 | 692.1 | 0 | 8.27 | 6.75 | 0.05 | 0.18 | 1 | 394, 394 | 394 | valid |
| vus128-warmup (warmup) | 4731 | 440.7 | 120.5 | 1241.7 | 2784.0 | 0 | 7.92 | 6.20 | 0.05 | 0.20 | 1 | 464, 464 | 463 | valid |
| vus128-1 | 25866 | 425.2 | 122.0 | 1377.7 | 2836.5 | 0 | 8.19 | 6.35 | 0.05 | 0.18 | 1 | 493, 493 | 493 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 464.7 [464.7-464.7] | 31.2 [31.2-31.2] | 311.2 [311.2-311.2] | 692.1 [692.1-692.1] |
| 128 | 1 | 425.2 [425.2-425.2] | 122.0 [122.0-122.0] | 1377.7 [1377.7-1377.7] | 2836.5 [2836.5-2836.5] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 5.4 / 7.2 / 8.4, 5345 | 29.1 / 36.1 / 38.5, 4958 |
| graphql_get_assignments | 38.8 / 44.7 / 55.6, 5234 | 170.2 / 206.5 / 216.0, 4869 |
| conversations_unread | 6.7 / 8.6 / 10.2, 4457 | 34.5 / 42.6 / 45.7, 4127 |
| content_shares_unread | 6.0 / 8.0 / 9.7, 3509 | 31.7 / 39.2 / 41.8, 3180 |
| planner_items | 31.5 / 36.8 / 47.6, 1563 | 123.6 / 150.5 / 157.6, 1486 |
| calendar_events | 284.1 / 306.9 / 386.2, 1486 | 1189.1 / 1430.2 / 1482.3, 1350 |
| course_sections | 46.8 / 53.5 / 68.1, 873 | 236.0 / 287.4 / 302.9, 779 |
| assignment_groups | 335.8 / 366.6 / 526.8, 725 | 1409.5 / 1702.6 / 1772.3, 680 |
| course_users | 59.6 / 66.8 / 82.7, 632 | 270.1 / 329.4 / 343.8, 576 |
| gradebook | 107.4 / 118.4 / 157.1, 561 | 510.8 / 618.6 / 635.5, 534 |
| modules_page | 148.8 / 191.7 / 212.6, 563 | 618.9 / 747.8 / 781.6, 515 |
| gradebook_submissions | 694.8 / 749.2 / 1045.3, 507 | 2853.1 / 3429.3 / 3498.9, 482 |
| dashboard | 104.0 / 116.3 / 177.6, 448 | 443.5 / 543.6 / 570.8, 333 |
| dashboard_cards | 48.1 / 54.9 / 61.7, 351 | 186.6 / 224.7 / 232.5, 325 |
| course_home | 222.5 / 241.8 / 389.9, 326 | 910.6 / 1098.8 / 1156.8, 300 |
| assignment_page | 148.0 / 171.3 / 203.9, 201 | 660.9 / 809.4 / 852.1, 258 |
| discussion_page | 95.7 / 110.7 / 118.5, 205 | 418.2 / 509.6 / 540.6, 191 |
| modules_api | 66.2 / 86.7 / 124.5, 203 | 286.6 / 354.6 / 363.6, 182 |
| pages_api | 64.1 / 71.6 / 92.0, 172 | 301.8 / 360.4 / 378.1, 164 |
| create_discussion_entry | 177.4 / 205.8 / 250.0, 176 | 653.4 / 777.7 / 814.9, 174 |
| assignments_index | 92.4 / 100.5 / 106.1, 146 | 424.5 / 517.6 / 531.7, 120 |
| grade_submission | 397.8 / 454.1 / 539.9, 106 | 1458.1 / 1733.4 / 1810.4, 112 |
| course_enrollments | 54.4 / 59.3 / 64.0, 68 | 260.9 / 312.7 / 320.5, 55 |
| account_users | 72.1 / 78.4 / 81.3, 64 | 223.7 / 262.3 / 270.3, 69 |
| discussion_topics_api | 122.9 / 131.2 / 272.4, 66 | 497.1 / 605.3 / 610.1, 47 |

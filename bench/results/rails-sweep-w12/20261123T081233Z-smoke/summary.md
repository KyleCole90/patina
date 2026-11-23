# SMOKE TEST: NOT A MEASUREMENT

These numbers only show the harness works: short runs, no quiet-host guarantee. Do not compare or quote them.

# Bench results: rails-sweep-w12 20261123T081233Z-smoke

**Verdict: VALID**

Startup: 24.53 s from container start to the first good `release_notes_unread` response.
Probe: PASS (75 requests) (probe-check.txt). Host: see machine.txt, quiet-check.txt, postgres-settings.tsv.

## Runs

| run | requests | req/s | p50 ms | p95 ms | p99 ms | unexpected | server cores | pg cores | redis cores | k6 cores | server procs | peak RSS/proc MB (max, median) | total RSS MB | status |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| vus32-warmup (warmup) | 304 | 51.6 | 415.6 | 1559.7 | 2099.7 | 0 | 8.76 | 1.01 | 0.05 | 0.02 | 13 | 1053, 881 | 10884 | valid |
| vus32-1 | 1981 | 97.3 | 265.0 | 826.2 | 1095.0 | 0 | 10.23 | 0.97 | 0.08 | 0.04 | 13 | 1072, 1051 | 12649 | valid |
| vus128-warmup (warmup) | 753 | 108.8 | 913.8 | 1712.4 | 1995.8 | 0 | 8.39 | 0.84 | 0.08 | 0.04 | 13 | 1083, 1064 | 12751 | valid |
| vus128-1 | 2700 | 127.2 | 929.5 | 1679.8 | 2021.4 | 0 | 10.14 | 0.97 | 0.09 | 0.05 | 13 | 1097, 1079 | 12953 | valid |

k6 has 4 cores (8 threads). A k6 cores value near 8 means the load generator, not the server, set the pace.

## Per level (median of measured runs, range in brackets)

| users | runs | req/s | p50 ms | p95 ms | p99 ms |
|---:|---:|---|---|---|---|
| 32 | 1 | 97.3 [97.3-97.3] | 265.0 [265.0-265.0] | 826.2 [826.2-826.2] | 1095.0 [1095.0-1095.0] |
| 128 | 1 | 127.2 [127.2-127.2] | 929.5 [929.5-929.5] | 1679.8 [1679.8-1679.8] | 2021.4 [2021.4-2021.4] |

## Per endpoint (median across measured runs per level: p50 / p95 / p99 ms, requests)

| endpoint | 32 users | 128 users |
|---|---|---|
| release_notes_unread | 162.8 / 635.3 / 850.8, 352 | 857.3 / 1587.4 / 1921.8, 501 |
| graphql_course_work | 261.9 / 861.3 / 1119.9, 355 | 948.2 / 1673.8 / 2055.1, 517 |
| conversations_unread | 147.6 / 584.1 / 870.8, 319 | 856.2 / 1624.3 / 1946.7, 448 |
| content_shares_unread | 164.9 / 594.7 / 867.0, 272 | 874.9 / 1575.6 / 1871.1, 315 |
| planner_items | 312.5 / 781.9 / 1096.4, 129 | 976.3 / 1651.3 / 1918.8, 159 |
| calendar_events | 526.3 / 1072.3 / 1173.4, 106 | 1203.9 / 1996.3 / 2377.1, 144 |
| course_sections | 205.7 / 628.1 / 966.5, 68 | 829.7 / 1474.6 / 1805.0, 81 |
| assignment_groups | 576.6 / 898.0 / 1191.2, 54 | 1185.3 / 1888.1 / 2082.9, 74 |
| course_users | 392.3 / 809.2 / 1553.8, 52 | 993.8 / 1696.3 / 2034.7, 60 |
| gradebook | 375.6 / 819.0 / 946.9, 48 | 925.9 / 1940.6 / 2333.7, 57 |
| modules_page | 437.2 / 881.3 / 937.4, 44 | 864.8 / 1579.8 / 1734.7, 54 |
| gradebook_submissions | 578.7 / 1041.5 / 1319.4, 27 | 1285.4 / 1750.9 / 1886.7, 45 |
| dashboard | 300.5 / 733.1 / 861.7, 24 | 957.7 / 1749.8 / 1794.6, 34 |
| dashboard_cards | 209.5 / 523.1 / 736.1, 22 | 854.2 / 1474.5 / 1656.2, 31 |
| course_home | 595.5 / 1046.5 / 1105.6, 26 | 971.6 / 1658.6 / 1867.9, 36 |
| assignment_page | 667.2 / 1087.3 / 1120.6, 13 | 1037.2 / 1929.4 / 2613.5, 28 |
| discussion_page | 379.7 / 931.9 / 1004.8, 22 | 958.0 / 1708.9 / 2693.6, 21 |
| modules_api | 256.6 / 808.0 / 968.6, 11 | 880.0 / 1448.6 / 1806.5, 22 |
| pages_api | 268.3 / 734.7 / 794.4, 11 | 818.6 / 1527.7 / 1615.5, 11 |
| create_discussion_entry | 344.2 / 449.7 / 456.9, 6 | 927.5 / 1495.0 / 1567.5, 18 |
| assignments_index | 371.5 / 775.0 / 820.2, 5 | 1063.4 / 1727.9 / 2161.8, 11 |
| grade_submission | 595.4 / 910.7 / 938.9, 6 | 922.6 / 1347.9 / 1420.9, 15 |
| course_enrollments | 367.3 / 378.3 / 379.3, 2 | 1249.5 / 1883.8 / 1954.0, 7 |
| account_users | 412.5 / 778.8 / 805.1, 5 | 982.7 / 1848.3 / 2039.3, 7 |
| discussion_topics_api | 564.3 / 746.0 / 762.1, 2 | 1059.6 / 1443.8 / 1487.0, 4 |

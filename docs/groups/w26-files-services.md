# Wave 26 file services, slot 5

The port in 67d8b0bbdb3 removes 29 literal `Fallback(` sites against 4a8bbeffaa5.
The changed Rust paths went from 61 to 32. The entire files tree plus file_store went from 75 to 46.
Canvadocs, safe_domain, file_session and Smart Search went from 18 to 0. file_store went from 14 to 7.
Six storage callbacks belong to files-core. The seventh occurrence destructures a propagated error.
The other 39 are files-core routes, including Kaltura, file_preview and HTML or association cases.

- b1bb148839f and f0b637f5259 supply private InstFS, Canvadocs, Bedrock and S3 doubles, signed resource claims and shared SigV4 signing.
- 19fe5b02864 exposes host, session and search helpers. e831e78a93c shares annotation rights and document persistence.
- 10aca5a6f2e and f40abfc10c1 add the signed JSON comparison and fixtures in `scripts/w26-files-services`.
- The port checks signed links, handles file sessions and storage failures, signs S3 forms and redirects, and persists DocViewer activity.
  The search page checks Bedrock availability. Rails only invokes the model for a query.

Gate 1 matched HTTP and full public-schema rows in 50 local, four S3 and two InstAccess cases, all served by Rust.
Five redirects passed claim comparisons. InstFS and S3 signatures were verified before normalizing random or staggered fields.
Gate 2 passed all 2,880 examples in 40 check-suite files in both modes across reruns, with zero Rust proxies.
Selenium retries included the cp25 gradebook race, stale frames, invalid element URIs and preview timing.
After fixing the initial parity differences, the final binary passed another 367 examples in five files.
Gate 4 caught the search mount ID mutation. Write safety matched the 78 baseline findings. No crates added.

| Cost | Value |
| --- | --- |
| UTC | Dec 14 18:29 to Dec 15 03:21, 2026 |
| Ruby and ERB, whole files group | 4,892 raw, 2,874 code. No service-only breakdown |
| Rust lines added | 1,470 |
| Main delays | Shared cargo slots, commit guard and Selenium reruns |

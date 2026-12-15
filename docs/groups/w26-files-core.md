# Wave 26 files core (slot 6)

From `4a8bbeffaa5`, **46 to zero** literal `Fallback(` matches in scope, comprising 39 files routes, six create_success callbacks and users#media_download.
The users worker also implemented `users#media_download`. I kept `fbaac807d46` for its locale and session handling. My commits remove the other 45 sites.
With the services port `67d8b0bbdb3` (including InstAccess), routes/files went from 61 to zero.
The only remaining match in `file_store.rs` destructures a propagated `receive_upload` error outside those callbacks.
The cp25 route table has no unregistered or proxied routes in scope. No new crates.

- `0b909880a35` shares attachment cloning so My Files submissions preserve the original and record the clone, lineage and folder ownership.
- `b67e6964f79` shares redirect validation, CGI decoding and media database writes.
- `90a318341f3` ports Kaltura players, discovery and caption jobs, RCE settings and media token auth in the web and API layers.
- `c08242b9a06` covers linked access policies, assessment and locked downloads, thumbnail errors, bookmark order, folder copies, blueprint restrictions and upload callbacks.
- `9d5fb81d46f` exercises these paths using a private Kaltura fake, including rejection of private playback URLs. Pending uploads validate the random quota MAC's format before masking it.

Gate 1 matched HTTP and public-schema rows on 130/130 cases plus 18/18 linked-access cases. All ran in Rust.
Gate 2 covered 2,924 examples across 55 files in each mode. One Rails and four Rust grade detail examples missed a cell. All four passed on both focused reruns.
Of 1,788 examples rechecked after merging, two failed on setup and a Google Drive CSP warning. Both passed on rerun. The final users merge passed another 504.
Outside the suite, `submissions_api[1:23]` expected a redirect and returned 500 in both modes without Kaltura.
Gate 3 counted 3,627 Rust requests in scope and zero proxied in saved check-suite logs. The wiki media fixture check only uses curl.
Gate 4 substituted the original file ID for the clone. HTTP JSON, submissions, attachment_associations and versions_0 caught it. The reverted build matched Rails.
Write safety matched all 78 original findings before the upstream API merge and 77 after it, with none new.
The merged build preserved the services worker's missing-download response alongside the locked response. Logs are in `/scratch/wave26/files-core/`.

| Cost | Value |
| --- | --- |
| UTC | 2026-12-14 18:28 to 2026-12-15 09:06 (code landed) |
| Ruby and ERB for the whole files group | 4,892 raw, 2,874 code |
| Rust lines added | 984 |
| Delays | Build and commit queues, merge verification and Selenium retries |

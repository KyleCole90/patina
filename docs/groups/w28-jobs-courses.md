# Course and content jobs

The 47-site inventory landed in e34eebca8ec. This worker added 30 unconditional tags
and one tag when QTI conversion is unavailable. Keep Rails workers for other jobs.

- 29ac7c8bf38 added six native course and section callbacks. 7b081c6e1bf shared account hierarchy traversal with SIS.
- 1c360e636a8 added 20 web handlers for sections, enrollment state, grade publication, pacing, mastery paths, invites, homerooms, cache invalidation and migration retries.
- 1f6121c0d9c enabled ZIP support. 69d08ee922b added batch updates, Horizon conversion, course pace reports, ZIP imports and disabled QTI handling.

## Verification on slot 14

The Rails fixtures in rust/scripts/jobs-courses capture job YAML and post-job rows.
Native replay matched 16 tables. Changing an expiration timestamp exposed an enrollment difference.
All 13 web replays passed, including Redis deletion, assignment version YAML, delayed job payloads,
progress links, ZIP bytes, quota errors and all decompressed parts of section and student DOCX files.
Comparisons map generated IDs, UUIDs and temporary names. ZIP container metadata and error report
backtraces and host data vary. The tests check the report attachment's own size and MD5.
The canvas-web library check and route table test passed. The wider tests check stopped at a CookieKey
type mismatch in web/tests/ctx.rs. No HTTP suite or gate4.sh run. Literal Fallback( in edited Rust
files stayed at one. Write-safety found zero fallbacks after writes.

## Remaining work

cartridge.rb exercises ContentExport#export, CC::Importer::CCWorker#perform, ContentMigration#import_content
and Canvas::Migration::Worker::CourseCopyWorker#perform in Rails only. Both paths imported Reading and Essay.
These tags still require the cartridge manifest, conversion, asset mapping and import callbacks. Claiming a
whole tag for one format would also take unsupported formats away from Rails. Installed QTI converters
remain with Rails. SIS, grading and periodic workers own the other shared producers in the inventory.
File tests used local storage. Remote downloads, S3, external grade publishers, linked discussion and
section cascades, and invitations to users with communication channels still need parity coverage.

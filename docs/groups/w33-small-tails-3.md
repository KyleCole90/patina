# Wave 33 small tails, slot 16

## Results

| Area | Before | After |
| --- | --- | --- |
| Digest sender | Fixed in ba352126606 before this wave, both cases missing from the committed harness | 2/2 full comparisons, default and account override |
| YouTube conversion | Two attributes in the WikiPage version | Full version including association list, 1/1 across 53 tables and a Studio fake |
| Legacy attachments | A failed URL clone left the root null | 1/1 across 52 tables, plus gc_null_root 1/1 in each w32 gate |
| YAML | The first large decimal redumped as a quoted string | 4/4 wide numbers, 429/429 Psych cases, 64,505/64,505 fuzz cases and 19/19 seeded column values |
| Setup | Five cp32 gaps | Three jobs harnesses seeded, QD reached health check, FC quote controls passed, LTI key signed and verified, Compose rendered 400 |

The jobs comparison restores the same enqueue snapshot for Rails twice
and Rust once on isolated internal Docker networks. It checks public rows,
Redis keys, mail and fake requests. Both digest cases compared 48 tables.
The relative URL intentionally triggers one error report on each side.
The garbage collector runs ignored only Rails-random InstFS UUIDs.
Changing the Rust snapshot's sender in each digest case, replacing the
version YAML and removing the inferred attachment root each produced
a gate failure (4/4). The unmodified Psych test also failed on the
original decoder. No new fallback sites were introduced. The write-safety check reported 0.

## Changes

- 1c3ddaf5a49 adds the cases, fixes jobs setup and provides the
  checkpoint Compose override and shard preparation helper.
  6989fa3e937 handles the optional signed MIME boundary suffix so that
  Rails randomness does not skip the digest mail comparison.
- 520c8c05b61 saves the converted page and its version atomically using
  the existing page serializer. The leading attributes follow the Rails
  conversion case. Attachment writes are listed below.
- 39c77dbba03 and f56916df096 preserve numeric type, JSON digits and
  decimal re-emission through signed overflow and nondecimal radix
  conversion. The new serde_json arbitrary_precision feature applies
  across the build. The JSON float helper matches Rails on signed zero
  and exponent padding. The server and CLI passed cargo check. The
  fixture suite passed all 10 default tests and the opt-in seeded test
  ran separately on the Rails YouTube snapshot. The existing SimpleVal
  projections use f64 for numbers outside i64, so those projections
  can round a large integer. The YAML codec retains the exact digits.

## Attachment audit

The scope is jobs, including cartridge writes and the jobs registry.
Attachment#set_root_account runs before validation. A non-null root
survives a save. For a missing one the job account normally defaults
to Account.default.

| Path | Validation behavior |
| --- | --- |
| CopyWorker, SubmitWorker, MediaObject clone_url | Both storage branches and the error save infer the root. The media follow-up uses the saved attachment. |
| Basic Outcomes download | Both success and error writes infer the root. |
| ContentZipper | Assignment and quiz mark-as-zipping saves validate. Portfolio completion already supplied the root. The initial update_attribute and retry reset skip validation. |
| User merge | save_without_broadcasting! validates migrated attachments. |
| ReplaceMediaObjectLinks | The media repair create! now writes the root. Media ID repairs using update_columns skip validation. |
| Cartridge and blueprint | Existing destination files infer the root on overwrite. New rows already used attachment_root. The source cloned_item_id write and batch deletion skip validation. |
| Reports, exports, SIS, snapshots, uploaded media, migration archives | Existing creation helpers provide roots. Follow-up links, positions, modified times, encoding and notification flags do not require a separate validation. |
| Kaltura import and refresh, folder and course callbacks, file deletion | update_attribute, update_all, update_columns or touch bypass validation. |
| Garbage collection and Turnitin | Existing validated child and fixer writes infer the root. Bulk reparenting and deletion do not. |

The new clone case and the two existing GC cases exercise legacy rows.
The remaining sites had source review only.
The audit preserves existing account lookup helpers. Cross-shard account
resolution remains with the importer work.

## Setup and limits

Follow [checkpoint setup](../../scripts/checkpoint-setup.md). The FC,
QD and LTI harnesses are external scratch copies. The committed helper
prepares them before setup. FC normalized both correct quoted and
unquoted UUIDs and exposed incorrect quoting. QD booted on a fresh
two-server database. The generated LTI key pair passed a sign/verify
round trip. The full FC and LTI scenario suites were not replayed.
The shared Postgres was already at 400, so the Compose override was
checked via config without restarting other workers' database.

The jobs scripts now invalidate old world and case snapshots after
infrastructure creation. Restarting the w31 stack removed both caches
and seeded all four cases without RESEED. Both w32 copies ran separately
on slot 16. No external sends or spec patches.

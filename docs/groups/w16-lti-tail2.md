# Wave 16 lti-tail2

Worker slot 3, worktree `/scratch/wt/w16-lti-tail2`. Brief:
`/scratch/w16-briefs/lti-tail2.txt`.

## Commits

- 765db780342, 7d54a8a7dc8: AGS line item writes, scores, and the
  ErrorReport for an invalid Advantage token (earlier in the wave).
- 8a54d6c4817: the Advantage checks split for services without a course, with Rails'
  HTML-entity escaping in `json_with` and `lti_ags` rows.
- bf90afc2051: the new service routes: Names and Roles, progress, notice handlers, asset
  processor reports and assets, EULA acceptances, account lookup, feature
  flags, data services, account external tools, and the public JWK update.
- 07a35dad66a: the fix that offers `ToolProxyUpdateRequest` under `lti2_rereg`
  (found by cp16-tail).
- 98da9abe8cc: the gate scripts under `rust/scripts/lti-tail2/`.

## Gates

Binary `canvas-server-g`, slot 3.

Gate 1 (`SLOT=3 rust/scripts/lti-tail2/common.sh NAME nrps`, `ags` with its
own fixture). Every script covers no token, wrong scope, expired or other
account tokens, and valid tokens.

| script | identical | served by Rust |
|---|---|---|
| nrps | 15/15 | 13 |
| progress | 10/10 | 8 |
| pns | 19/19 | 15 |
| eula | 14/14 | 13 |
| lookup (lookup, feature flags, data services, account external tools) | 31/31 | 31 |
| ap (asset reports and assets) | 17/17 | 14 |
| jwk (public JWK) | 12/12 | 9 |
| ags | 34/34 | 26 |
| total | 152/152 | 129 |

`tcp` (the tool consumer profile with `lti2_rereg` on): both sides now list
the same `capability_offered`. The script still reports DIFF because the
JSON key order differs, and it differs with the flag off too: the order was
already on HEAD and is not from this change.

Gate 2 (`both-modes.sh --only "external rust"`, the args in
`/scratch/wave16-leftovers/lti-tail2/g2b.args`):

- 104 examples per mode, 0 failures in both.
- Files: tool_proxy_api, lti_app_api, external_tools_api, developer_keys,
  lti_api, and selenium asset_processor.
- None of the new routes has check-suite traffic (route-coverage.tsv shows
  0 hits), so gate 1 carries them.

Gate 4: a negative control in `/scratch/cargo/w16-lti-tail2-neg`, built from
a source copy with two mutations: the EULA body flips `accepted`, and the
public JWK update skips its write. The eula script went to 9/14 and the jwk
script to 7/12, so both mutations were caught.

## What falls back, and why

- NRPS: rlid, role filters, avatars, SIS pseudonyms, unknown enrollment
  types, and a null lti_context_id (it is saved on read).
- Notice handlers: hello world subscriptions (they send a notice), small
  batch sizes (validation), and handler URLs outside the tool's domain or
  redirect URIs (looser matching).
- EULA: `update_tool_eula`, because `tool.update!` runs the tool's save
  callbacks.
- Asset processor: attachment and discussion entry assets, older attempts,
  several extensions (key order), and invalid attributes (RecordInvalid).
- Data services: a configured live-events subscription service, which is an
  external HTTP call.
- Account external tools: create and destroy, which run the tool's model
  callbacks.
- Public JWK: keys whose other validations or callbacks would change or
  reject the row, non-JSON bodies, and a missing `developer_key`.
- AGS scores on an assignment's line item: these write grades, and the
  grading save callbacks went to their own worker (coordinator).

# Wave 34 small tails, slot 10

Base 70d82ce3869. The HTTP baseline binary was built from this
base by gql-user with changes confined to GraphQL. The final
binary was built here. Tests used an internal Docker network.

| Gate | Before | After |
|---|---|---|
| Admin tools, Rails and normal Rust | 0/6 each with short IDs | 6/6 each with four-digit IDs |
| Structural HTML | 87/87 | 87/87 |
| Layout, default / classic / consent | 13 cases each in w33 | 15/15 each, no DB differences |
| YAML integer tokens including a 400-digit number | Rounded or clamped | Exact |
| Course and account migration info, three totals | 2/6 | 6/6, no DB differences |
| Migration info, x6 replay | 8 cases | 9/9 |
| After-write fallback sites | 0 | 0 |

## Admin tools

The six cp33 examples all type IDs into searches with a minimum
length of three. CommMessageUserList.tsx:209 disables the user
query below three characters. AutoCompleteSelect.tsx:64 does
the same for course search. Five examples time out looking for
the user result button and one for the course option. The browser
never sends these searches. This depends on the starting state
of the database sequences, including earlier tests on that slot.

Replayed the six saved IDs with RSpec seed 32410. On both servers
short IDs failed at the same selectors. Starting users_id_seq and
courses_id_seq at 1000 produced the requests and six passes on
each server. No Rust change or spec patch. A fresh low-sequence
slot remains susceptible. Waiting longer cannot enable a query.

## HTML

86813065f93 extends layout_bytes.py. The w33 seed already exercised
all six branches. Both session types now visit assignments with
keyboard navigation, and the gate checks the fixed bar and the
specific exit action. Rails gives the admin viewer the wizard too.
The classic and consent dashboard cases require the OSS link and
the consent seed also requires OneTrust settings on profile and
dashboard. DB differences now fail the gate. Layout comparison
covers the shell and explicitly selected content, not all page
content. G4 removed the six markers from the Rust responses and
caught 14/15 consent cases. The template-error case was unaffected.

## YAML

26337fad31b adds direct JSON encoding for YAML values. Scalar and
object conversion share Rails semantics with the existing tree
projection. Wide integers use their canonical decimal digits,
including after subtracting the pending job count. The console
plugin reader and the LTI migration response use this encoder.
No workspace change to serde_json features.

The same public DB snapshot was restored for each migration
replay. With two pending jobs and either 18446744073709551617010
or -9223372036854775809 batches, Rails answered 200 and the
baseline Rust server answered 500. A normal total of 5 matched
before and after. G4 changed the positive total to a rounded
exponent in the Rust response and caught both affected requests.
The extended x6 replay also covers idle tools, permissions and
missing tools.

The exact encoding boundary matters. Callers requiring a mutable
serde_json::Value still have only i64, u64 and f64. Such projections
can round wide values. Exact sinks must use encode_json before
that conversion. This work does not replace the workspace JSON
tree or establish exactness for every embedded YAML field.

## Additional checks

- Server and console passed cargo check and gate builds. The original
  negative fixture showed rounding above u64 and clamping at f64::MAX.
- All 12 default YAML fixture tests passed, including the 429-case
  Psych corpus, plus the optional column test on 56 documents from
  1,451 columns. Fuzz seeds 34001–34003 contributed 15,861 cases.
  Including the named corpus, 16,348 cases produced zero differences.
- The console plugin read matched ActiveSupport JSON byte for byte
  on 2,048 seeded integer/string pairs (seed 34004), 1,036,352 bytes
  including nested values and escaped keys. Database rows matched.
- Restored the slot database and removed the servers, browser and
  internal network. No outside services or spec patches.

# w32-jobs-tail-2

Rails-vs-Rust jobs gate on slot 9 (report:
`rust/docs/groups/w32-jobs-tail-2.md`). It is the w32-jobs-tail gate
plus the six legacy Turnitin fixers (`tii_legacy_*`), course copy
through the InstFS fake (`copy_instfs*`), the invalid date-shift plain
copy and the widened w29 copy seed (`copy_w29`). The legacy Turnitin API
fake serves TLS: `infra.sh` makes a gate CA in `tls/` on first run and
both containers trust it through `SSL_CERT_FILE`. `gate.py` also copies
stored attachment bytes into `runs/<case>-<side>/files` for diffing.

The w32-jobs-tail gate is the w31-jobs-gates harness
with a Turnitin fake (`fake_tii.py`), 2026 partitions (`partitions.rb`)
and fault injection: `cases/<case>.sql` is applied to the case snapshot
(triggers that call `w32_fail(sqlstate)`). Files starting with `_` hold
case bodies shared by several cases.

To run it, copy this directory to a scratch dir and set `W` in
`gate.py` and `D` in `infra.sh` to that dir. Set `REPO` in `gate.py`
to the checkout that the Rails container mounts. Then run:

    ./infra.sh                 # pg, redis, fakes, smtp on an --internal net
    RUST_BIN=... ./gate.py     # all cases, or name some
    ./infra.sh down

`tags.py` lists every tag in the Rust job registry
(`crates/jobs/src/registry`, web handlers, migrate, services).

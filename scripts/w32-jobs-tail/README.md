# w32-jobs-tail

Rails-vs-Rust jobs gate on slot 9, used by wave 32 (report:
`rust/docs/groups/w32-jobs-tail.md`). It is the w31-jobs-gates harness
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

# w32-jobs-tail

Rails-vs-Rust jobs gate on slot 9, used by wave 32 (report:
`rust/docs/groups/w32-jobs-tail.md`). It is the w31-jobs-gates harness
with a Turnitin fake (`fake_tii.py`), 2026 partitions (`partitions.rb`)
and fault injection: `cases/<case>.sql` is applied to the case snapshot
(triggers that call `w32_fail(sqlstate)`). Files starting with `_` hold
case bodies shared by several cases.

Run in this directory or copy it to scratch and export GATE_REPO with
the checkout path. Set GATE_PREFIX to isolate container names and GATE_SLOT
to select the source database and Redis index. Each
infra start invalidates the world and case snapshots. Run

    ./infra.sh                 # pg, redis, fakes, smtp on an --internal net
    RUST_BIN=... ./gate.py     # all cases, or name some
    ./infra.sh down

`tags.py` lists every tag in the Rust job registry
(`crates/jobs/src/registry`, web handlers, migrate, services).

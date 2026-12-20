# w31-jobs-gates

Rails-vs-Rust jobs gate on slot 16, used by wave 31 (report:
`rust/docs/groups/w31-jobs-gates.md`).

Run in this directory or copy it to scratch and export GATE_REPO with
the checkout path. Set GATE_PREFIX to isolate container names and GATE_SLOT
to select the source database and Redis index. Each
infra start invalidates the world and case snapshots. Run

    ./infra.sh                 # pg, redis, fakes, smtp on an --internal net
    RUST_BIN=... ./gate.py     # all cases, or name some
    ./infra.sh down

`tags.py` lists every tag in the Rust job registry
(`crates/jobs/src/registry`, web handlers, migrate, services).

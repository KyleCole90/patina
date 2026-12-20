# Rails schema field replay

Use a dedicated test slot with the Rails and Rust test servers on an isolated
network. This **replaces the slot database contents and flushes its Redis DB**.
Use w30/seed.rb followed by w31/seed_b.rb on the same database and ID file
(set C). Set W30_DIR to the directory containing gx_$SLOT.json and the
corresponding gate_db.snapshot dump seed_$SLOT.sql.

From rust/scripts/graphql run

    export SLOT=7 W30_DIR=/scratch/wave33/graphql-coverage/out
    python3 coverage/run.py
    python3 coverage/report.py > ../../docs/graphql-coverage.md

Use your assigned slot and output directory. For a subset pass the same
filter to both commands, e.g. `--filter '^(Account|Query)\.'`. Each run
overwrites that directory's output. To repeat only the Rust pass against
the saved reference use `--side rust` with unchanged seed and generator.
The report exits nonzero for differences. Inspect differences.jsonl for
role, query and both responses, and db.diff for aggregate public row changes.
The runner uses the public course and anonymous persisted operation from
w32/public.py. No external service is required.

Paths prefer a natural root or Relay ID, then traverse object fields,
interfaces and unions breadth first. The seed does not populate all types.
A matching response above a missing object does not exercise its fields.
Shape probes introspect mutation-only and disconnected types. They test
the declared schema only. Use the w30–32 write cases for mutation behavior.

Pass `--arguments` to both run.py and report.py for a separate sweep of
Course list filters, sort orders, IDs, tag inclusion and observed statistics.
It uses the same seed and roles and replaces the previous output.

# Checkpoint harness setup

Start the checkpoint Postgres with the connection limit for parallel
slots before starting any workers. Preserve any other Compose overrides
you use and append the checkpoint override last.

    docker compose -f docker-compose.yml -f rust/scripts/compose-checkpoint.yml up -d postgres
    docker exec canvas-lms-postgres-1 psql -U postgres -Atc 'show max_connections'

The second command should print 400. Changing an existing Compose service
can recreate it. Do this during checkpoint setup while workers are stopped.

The two-server harnesses live outside git. After copying and renaming
the fc, qd and lti harnesses, run the following before their setup scripts.

    rust/scripts/prepare-shard-gates.py /scratch/wave33-leftovers/cp33

The argument contains sh-fc, sh-qd and sh-lti. The helper patches the
version YAML mask, adds the Rails volumes and mount points, and creates
the matching local LTI test key pair. It can run again on the same copies.
Keep the generated private key in scratch.

For jobs, follow the README in each gate directory. Each infra start
discards the seed and case SQL caches. Run the w32 gates sequentially
because they share a private subnet. Use the checkout's ignored Rails
configuration and plugin lockfile in the mounted worktree.

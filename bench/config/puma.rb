# frozen_string_literal: true

# Puma for the production Rails bench target. See rust/bench/README.md
# ("Production Rails") for the sizing argument.
#
# One thread per worker, as upstream config/puma.rb runs Canvas. Twice as
# many workers as the 12 server cores, because a single-threaded worker sits
# idle while it waits on Postgres and Redis; the second hardware thread of
# each core takes up that slack.
workers Integer(ENV.fetch("PUMA_WORKERS", 24))
threads 1, 1
bind "tcp://0.0.0.0:3000"
environment "production"
# Upstream production setting: no preload (phased restarts).
preload_app! false
worker_boot_timeout 240

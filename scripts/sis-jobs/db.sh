#!/usr/bin/env bash
# Snapshot / restore / state-dump for sis-jobs HTTP parity on canvas_test_<SLOT>.
set -euo pipefail
slot=${SLOT:-3}
db="canvas_test_$slot"
pg="canvas-lms-postgres-1"
snap="/tmp/sis_jobs_snap_$slot.sql"
cmd=${1:-}

case "$cmd" in
  snap)
    docker exec "$pg" pg_dump -U postgres --data-only --disable-triggers \
      -t delayed_jobs -t failed_jobs -t sis_batches -t attachments -t progresses "$db" >"$snap"
    ;;
  restore)
    {
      echo "SET session_replication_role = 'replica';"
      echo "DELETE FROM delayed_jobs; DELETE FROM failed_jobs; DELETE FROM sis_batches; DELETE FROM attachments; DELETE FROM progresses;"
      cat "$snap"
      echo "SET session_replication_role = 'origin';"
    } | docker exec -i "$pg" psql -U postgres -d "$db" -v ON_ERROR_STOP=1 >/dev/null
    ;;
  state)
    docker exec "$pg" psql -U postgres -d "$db" -At -c "
      SELECT json_build_object(
        'delayed_jobs', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.tag, t.strand, t.singleton, t.locked_by, t.priority, t.attempts, t.max_concurrent, t.next_in_strand, t.shard_id, t.handler)
          FROM (SELECT priority, attempts,
                       regexp_replace(handler, '!ruby/ActiveRecord:Progress [0-9]+', '!ruby/ActiveRecord:Progress <ID>', 'g') AS handler,
                       queue, locked_by, tag, max_attempts,
                       CASE WHEN strand LIKE 'tmp_strand_%' THEN 'tmp_strand_<RAND>' ELSE strand END AS strand,
                       next_in_strand, shard_id, source, max_concurrent, strand_order_override, singleton
                FROM delayed_jobs) t), '[]'::json),
        'failed_jobs', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.id)
          FROM (SELECT id, tag, original_job_id, (requeued_job_id IS NOT NULL) AS was_requeued FROM failed_jobs) t), '[]'::json),
        'sis_batches', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.workflow_state, t.progress, t.account_id, t.user_id)
          FROM (SELECT account_id, workflow_state, progress, user_id, batch_mode, diffing_data_set_identifier, diffing_remaster, change_threshold FROM sis_batches) t), '[]'::json),
        'attachments', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.context_type, t.filename, t.workflow_state, t.file_state)
          FROM (SELECT context_type, filename, display_name, content_type, workflow_state, file_state, size, md5 FROM attachments) t), '[]'::json),
        'progresses', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.context_type, t.context_id, t.tag, t.workflow_state)
          FROM (SELECT context_type, context_id, user_id, tag, completion, workflow_state, (delayed_job_id IS NOT NULL) AS has_dj FROM progresses) t), '[]'::json)
      );"
    ;;
  *)
    echo "usage: $0 snap|restore|state" >&2
    exit 1
    ;;
esac

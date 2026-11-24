#!/usr/bin/env bash
# Snapshot / restore / state-dump for migrations HTTP parity on canvas_test_<SLOT>.
set -euo pipefail
slot=${SLOT:-9}
db="canvas_test_$slot"
pg="canvas-lms-postgres-1"
snap="/tmp/migrations_snap_$slot.sql"
cmd=${1:-}

TABLES=(
  content_migrations
  migration_issues
  content_exports
  epub_exports
  master_courses_master_templates
  master_courses_master_content_tags
  master_courses_child_subscriptions
  master_courses_master_migrations
  master_courses_child_content_tags
  master_courses_migration_results
  delayed_jobs
  progresses
  attachments
  folders
  courses
)

case "$cmd" in
  snap)
    args=()
    for t in "${TABLES[@]}"; do args+=(-t "$t"); done
    docker exec "$pg" pg_dump -U postgres --data-only --disable-triggers "${args[@]}" "$db" >"$snap"
    ;;
  restore)
    {
      echo "SET session_replication_role = 'replica';"
      for t in "${TABLES[@]}"; do echo "DELETE FROM $t;"; done
      cat "$snap"
      echo "SET session_replication_role = 'origin';"
    } | docker exec -i "$pg" psql -U postgres -d "$db" -v ON_ERROR_STOP=1 >/dev/null
    ;;
  state)
    docker exec "$pg" psql -U postgres -d "$db" -At -c "
      SELECT json_build_object(
        'content_migrations', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.context_type, t.context_id, t.migration_type, t.workflow_state, t.source_course_id, t.user_id)
          FROM (SELECT context_type, context_id, user_id, workflow_state, migration_type, source_course_id,
                       (attachment_id IS NOT NULL) AS has_att, progress,
                       regexp_replace(COALESCE(migration_settings, ''), 'id_prepender: [0-9]+', 'id_prepender: <ID>', 'g') AS migration_settings
                FROM content_migrations) t), '[]'::json),
        'migration_issues', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.id)
          FROM (SELECT id, content_migration_id, workflow_state, issue_type, description FROM migration_issues) t), '[]'::json),
        'content_exports', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.context_type, t.context_id, t.export_type, t.workflow_state)
          FROM (SELECT context_type, context_id, user_id, export_type, workflow_state,
                       (attachment_id IS NOT NULL) AS has_att, settings
                FROM content_exports) t), '[]'::json),
        'epub_exports', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.course_id, t.user_id, t.workflow_state)
          FROM (SELECT course_id, user_id, workflow_state, type FROM epub_exports) t), '[]'::json),
        'child_subscriptions', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.master_template_id, t.child_course_id)
          FROM (SELECT master_template_id, child_course_id, workflow_state FROM master_courses_child_subscriptions) t), '[]'::json),
        'master_migrations', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.master_template_id, t.workflow_state, t.comment)
          FROM (SELECT master_template_id, user_id, workflow_state, comment, migration_settings,
                       (exports_started_at IS NOT NULL) AS has_exports_started
                FROM master_courses_master_migrations) t), '[]'::json),
        'content_tags', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.master_template_id, t.content_type, t.content_id)
          FROM (SELECT master_template_id, content_type, content_id, restrictions, use_default_restrictions FROM master_courses_master_content_tags) t), '[]'::json),
        'delayed_jobs', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.tag, t.strand, t.priority, t.max_attempts, t.handler)
          FROM (SELECT priority, attempts,
                       regexp_replace(
                         regexp_replace(
                           regexp_replace(
                             regexp_replace(
                               regexp_replace(
                                 regexp_replace(handler,
                                   '!ruby/ActiveRecord:ContentMigration [0-9]+', '!ruby/ActiveRecord:ContentMigration <ID>', 'g'),
                                 '!ruby/ActiveRecord:ContentExport [0-9]+', '!ruby/ActiveRecord:ContentExport <ID>', 'g'),
                               '!ruby/ActiveRecord:EpubExport [0-9]+', '!ruby/ActiveRecord:EpubExport <ID>', 'g'),
                             '!ruby/ActiveRecord:MasterCourses::MasterMigration [0-9]+', '!ruby/ActiveRecord:MasterCourses::MasterMigration <ID>', 'g'),
                           'migration_id: [0-9]+', 'migration_id: <ID>', 'g'),
                         'sender_is_class: (true|false)', 'sender_is_class: <BOOL>', 'g') AS handler,
                       queue, tag, max_attempts, strand, next_in_strand, shard_id, max_concurrent
                FROM delayed_jobs) t), '[]'::json),
        'progresses', COALESCE((SELECT json_agg(row_to_json(t) ORDER BY t.context_type, t.tag, t.workflow_state, t.user_id)
          FROM (SELECT context_type, user_id, tag, workflow_state, completion FROM progresses) t), '[]'::json)
      );"
    ;;
  *)
    echo "usage: $0 snap|restore|state" >&2
    exit 1
    ;;
esac

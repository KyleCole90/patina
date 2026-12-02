# side SIDE A1
side() {
  local a1=$2
  echo "== progresses =="
  q "SELECT tag, workflow_state, context_type, delayed_job_id IS NOT NULL FROM progresses WHERE context_type='Assignment' AND context_id=$a1 ORDER BY tag, id"
  echo "== delayed_jobs =="
  q "SELECT dj.priority, dj.max_attempts, dj.strand, dj.tag FROM delayed_jobs dj JOIN progresses p ON p.delayed_job_id = dj.id::text WHERE p.context_type='Assignment' AND p.context_id=$a1 ORDER BY p.tag, dj.id"
}

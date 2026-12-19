require "/gate/case_helper"
# SubmissionLifecycleManager#recompute for an assignment with no submissions
# yet: cases/<case>.sql makes the submissions upsert raise unique_violation or
# deadlock_detected, which Rails rescues into Delayed::RetriableError.
gate_case do
  course = Course.find(W[:course])
  a = course.assignments.create!(title: "Quiz prep", submission_types: "online_text_entry", points_possible: 5,
                                 workflow_state: "published", due_at: Time.zone.parse("2026-06-20T12:00:00Z"))
  Submission.where(assignment: a).delete_all
  Delayed::Job.delete_all
  # recompute_course's delay_if_production, as production enqueues it
  SubmissionLifecycleManager.new(course, [a.id], update_grades: false, executing_user: nil)
                            .delay(max_attempts: 10, strand: "cached_due_date:calculator:Course:#{course.global_id}")
                            .recompute
end

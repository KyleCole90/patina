require "/gate/case_helper"
# GradeCalculator's score upserts: cases/<case>.sql makes one raise
# deadlock_detected, which Rails rescues into Delayed::RetriableError.
gate_case do
  course = Course.find(W[:course]); a1 = Assignment.find(W[:a1])
  # a graded submission without grade_student's callbacks and jobs
  Submission.where(assignment: a1, user_id: W[:s1]).update_all(score: 8, grade: "8", workflow_state: "graded",
                                                               graded_at: Time.now, posted_at: Time.now)
  Enrollment.delay.recompute_final_score([W[:s1], W[:s2]], course.id)
end

# frozen_string_literal: true
# Dumps every row a quiz submit can touch for one course, ids normalized by the caller.
cid = ENV.fetch("COURSE_ID").to_i
c = Course.find(cid)
qids = c.quizzes.pluck(:id)
qsids = Quizzes::QuizSubmission.where(quiz_id: qids).pluck(:id)
aids = c.assignments.pluck(:id)
sids = Submission.where(assignment_id: aids).pluck(:id)
skip = %w[created_at updated_at]
plain = lambda do |v|
  case v
  when Hash then v.to_a.map { |k, x| [k.is_a?(Symbol) ? ":#{k}" : k.to_s, plain.(x)] }.sort_by(&:first).to_h
  when Array then v.map { |x| plain.(x) }
  when Time, DateTime, Date, ActiveSupport::TimeWithZone then "T"
  when BigDecimal then v.to_f
  when Symbol then ":#{v}"
  else v
  end
end
ver = ->(v) { [v.versionable_id, v.number, plain.(YAML.unsafe_load(v.yaml))] }
row = ->(r) { r.attributes.except(*skip).transform_values { |v| v.is_a?(Time) ? "T" : v } }
out = {}
out[:quiz_submissions] = Quizzes::QuizSubmission.where(id: qsids).order(:id).map { |r| row.(r) }
out[:qs_versions] = Version.where(versionable_type: "Quizzes::QuizSubmission", versionable_id: qsids).order(:versionable_id, :number).map(&ver)
out[:snapshots] = Quizzes::QuizSubmissionSnapshot.where(quiz_submission_id: qsids).order(:id).map { |r| row.(r) }
out[:events] = Quizzes::QuizSubmissionEvent.where(quiz_submission_id: qsids).order(:quiz_submission_id, :event_type).map { |r| row.(r) }
out[:submissions] = Submission.where(id: sids).order(:id).map { |r| row.(r) }
out[:sub_versions] = Version.where(versionable_type: "Submission", versionable_id: sids).order(:versionable_id, :number).map(&ver)
out[:submission_versions] = SubmissionVersion.where(assignment_id: aids).count
out[:scores] = Score.joins(:enrollment).where(enrollments: { course_id: cid }).order(:enrollment_id, :id).map { |r| row.(r) }
out[:grade_changes] = Auditors::ActiveRecord::GradeChangeRecord.where(context_id: cid).order(:id).map { |r| row.(r).except("uuid", "request_id", "id") } rescue out[:grade_changes] = "n/a"
out[:participations] = ContentParticipation.where(content_type: "Submission", content_id: sids).order(:id).map { |r| row.(r) }
out[:ignores] = Ignore.where(asset_type: "Quizzes::Quiz", asset_id: qids).count
out[:planner] = PlannerOverride.where(plannable_type: %w[Quizzes::Quiz Assignment]).where(plannable_id: qids + aids).map { |r| row.(r) }
out[:progressions] = ContextModuleProgression.joins(:context_module).where(context_modules: { context_id: cid }).map { |r| row.(r) }
since = Time.zone.parse(ENV.fetch("SINCE"))
ids = [cid] + sids + qsids + qids
out[:jobs] = Delayed::Job.where("created_at >= ?", since).to_a.select { |j| ids.any? { |i| j.handler =~ /\b#{i}\b/ } }
                         .map { |j| [j.tag, j.singleton.to_s, j.strand.to_s, (j.run_at - j.created_at).round] }.sort
puts "DUMP" + JSON.generate(out)

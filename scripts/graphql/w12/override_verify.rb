# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.parse(e["since"])
  scores = Score.where(enrollment_id: [e["e1_id"], e["e1b_id"], e["e2_id"]]).order(:enrollment_id, :id).map do |s|
    [s.enrollment_id == e["e1_id"] ? "e1" : (s.enrollment_id == e["e1b_id"] ? "e1b" : "e2"),
     s.override_score, s.course_score, s.workflow_state, s.updated_at > since]
  end
  audits = Auditors::ActiveRecord::GradeChangeRecord.where(context_id: e["course_id"]).order(:id).map do |a|
    attrs = a.attributes.except("id", "uuid", "created_at", "request_id")
    attrs["context_id"] = "<course>" if attrs["context_id"] == e["course_id"]
    attrs["grader_id"] = "<teacher>" if attrs["grader_id"] == e["teacher_id"]
    attrs["student_id"] = "<student>"
    attrs["assignment_id"] = "<asgn>" if attrs["assignment_id"]
    attrs["submission_id"] = "<sub>" if attrs["submission_id"]
    attrs["created_whole_second"] = (a.created_at.usec == 0)
    attrs
  end
  { scores:, audits: }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].size})"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)

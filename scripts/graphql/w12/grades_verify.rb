# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  names = { e["s1_id"] => "s1", e["s2_id"] => "s2", e["s3_id"] => "s3", e["a1_id"] => "a1", e["course_id"] => "course" }
  sub_ids = Submission.where(assignment_id: e["a1_id"]).order(:user_id).pluck(:id, :user_id).to_h
  sub_names = sub_ids.transform_values { |u| names[u] }
  progs = Progress.where(context_type: "Course", context_id: e["course_id"]).order(:id).map do |p|
    job = Delayed::Job.find_by(id: p.delayed_job_id)
    handler = job&.handler.to_s
    handler = handler.gsub(/submission_ids:\n((?:\s*- \d+\n)+)/) { "submission_ids: " + $1.scan(/\d+/).map { |i| sub_names[i.to_i] }.sort.inspect + "\n" }
    handler = handler.gsub(/\d+/) { |d| names[d.to_i] || "N" }
    [p.tag, p.workflow_state, p.user_id, job && [job.tag, job.priority, job.max_attempts, job.queue, job.strand], handler]
  end
  rules = AllocationRule.where(course_id: e["course_id"]).order(:id).map do |r|
    [names[r.assessor_id], names[r.assessee_id], r.must_review, r.review_permitted, r.applies_to_assessor, r.workflow_state, r.root_account_id]
  end
  { progs:, rules: }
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

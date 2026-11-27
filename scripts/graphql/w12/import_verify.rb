# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  ids = { e["sub_id"] => "sub", e["child_id"] => "child", e["course_id"] => "course", e["o1_id"] => "o1", e["o2_id"] => "o2" }
  progs = Progress.where(tag: "import_outcomes", context_id: [e["course_id"], e["child_id"]]).order(:id).to_a
  progs.map do |p|
    job = Delayed::Job.find_by(id: p.delayed_job_id)
    handler = job&.handler.to_s.gsub(/\d+/) { |d| ids[d.to_i] || "N" }
    [p.context_type, ids[p.context_id], p.workflow_state, p.user_id.present?, p.completion,
     job && [job.tag, job.strand.to_s.gsub(/\d+/, "N"), job.priority, job.max_attempts, job.queue], handler]
  end
end

r = state(setup["rails"])
u = state(setup["rust"])
if r == u
  puts "DB OK   progresses+jobs (#{r.size})"
  puts "DB SUMMARY: 0 diffs"
else
  puts "DB DIFF\n  rails: #{r.inspect}\n  rust : #{u.inspect}"
  puts "DB SUMMARY: 1 diffs"
  exit 1
end

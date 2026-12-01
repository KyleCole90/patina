# frozen_string_literal: true
# Prints the Progress rows and jobs each server's assignment got.
require "json"
ids = JSON.parse(ARGV[0])
res = ids.to_h do |side, asg|
  ps = Progress.where(context_type: "Assignment", context_id: asg).order(:id).map do |p|
    p.attributes.slice("tag", "workflow_state", "user_id", "completion", "message", "delayed_job_id").merge("delayed_job_id" => p.delayed_job_id.present?)
  end
  job_ids = Progress.where(context_type: "Assignment", context_id: asg).pluck(:delayed_job_id)
  jobs = Delayed::Job.where(id: job_ids).order(:id).map do |j|
    h = j.handler.gsub(/\d{3,}/, "N")
    j.attributes.slice("tag", "priority", "queue", "max_attempts", "strand", "singleton").merge("handler" => h)
  end
  [side, { progress: ps, jobs: }]
end
puts "VERIFY" + res.to_json

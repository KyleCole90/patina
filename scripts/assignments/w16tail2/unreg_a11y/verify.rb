# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))

def snap(h)
  scans = AccessibilityResourceScan.where(course_id: h["c_on_id"]).order(:assignment_id).map do |s|
    key = %w[a_clean_id a_issue_id a_queue_id].find { |k| h[k] == s.assignment_id }
    issues = s.accessibility_issues.order(:rule_type, :node_path).map { |i| [i.rule_type, i.workflow_state, i.node_path, i.metadata] }
    [key, s.workflow_state, s.resource_workflow_state, s.resource_name, s.issue_count, s.error_message, issues]
  end
  jobs = Delayed::Job.where("singleton LIKE ?", "resource_accessibility_scan_%_assignment").where("created_at >= ?", Time.iso8601(h["since"])).where("handler LIKE ?", "%#{h["a_queue_id"]}%").count
  { "scans" => scans, "queue_jobs" => jobs }
end

r = snap(fx["rails"])
u = snap(fx["rust"])
if r == u
  puts "DB OK"
  puts "STATE_OK"
else
  puts "DB DIFF"
  (r.keys | u.keys).each do |k|
    next if r[k] == u[k]
    puts "  #{k}:\n    rails=#{r[k].inspect}\n    rust =#{u[k].inspect}"
  end
  exit 1
end

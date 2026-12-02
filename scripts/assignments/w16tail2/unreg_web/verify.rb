# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))

def snap(h)
  a_pr = Assignment.find(h["a_pr_id"])
  ars = AssessmentRequest.joins(:submission).where(submissions: { assignment_id: a_pr.id }).order(:id).map do |ar|
    [ar.user_id == h["s2_id"] ? "s2" : ar.user_id, ar.assessor_id == h["s1_id"] ? "s1" : ar.assessor_id, ar.workflow_state]
  end
  states = %w[a_q1_id a_q2_id a_q3_id].map { |k| [k, Assignment.find(h[k]).workflow_state] }.to_h
  { "assessment_requests" => ars, "quiz_states" => states }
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

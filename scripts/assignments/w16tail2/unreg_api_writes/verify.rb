# frozen_string_literal: true
# Twin DB verification for unreg_api_writes (duplicate, retry_alignment_clone, bulk_update).
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))

def snap(h)
  c = Course.find(h["course_id"])
  a1 = Assignment.find(h["a1_id"])
  a2 = Assignment.find(h["a2_id"])
  a_fail = Assignment.find(h["a_fail_id"])
  dup = c.assignments.where(duplicate_of_id: a1.id).where.not(id: a_fail.id).order(:id).first
  since = Time.iso8601(h["since"])
  {
    "positions" => c.assignments.active.where(assignment_group_id: h["ag_id"]).order(:position, :id).map { |a| [a.title, a.position, a.workflow_state] },
    "dup_present" => !dup.nil?,
    "dup_title" => dup&.title,
    "dup_pos" => dup&.position,
    "dup_state" => dup&.workflow_state,
    "dup_versions" => dup ? Version.where(versionable_type: "Assignment", versionable_id: dup.id).order(:number).pluck(:number) : [],
    "dup_subs" => dup ? Submission.where(assignment_id: dup.id).order(:user_id).map { |s| [s.user_id == h["s1_id"] ? "s1" : s.user_id, s.workflow_state] } : [],
    "dup_post_policy" => dup ? PostPolicy.where(assignment_id: dup.id).pluck(:post_manually) : [],
    "fail_state" => a_fail.workflow_state,
    "fail_started" => !a_fail.duplication_started_at.nil?,
    "fail_versions" => Version.where(versionable_type: "Assignment", versionable_id: a_fail.id).order(:number).pluck(:number),
    "progresses" => Progress.where(context: c).where("created_at >= ?", since).order(:tag, :id).pluck(:tag, :workflow_state),
    "bulk_jobs" => Delayed::Job.where("strand LIKE ?", "assignment_bulk_update:%#{c.id}%").where("created_at >= ?", since).count,
  }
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

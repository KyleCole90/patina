# frozen_string_literal: true
# DB parity after modtag_diff.py: entries, submissions, module progressions, jobs.
require "json"
s = JSON.parse(File.read(ARGV[0]))

def snapshot(e)
  since = Time.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["student_id"] => "student" }
  tag_names = ContentTag.where(context_module_id: [e["m1_id"], e["m2_id"]]).to_h { |t| [t.id, t.title] }
  entries = DiscussionEntry.where(discussion_topic_id: [e["graded_topic_id"], e["plain_id"], e["view_id"], e["loose_topic_id"]]).order(:id)
                           .map { |x| [x.discussion_topic.title, names[x.user_id], x.message, x.workflow_state] }
  subs = Submission.where(assignment_id: [e["assignment_id"], DiscussionTopic.find(e["loose_topic_id"]).assignment_id]).order(:user_id)
                   .map { |x| [x.assignment.name, names[x.user_id], x.workflow_state, x.submission_type, x.submitted_at.present?, x.attempt] }
  progs = ContextModuleProgression.where(context_module_id: [e["m1_id"], e["m2_id"]]).order(:context_module_id, :user_id).map do |p|
    [p.context_module.name, names[p.user_id], p.workflow_state, p.completed_at.present?, p.evaluated_at.present?,
     (p.requirements_met || []).map { |r| [tag_names[r[:id]], r[:type]] }.sort,
     (p.incomplete_requirements || []).map { |r| [tag_names[r[:id]], r[:type]] }.sort, p.current, p.lock_version]
  end
  jobs = Delayed::Job.where("created_at > ?", since).map(&:tag).tally.sort
  { entries:, subs:, progs:, jobs: }
end

r = snapshot(s["rails"])
u = snapshot(s["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k}"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)

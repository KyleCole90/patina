# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))
def state(e)
  ContentParticipation.where(content_type: "Submission", content_id: e["sub_id"]).order(:id).map do |c|
    [c.user_id == e["student_id"] ? "student" : "other", c.workflow_state, c.content_item]
  end + [ContentParticipationCount.where(context_type: "Course", context_id: Submission.find(e["sub_id"]).assignment.context_id).order(:user_id, :id).map { |c| [c.user_id == e["student_id"], c.content_type, c.unread_count] }] +
    [StreamItemInstance.where(user_id: e["student_id"]).order(:id).pluck(:workflow_state)]
end
r = state(setup["rails"]); u = state(setup["rust"])
if r == u then puts "DB OK   participations (#{r.size})\nDB SUMMARY: 0 diffs"
else puts "DB DIFF\n  rails: #{r.inspect}\n  rust : #{u.inspect}\nDB SUMMARY: 1 diffs"; exit 1 end

# frozen_string_literal: true
# DB parity for the reportType twins: participant rows and report jobs.
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  names = { e["teacher_id"] => "teacher", e["student_id"] => "student" }
  entries = DiscussionEntry.where(id: [e["e1_id"], e["e2_id"]]).order(:id)
  {
    participants: entries.map do |en|
      en.discussion_entry_participants.order(:user_id).map { |p| [names[p.user_id] || "?", p.workflow_state, p.report_type, p.rating, p.forced_read_state] }
    end,
    jobs: entries.map do |en|
      Delayed::Job.where(tag: "DiscussionEntry#broadcast_report_notification").select { |j| j.payload_object.object.id == en.id rescue false }
                  .map { |j| [j.payload_object.args, j.queue, j.priority, j.strand] }
    end
  }
end
r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} #{r[k].inspect}"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)

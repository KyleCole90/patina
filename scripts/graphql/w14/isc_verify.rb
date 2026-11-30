# frozen_string_literal: true
# DB parity for CreateInboxSubmissionComment twins.
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  names = { e["teacher_id"] => "teacher", e["s1_id"] => "s1", e["s2_id"] => "s2" }
  uid = ->(id) { names[id] || id.to_s }
  subs = Submission.where(id: [e["sub_id"], e["manual_sub_id"]]).order(:id)
  {
    comments: subs.map do |s|
      s.submission_comments.order(:id).map do |c|
        [uid.call(c.author_id), c.comment, c.author_name, c.attempt, c.hidden, c.draft, c.anonymous,
         c.viewed_submission_comments.order(:user_id).map { |v| uid.call(v.user_id) }]
      end
    end,
    participations: ContentParticipation.where(content: subs).order(:user_id).map { |p| [uid.call(p.user_id), p.workflow_state, p.content_item] },
    counts: ContentParticipationCount.where(user_id: names.keys).order(:user_id).map { |c| [uid.call(c.user_id), c.content_type, c.unread_count] },
    subs: subs.map { |s| [s.workflow_state, s.posted_at.present?] }
  }
end
r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{Array(r[k]).size})"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)

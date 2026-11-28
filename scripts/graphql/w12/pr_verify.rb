# frozen_string_literal: true
# Verify DB state parity for CreateStudentSubmissionComment (peer review).
require "json"

s = JSON.parse(File.read(ARGV[0]))

def snapshot(env)
  umap = { env["s1_id"] => :s1, env["s2_id"] => :s2, env["s3_id"] => :s3 }
  ars = %w[ar12_id ar13_id ar_anon_id ar_rub_id].to_h do |k|
    ar = AssessmentRequest.find(env[k])
    [k, ar.workflow_state]
  end
  subs = %w[sub2_id sub3_id a2_sub2_id a3_sub2_id].to_h do |k|
    sub = Submission.find(env[k])
    comments = sub.submission_comments.order(:id).map do |c|
      [umap[c.author_id], c.comment, c.hidden, c.anonymous, !c.assessment_request_id.nil?, c.viewed_submission_comments.pluck(:user_id).map { |u| umap[u] }.sort_by(&:to_s)]
    end
    [k, { posted: !sub.posted_at.nil?, comments: comments }]
  end
  course_id = Submission.find(env["sub1_id"]).assignment.context_id
  pr = Submission.joins(:assignment).where(assignments: { type: "PeerReviewSubAssignment", context_id: course_id })
                 .order(:user_id).map do |x|
    [umap[x.user_id], x.workflow_state, x.submission_type, x.submitted_at.present?, x.attempt, x.versions.count, x.posted_at.present?, x.cached_due_date.present?]
  end
  { ars: ars, subs: subs, pr_subs: pr }
end

rs = snapshot(s["rails"])
us = snapshot(s["rust"])
if rs == us
  puts "DB ROWS: equal"
  exit 0
else
  puts "DB ROWS: differ"
  puts "  RAILS: #{rs.inspect}"
  puts "  RUST : #{us.inspect}"
  exit 1
end

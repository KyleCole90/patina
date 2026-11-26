# frozen_string_literal: true
# Verifies DB parity between Rails (sub1) and Rust (sub2) after item 3 Gate 1 HTTP calls.
require "json"

S = JSON.parse(ARGV[0] == "-" ? $stdin.read : File.read(ARGV[0]))
s1 = Submission.find(S["sub1"])
s2 = Submission.find(S["sub2"])

diffs = []

# 1. submissions row columns
%w[submission_comments_count workflow_state].each do |col|
  v1, v2 = s1[col], s2[col]
  diffs << "submissions.#{col}: rails=#{v1.inspect} rust=#{v2.inspect}" if v1 != v2
end
diffs << "submissions.submission_comments_count expected 2, got #{s2.submission_comments_count.inspect}" unless s2.submission_comments_count == 2
diffs << "submissions.last_comment_at presence: rails=#{s1.last_comment_at.present?} rust=#{s2.last_comment_at.present?}" if s1.last_comment_at.present? != s2.last_comment_at.present?

# 2. submission_comments rows (student comment + teacher comment)
c1s = s1.submission_comments.order(:id).to_a
c2s = s2.submission_comments.order(:id).to_a
if c1s.length != c2s.length
  diffs << "submission_comments count: rails=#{c1s.length} rust=#{c2s.length}"
else
  c1s.zip(c2s).each_with_index do |(a, b), i|
    %w[comment attempt hidden draft anonymous attachment_ids cached_attachments workflow_state context_type context_id root_account_id].each do |col|
      if a[col] != b[col]
        diffs << "comment[#{i}].#{col}: rails=#{a[col].inspect} rust=#{b[col].inspect}"
      end
    end
    # author_name should match author.short_name (not full name)
    expected_b_name = User.find(b.author_id).short_name
    if b.author_name != expected_b_name
      diffs << "comment[#{i}].author_name: expected #{expected_b_name.inspect}, got #{b.author_name.inspect}"
    end
    # author read-mark in viewed_submission_comments
    v1 = ViewedSubmissionComment.where(submission_comment_id: a.id, user_id: a.author_id).exists?
    v2 = ViewedSubmissionComment.where(submission_comment_id: b.id, user_id: b.author_id).exists?
    diffs << "comment[#{i}].viewed: rails=#{v1} rust=#{v2}" if v1 != v2
  end
end

# 3. content_participations (teacher comment marks unread for student)
cp1 = ContentParticipation.where(content_type: "Submission", content_id: s1.id).pluck(:content_item, :workflow_state).sort
cp2 = ContentParticipation.where(content_type: "Submission", content_id: s2.id).pluck(:content_item, :workflow_state).sort
diffs << "content_participations: rails=#{cp1.inspect} rust=#{cp2.inspect}" if cp1 != cp2
diffs << "content_participations expected [['comment','unread']], got #{cp2.inspect}" unless cp2 == [["comment", "unread"]]

if diffs.empty?
  puts "DB_PARITY_OK: submissions(count=#{s2.submission_comments_count}, last_comment_at_present=#{s2.last_comment_at.present?}), #{c2s.length} comments, cp=#{cp2.inspect}"
else
  puts "DB_PARITY_DIFF:\n  " + diffs.join("\n  ")
  exit 1
end

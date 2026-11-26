# frozen_string_literal: true
# Compare post policy and scheduled post rows of the twin assignments.
require "json"
s = JSON.parse(File.read(ARGV[0]))
row = lambda do |id|
  a = Assignment.find(id)
  sp = ScheduledPost.find_by(assignment_id: id)
  { pm: a.post_policy&.post_manually,
    sp: sp && [sp.post_comments_at.iso8601(6), sp.post_grades_at.iso8601(6), sp.post_comments_ran_at, sp.post_grades_ran_at, sp.root_account_id] }
end
bad = 0
%w[a_id b_id].each do |k|
  r, u = row.call(s["rails"][k]), row.call(s["rust"][k])
  bad += 1 if r != u
  puts "#{(r == u) ? "SAME" : "DIFF"} #{k} rails=#{r} rust=#{u}"
end
jobs = Delayed::Job.where("tag LIKE 'ScheduledPost%'").where("created_at > ?", 10.minutes.ago).count
puts "recent ScheduledPost jobs: #{jobs}"
puts "ROWS: #{bad.zero? ? "equal" : "#{bad} differ"}"

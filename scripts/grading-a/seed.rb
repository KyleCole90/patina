# frozen_string_literal: true

# courses-a's seed (rust/scripts/courses-a/seed_tail3.rb) plus a deleted course
# with an assignment, for grading-a's gate 1. Prints one JSON line.
require "json"
require "stringio"

out = StringIO.new
was = $stdout
$stdout = out
begin
  load Rails.root.join("rust/scripts/courses-a/seed_tail3.rb").to_s
ensure
  $stdout = was
end
s = JSON.parse(out.string.lines.grep(/\A\{/).last)
root = Account.default
teacher = User.find(s["teacher_id"])
gone = root.courses.create!(name: "Gone Course", workflow_state: "available")
gone.enroll_teacher(teacher, enrollment_state: "active")
gone_asg = gone.assignments.create!(title: "Gone", workflow_state: "published")
gone.destroy
s.merge!(gone: gone.id, gone_asg: gone_asg.id)
puts s.to_json

# frozen_string_literal: true

# Gate 1 fixture for GetEducatorContentQuality: a teacher and a student.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
pids = %w[Teacher Student].map do |n|
  u = User.create!(name: "W12 ECQ #{n}")
  u.pseudonyms.create!(unique_id: "w12_ecq_#{n.downcase}_#{tag}", account: root).id
end
c = Course.create!(name: "W12 ECQ #{tag}", account: root, workflow_state: "available")
c.enroll_teacher(Pseudonym.find(pids[0]).user, enrollment_state: "active")
File.write(ARGV[0], JSON.generate({ teacher_pid: pids[0], student_pid: pids[1] }))

# frozen_string_literal: true
# Gate 1 fixtures for the K-5 subject settings form (homeroom fields):
# per server, a K-5 sub-account with a homeroom and a subject course
# taught by one teacher.
require "json"
root = Account.default
out = {}
%w[rails rust].each do |side|
  sub = root.sub_accounts.create!(name: "K5 #{side} #{rand(10**6)}")
  sub.settings[:enable_as_k5_account] = { value: true } unless ARGV[0] == "plain"
  sub.save!
  t = User.create!(name: "K5Teacher")
  t.pseudonyms.create!(unique_id: "k5t#{rand(10**9)}@example.com", account: root)
  home = Course.create!(name: "K5 Course", account: sub, workflow_state: "available", homeroom_course: true)
  subj = Course.create!(name: "Math", account: sub, workflow_state: "available")
  home.enroll_teacher(t, enrollment_state: "active")
  subj.enroll_teacher(t, enrollment_state: "active")
  out[side] = { course: subj.id, home: home.id, teacher: t.pseudonyms.first.id }
end
puts JSON.generate(out)

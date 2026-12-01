# frozen_string_literal: true
# Gate 1 fixtures: users#show for a user whose enrollments tie on
# [state, type, course name], with heap order unlike id order.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
mk = lambda do |name, key|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "ush_#{key}_#{tag}@example.com", account: Account.default)
  u
end
admin = mk.call("USH Admin", "a")
Account.default.account_users.create!(user: admin)
target = mk.call("USH Target", "t")
other = mk.call("USH Other", "o")
cs = (1..4).map { Account.default.courses.create!(name: "Same Name", workflow_state: "available") }
es = cs.map { |c| c.enroll_student(target, enrollment_state: "active") }
cs[0].enroll_teacher(target, enrollment_state: "active")
es[1].update!(updated_at: Time.now)
es[0].update!(updated_at: Time.now)
cases = [
  ["admin", "GET", "/users/#{target.id}", admin.pseudonym.id, nil],
  ["self", "GET", "/users/#{target.id}", target.pseudonym.id, nil],
  ["other", "GET", "/users/#{target.id}", other.pseudonym.id, nil],
]
puts "FIXTURES=" + JSON.generate(cases:, accept: "text/html")

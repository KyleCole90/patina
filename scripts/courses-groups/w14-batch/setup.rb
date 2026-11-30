# frozen_string_literal: true
# Gate 1 fixtures for PUT /api/v1/accounts/:id/courses with sis ids: per
# server, three courses with sis ids in Account.default, a deleted one, an
# admin and a teacher (who must be refused).
require "json"
root = Account.default
tag = rand(10**8)
admin = User.create!(name: "Batch Admin")
admin.pseudonyms.create!(unique_id: "batchadmin#{tag}@example.com", account: root)
root.account_users.create!(user: admin)
teacher = User.create!(name: "Batch Teacher")
teacher.pseudonyms.create!(unique_id: "batchteacher#{tag}@example.com", account: root)
out = { account: root.id, admin: admin.pseudonyms.first.id, teacher: teacher.pseudonyms.first.id }
%w[rails rust].each do |side|
  cs = (1..4).map { |n| Course.create!(name: "B#{n}", account: root, sis_source_id: "b#{tag}_#{side}_#{n}", workflow_state: "created") }
  cs[3].destroy
  cs[0].enroll_teacher(teacher, enrollment_state: "active")
  out[side] = { sis: cs.map(&:sis_source_id), ids: cs.map(&:id) }
end
puts JSON.generate(out)

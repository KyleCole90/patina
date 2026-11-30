# frozen_string_literal: true
# w14 batch 6: DELETE /api/v1/accounts/:id/users/:user_id (remove_user), as
# users_api_spec's "removing user from account" sets it up, plus refusals.
require Rails.root.join("rust/scripts/accounts/w14_reset.rb").to_s
root = Account.default
admin, pa = w14_user(root, "Ad Min")
root.account_users.create!(user: admin)
mk = lambda do |name, sis|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", sis_user_id: sis)
  u.communication_channels.create!(path: "#{name.downcase}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  [u, p]
end
course = root.courses.create!(name: "C", workflow_state: "available")
stu, ps = mk.call("Student", nil)
course.enroll_student(stu, enrollment_state: "active")
sis, psis = mk.call("Sisstudent", "12345")
course.enroll_student(sis, enrollment_state: "active")
grp, pgrp = mk.call("Grouped", nil)
course.enroll_student(grp, enrollment_state: "active")
course.groups.create!(name: "G").add_user(grp)
other = User.create!(name: "Other", workflow_state: "registered")
po = other.pseudonyms.create!(account: root, unique_id: "other@example.com")
elsewhere = Account.create!(name: "Elsewhere")
far = User.create!(name: "Far", workflow_state: "registered")
far.pseudonyms.create!(account: elsewhere, unique_id: "far@example.com")
self_admin, pself = w14_user(root, "Self Admin")
root.account_users.create!(user: self_admin)
self_admin.preferences[:custom_colors] = { "course_1" => "#ffffff" }
self_admin.preferences[:selected_calendar_contexts] = ["course_1", "user_2"]
self_admin.preferences[:accepted_terms] = Time.utc(2026, 1, 2, 3, 4, 5)
self_admin.preferences[:course_nicknames] = :external
self_admin.save!
puts({ account_id: root.id, admin: pa.id, other: po.id, self_admin: pself.id, u_admin: admin.id, u_stu: stu.id, u_sis: sis.id,
       u_grp: grp.id, u_other: other.id, u_far: far.id, u_self: self_admin.id, course: course.id }.merge(w14_more_ids).to_json)

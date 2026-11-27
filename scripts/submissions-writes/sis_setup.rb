# Seeds canvas_test_$SLOT: SIS-addressed submissions and a site admin for
# annotation_notification.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag, sis: nil)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}", sis_user_id: sis).id]
end
teacher, tp = mk(root, "Tess Teacher", tag)
admin, ap = mk(root, "Ada Admin", tag)
Account.site_admin.account_users.create!(user: admin)
course = root.courses.create!(name: "SIS #{tag}", workflow_state: "available", sis_source_id: "sis-c-#{tag}")
course.enroll_teacher(teacher, enrollment_state: "active")
studs = %w[a b].map do |side|
  s, = mk(root, "Stu #{side}", tag, sis: "sis-u-#{side}-#{tag}")
  course.enroll_student(s, enrollment_state: "active")
  s
end
a = course.assignments.create!(title: "essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
studs.each { |s| a.submit_homework(s, submission_type: "online_text_entry", body: "hi") }
puts({ root: root.id, course: course.id, csis: "sis-c-#{tag}", a: a.id, sa: studs[0].id, sb: studs[1].id,
       usa: "sis-u-a-#{tag}", usb: "sis-u-b-#{tag}", teacher: tp, admin: ap }.to_json)

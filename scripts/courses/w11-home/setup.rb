# frozen_string_literal: true
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

Account.site_admin
root = Account.default
root.manually_created_courses_account

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
student = mk_user(root, "Student User")
outsider = mk_user(root, "Outsider User")

# 1. Student dynamic course (upcoming assignment + ungraded submission)
c_stu = Course.create!(name: "Dynamic Home", course_code: "DYN101", account: root, root_account: root,
                       workflow_state: "available", default_view: "modules")
c_stu.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c_stu.enroll_student(User.find(student[:id]), enrollment_state: "active")
a1 = c_stu.assignments.create!(title: "Upcoming Essay", points_possible: 10, submission_types: "online_text_entry",
                               due_at: 2.days.from_now, workflow_state: "published")
a1.submit_homework(User.find(student[:id]), submission_type: "online_text_entry", body: "My essay")

# 2. Syllabus home view
c_syl = Course.create!(name: "Syllabus Home", course_code: "SYL101", account: root, root_account: root,
                       workflow_state: "available", default_view: "syllabus",
                       syllabus_body: "<p>Course syllabus text</p>", group_weighting_scheme: "percent")
c_syl.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c_syl.enroll_student(User.find(student[:id]), enrollment_state: "active")
c_syl.assignment_groups.create!(name: "Homework", group_weight: 40)
c_syl.assignment_groups.create!(name: "Exams", group_weight: 60)

# 3. Assignments home view
c_asg = Course.create!(name: "Assignments Home", course_code: "ASG101", account: root, root_account: root,
                       workflow_state: "available", default_view: "assignments")
c_asg.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c_asg.enroll_student(User.find(student[:id]), enrollment_state: "active")

# 4. Modules with quizzes_next enabled
c_nq = Course.create!(name: "Quizzes Next Home", course_code: "NQ101", account: root, root_account: root,
                      workflow_state: "available", default_view: "modules")
c_nq.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c_nq.enroll_student(User.find(student[:id]), enrollment_state: "active")
c_nq.enable_feature!(:quizzes_next)

puts({
  users: { admin:, teacher:, student:, outsider: },
  c_stu: c_stu.id,
  c_syl: c_syl.id,
  c_asg: c_asg.id,
  c_nq: c_nq.id,
}.to_json)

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
teacher = User.create!(name: "W11 HomeTeacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "w11_ht@example.com", password: "password123", password_confirmation: "password123", account: root)
student = User.create!(name: "W11 HomeStudent")
student_p = student.pseudonyms.create!(unique_id: "w11_hs@example.com", password: "password123", password_confirmation: "password123", account: root)
observer = User.create!(name: "W11 HomeObserver")
observer_p = observer.pseudonyms.create!(unique_id: "w11_ho@example.com", password: "password123", password_confirmation: "password123", account: root)
outsider = User.create!(name: "W11 Outsider")
outsider_p = outsider.pseudonyms.create!(unique_id: "w11_out@example.com", password: "password123", password_confirmation: "password123", account: root)

# 1. Syllabus home view (with plain syllabus body & weighted groups)
c_syl = root.courses.create!(name: "W11 Syllabus Home", course_code: "SYL101", default_view: "syllabus", syllabus_body: "<p>Welcome to syllabus</p>", group_weighting_scheme: "percent")
c_syl.offer!
c_syl.assignment_groups.create!(name: "Homework", group_weight: 40.0, position: 1)
c_syl.assignment_groups.create!(name: "Exams", group_weight: 60.0, position: 2)
c_syl.enroll_teacher(teacher, enrollment_state: "active")
c_syl.enroll_student(student, enrollment_state: "active")

# 2. Assignments home view
c_asg = root.courses.create!(name: "W11 Assignments Home", course_code: "ASG101", default_view: "assignments")
c_asg.offer!
c_asg.enroll_teacher(teacher, enrollment_state: "active")
c_asg.enroll_student(student, enrollment_state: "active")

# 3. Modules V2 student (no progression yet) + Observer enrollment
root.enable_feature!(:modules_page_rewrite)
c_mod = root.courses.create!(name: "W11 ModV2 Home", course_code: "MOD101", default_view: "modules")
c_mod.enable_feature!(:modules_page_rewrite_student_view)
c_mod.offer!
c_mod.context_modules.create!(name: "Week 1", workflow_state: "active")
c_mod.enroll_teacher(teacher, enrollment_state: "active")
c_mod.enroll_student(student, enrollment_state: "active")
c_mod.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)

# 4. Feed home view for ?for_reload=1 + trailing slash
c_feed = root.courses.create!(name: "W11 Feed Home", course_code: "FED101", default_view: "feed")
c_feed.offer!
c_feed.enroll_teacher(teacher, enrollment_state: "active")

puts({
  c_syl: c_syl.id,
  c_asg: c_asg.id,
  c_mod: c_mod.id,
  c_feed: c_feed.id,
  teacher_p: teacher_p.id,
  student_p: student_p.id,
  observer_p: observer_p.id,
  outsider_p: outsider_p.id,
}.to_json)

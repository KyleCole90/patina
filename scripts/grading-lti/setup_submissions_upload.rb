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
root = Account.default
course = root.courses.create!(name: "SU Course", workflow_state: "available")
teacher = User.create!(name: "SU Teacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "su_teacher@example.com", account: root).id
course.enroll_teacher(teacher, enrollment_state: "active")
student = User.create!(name: "SU <Student> O'Neil")
student_p = student.pseudonyms.create!(unique_id: "su_student@example.com", account: root).id
course.enroll_student(student, enrollment_state: "active")
s2 = User.create!(name: "SU Two")
course.enroll_student(s2, enrollment_state: "active")
asg = ->(t) { course.assignments.create!(title: t, points_possible: 5, submission_types: "online_upload") }
none = asg.("SU None")
queued = asg.("SU Queued & co")
failed = asg.("SU Failed")
done = asg.("SU Done")
done_one = asg.("SU Done One")
mk = lambda do |a, state, results = nil|
  pr = Progress.create!(context: a, tag: "submissions_reupload", user: teacher, workflow_state: state)
  pr.set_results(results) if results
  pr.update_columns(workflow_state: state)
end
mk.(queued, "queued")
mk.(failed, "failed")
mk.(done, "completed", { comments: [
  { attachments: [{ display_name: "a.txt", filename: "a.txt", id: 11 }, { display_name: "b (1).txt", filename: "b.txt", id: 12 }, { display_name: "c.txt", filename: "c.txt", id: 13 }],
    id: 101, submission: { user_id: student.id, user_name: student.name, anonymous_id: "abcde" } },
  { attachments: [{ display_name: "z.txt", filename: "z.txt", id: 14 }], id: 102, submission: { user_id: s2.id, user_name: s2.name, anonymous_id: "fghij" } }
], ignored_files: ["/tmp/x/junk.bin", "/tmp/y/other & stuff.doc"] })
mk.(done_one, "completed", { comments: [
  { attachments: [{ display_name: "only.txt", filename: "orig.txt", id: 21 }], id: 201, submission: { user_id: student.id, user_name: student.name, anonymous_id: "abcde" } }
], ignored_files: ["/one/ignored.txt"] })
puts({ root_id: root.id, course_id: course.id, teacher_p:, student_p:, asgs: [none.id, queued.id, failed.id, done.id, done_one.id] }.to_json)

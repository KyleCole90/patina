# Seeds canvas_test_$SLOT for gate 1 of the wave 8 submissions-writes
# targets: two identical worlds (one per server), printed as JSON.
require "json"
tag = "w8sw#{Time.now.to_i}#{rand(1000)}"
root = Account.default
b = DeveloperKey.default.developer_key_account_bindings.find_or_initialize_by(account: root)
b.update!(workflow_state: "on")
def mk(root, tag, name)
  u = User.create!(name:, short_name: name, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{tag}_#{name}", password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end
out = {}
%w[rails rust].each do |side|
  teacher, ttok = mk(root, tag, "#{side}teach")
  student, stok = mk(root, tag, "#{side}stud")
  outsider, otok = mk(root, tag, "#{side}out")
  c = Course.create!(account: root, name: "W8SW #{side}", workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  posted = c.assignments.create!(title: "posted", points_possible: 10, submission_types: "online_text_entry", due_at: 2.days.from_now)
  posted.submit_homework(student, body: "hello", submission_type: "online_text_entry")
  posted.grade_student(student, grade: 7, grader: teacher)
  manual = c.assignments.create!(title: "manual", points_possible: 10, submission_types: "online_text_entry")
  manual.ensure_post_policy(post_manually: true)
  manual.submit_homework(student, body: "hi", submission_type: "online_text_entry")
  unsub = c.assignments.create!(title: "unsub", points_possible: 10, submission_types: "online_text_entry")
  rubric = c.rubrics.create!(title: "r", data: [{ id: "c1", points: 5, description: "c", ratings: [{ id: "r1", points: 5, description: "full" }] }])
  rubric.associate_with(posted, c, purpose: "grading")
  out[side] = { course: c.id, teacher: teacher.id, student: student.id, posted: posted.id, manual: manual.id, unsub: unsub.id,
                ttok:, stok:, otok:, tlogin: "#{tag}_#{side}teach", slogin: "#{tag}_#{side}stud", ologin: "#{tag}_#{side}out" }
end
puts "SEED#{out.to_json}"

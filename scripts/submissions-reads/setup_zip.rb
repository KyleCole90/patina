# Seeds canvas_test_$SLOT for submissions#index?zip=1 (zip download).
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  tok = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token
  [u, p.id, tok]
end

teacher, pt, tt = mk(root, "Tina Teacher", tag)
student, ps, ts = mk(root, "Sam Student", tag)

course = root.courses.create!(name: "ZipDL #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

def make_asg(course, tag, suffix, student)
  asg = course.assignments.create!(
    title: "ZipAsg #{suffix} #{tag}",
    points_possible: 10,
    submission_types: "online_text_entry",
    workflow_state: "published"
  )
  asg.submit_homework(student, submission_type: "online_text_entry", body: "hello zip")
  asg.id
end

puts({
  course: course.id,
  teacher: { id: teacher.id, p: pt, t: tt },
  student: { id: student.id, p: ps, t: ts },
  asg_r: make_asg(course, tag, "R", student),
  asg_u: make_asg(course, tag, "U", student)
}.to_json)

# frozen_string_literal: true
# Twin courses: syllabus bodies with file links (`syllabus_user_content`).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "syl_#{key}_#{tag}@example.com", account: Account.default)
  u
end
Account.default.enable_feature!(:disable_file_verifiers_in_public_syllabus)
teacher = mk("SYL Teacher", "t", tag)
s1 = mk("SYL Student", "s1", tag)
out = {}
%w[rails rust].each do |side|
  r = {}
  course = Account.default.courses.create!(name: "SYL", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  file = course.attachments.create!(display_name: "text_file.txt", uploaded_data: StringIO.new("hi"), filename: "text_file.txt")
  locked = course.attachments.create!(display_name: "locked.png", uploaded_data: StringIO.new("png"), filename: "locked.png", content_type: "image/png", locked: true)
  course.saving_user = teacher
  course.update!(syllabus_body: <<~HTML)
    <p><a href="/courses/#{course.id}/files/#{file.id}">text_file.txt</a></p>
  HTML
  c2 = Account.default.courses.create!(name: "SYL2", workflow_state: "available")
  c2.enroll_teacher(teacher, enrollment_state: "active")
  c2.enroll_student(s1, enrollment_state: "active")
  f2 = c2.attachments.create!(display_name: "a b.txt", uploaded_data: StringIO.new("x"), filename: "ab.txt")
  l2 = c2.attachments.create!(display_name: "locked.png", uploaded_data: StringIO.new("png"), filename: "locked.png", content_type: "image/png", locked: true)
  c2.saving_user = teacher
  c2.update!(syllabus_body: %(<h2>Week&nbsp;1 &amp; 2</h2><p>See <a href="/courses/#{c2.id}/files/#{f2.id}/download?wrap=1">file</a> and <img src="/courses/#{c2.id}/files/#{l2.id}/preview" alt="x"> and <a href="/courses/#{c2.id}/assignments">assignments</a> and <a href="/courses/#{c2.id}/files/999999999">gone</a>.</p><ul><li>one</li></ul>))
  out[side] = { course: course.id, file: file.id, locked: locked.id, c2: c2.id, f2: f2.id, l2: l2.id,
                teacher: teacher.pseudonym.id, s1: s1.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)

# frozen_string_literal: true
# Fixture for files#show HTML: the 404 page and the unsandboxed iframe (wave 14).
require "json"
account = Account.default
account.enable_feature!(:disable_iframe_sandbox_file_show)
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
course = Course.create!(name: "FS14 Course", account:)
course.offer!
other_course = Course.create!(name: "FS14 Other", account:)
other_course.offer!
teacher, teacher_p = mk("FS14 Teacher")
student, student_p = mk("FS14 Student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
html = course.attachments.create!(uploaded_data: StringIO.new("<p>hi</p>"), filename: "page.html", content_type: "text/html")
txt = course.attachments.create!(uploaded_data: StringIO.new("plain"), filename: "notes.txt", content_type: "text/plain")
foreign = other_course.attachments.create!(uploaded_data: StringIO.new("x"), filename: "x.txt", content_type: "text/plain")
pages = [
  ["html unsandboxed teacher", "/courses/#{course.id}/files/#{html.id}?fd_cookie_set=1", "teacher", 200],
  ["text unsandboxed student", "/courses/#{course.id}/files/#{txt.id}?fd_cookie_set=1", "student", 200],
  ["missing file teacher", "/courses/#{course.id}/files/999999999", "teacher", 404],
  ["missing file student", "/courses/#{course.id}/files/999999998", "student", 404],
  ["other course's file", "/courses/#{course.id}/files/#{foreign.id}", "teacher", 404],
  ["missing course", "/courses/999999997/files/#{txt.id}", "teacher", 404],
]
puts({ teacher_p: teacher_p.id, student_p: student_p.id, pages: }.to_json)

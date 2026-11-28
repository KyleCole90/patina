# frozen_string_literal: true
# Fixture for files#show HTML parity (wave 12).
require "json"
account = Account.default
course = Course.create!(name: "FS Course", account:)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("FS Teacher")
student, student_p = mk("FS Student")
_out, outsider_p = mk("FS Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
folder = Folder.root_folders(course).first
mk_file = ->(ctx, name, ct, data, **o) { Attachment.create!(context: ctx, filename: name, display_name: name, content_type: ct, uploaded_data: StringIO.new(data), folder: (ctx == course ? folder : nil), **o) }
html = mk_file.call(course, "test.html", "text/html", "<p>hi</p>")
img = mk_file.call(course, "pic.png", "image/png", "\x89PNG\r\n\x1a\nxx")
txt = mk_file.call(course, "notes.txt", "text/plain", "plain")
doc = mk_file.call(course, "paper.pdf", "application/pdf", "%PDF-1.4")
locked = mk_file.call(course, "later.txt", "text/plain", "x", locked: true)
ufile = mk_file.call(student, "mine.txt", "text/plain", "mine")
c = course.id
pages = [
  ["html teacher", "/courses/#{c}/files/#{html.id}", "teacher", 200],
  ["image student", "/courses/#{c}/files/#{img.id}", "student", 200],
  ["text student", "/courses/#{c}/files/#{txt.id}", "student", 200],
  ["pdf teacher", "/courses/#{c}/files/#{doc.id}", "teacher", 200],
  ["locked student", "/courses/#{c}/files/#{locked.id}", "student", 403],
  ["locked teacher", "/courses/#{c}/files/#{locked.id}", "teacher", 200],
  ["outsider refused", "/courses/#{c}/files/#{txt.id}", "outsider", 401],
  ["anon refused", "/courses/#{c}/files/#{txt.id}", nil, 302],
  ["user file own", "/users/#{student.id}/files/#{ufile.id}", "student", 200],
  ["user file teacher refused", "/users/#{student.id}/files/#{ufile.id}", "teacher", 401],
  ["missing file", "/courses/#{c}/files/999999999", "teacher", 404],
]
previews = [
  ["preview image teacher", "/courses/#{c}/files/#{img.id}/file_preview", "teacher"],
  ["preview image student", "/courses/#{c}/files/#{img.id}/file_preview", "student"],
  ["preview image outsider", "/courses/#{c}/files/#{img.id}/file_preview", "outsider"],
]
puts({ teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id, pages:, previews: }.to_json)

# frozen_string_literal: true
# Fixture for the safe files domain flow (sf_verifier) parity (wave 13).
require "json"
account = Account.default
course = Course.create!(name: "SF Course", account:)
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("SF Teacher")
student, student_p = mk("SF Student")
_o, outsider_p = mk("SF Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
folder = Folder.root_folders(course).first
mk_file = ->(ctx, name, ct, data, **o) { Attachment.create!(context: ctx, filename: name, display_name: name, content_type: ct, uploaded_data: StringIO.new(data), folder: (ctx == course ? folder : nil), **o) }
html = mk_file.call(course, "test.html", "text/html", "<p>hi</p>")
img = mk_file.call(course, "pic.png", "image/png", "\x89PNG\r\n\x1a\nxx")
doc = mk_file.call(course, "paper.pdf", "application/pdf", "%PDF-1.4")
ufile = mk_file.call(student, "mine.txt", "text/plain", "mine")
c = course.id
locked = mk_file.call(course, "later.pdf", "application/pdf", "%PDF-1.4", locked: true)
h = "127.0.0.1:3000"
fh = "localhost"
reqs = [
  ["download html teacher", "GET", "/courses/#{c}/files/#{html.id}/download", "teacher"],
  ["download pdf frd", "GET", "/courses/#{c}/files/#{doc.id}/download?download_frd=1", "teacher"],
  ["download pdf student", "GET", "/courses/#{c}/files/#{doc.id}/download", "student"],
  ["download image inline", "GET", "/courses/#{c}/files/#{img.id}/download?inline=1", "student"],
  ["download verifier anon", "GET", "/courses/#{c}/files/#{doc.id}/download?verifier=#{doc.uuid}", nil],
  ["download outsider", "GET", "/courses/#{c}/files/#{doc.id}/download", "outsider"],
  ["download locked student", "GET", "/courses/#{c}/files/#{locked.id}/download", "student"],
  ["files id download course file", "GET", "/files/#{doc.id}/download?download_frd=1", "teacher"],
  ["files id download own file", "GET", "/files/#{ufile.id}/download", "student"],
  ["user file download", "GET", "/users/#{student.id}/files/#{ufile.id}/download?download_frd=1", "student"],
  ["show html teacher", "GET", "/courses/#{c}/files/#{html.id}", "teacher"],
  ["show html query", "GET", "/courses/#{c}/files/#{html.id}?foo=bar", "student"],
  ["relative path", "GET", "/courses/#{c}/files/#{html.id}/course%20files/test.html", "teacher"],
  ["relative path case", "GET", "/courses/#{c}/files/#{html.id}/Course%20Files/TEST.html", "teacher"],
  ["relative path on file host", "GET", "/courses/#{c}/files/#{html.id}/course%20files/test.html?download=1&inline=1", "teacher", fh],
  ["relative pdf on file host", "GET", "/courses/#{c}/files/#{doc.id}/course%20files/paper.pdf?download_frd=1", "student", fh],
  ["download on file host", "GET", "/courses/#{c}/files/#{doc.id}/download?download_frd=1", "teacher", fh],
  ["garbage sf_verifier on file host", "GET", "/courses/#{c}/files/#{doc.id}/download?download_frd=1&sf_verifier=abc.def.ghi", "teacher", fh],
  ["follow pdf", "FOLLOW", "/courses/#{c}/files/#{doc.id}/download?download_frd=1", "teacher"],
  ["follow html", "FOLLOW", "/courses/#{c}/files/#{html.id}/download", "teacher"],
  ["follow show html", "FOLLOW", "/courses/#{c}/files/#{html.id}", "teacher"],
  ["follow own user file", "FOLLOW", "/files/#{ufile.id}/download", "student"],
]
puts({ reqs:, teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id, course: c, html: html.id, img: img.id, doc: doc.id, ufile: ufile.id, student: student.id, teacher: teacher.id }.to_json)

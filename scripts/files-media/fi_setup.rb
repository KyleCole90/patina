# frozen_string_literal: true
# Fixture for course files#show HTML inline content pages (wave 13).
require "json"
course = Course.create!(name: "FI Course", account: Account.default)
course.offer!
t = User.create!(name: "FI Teacher")
tp = t.pseudonyms.create!(unique_id: "fi_#{SecureRandom.hex(4)}@example.com", account: Account.default)
course.enroll_teacher(t, enrollment_state: "active")
folder = Folder.root_folders(course).first
html = Attachment.create!(context: course, filename: "test.html", display_name: "test.html", content_type: "text/html", uploaded_data: StringIO.new("<p>hi</p>"), folder:)
txt = Attachment.create!(context: course, filename: "n.txt", display_name: "n.txt", content_type: "text/plain", uploaded_data: StringIO.new("x"), folder:)
c = course.id
pages = [
  ["html redirect", "/courses/#{c}/files/#{html.id}", "teacher", 302],
  ["html cookie set", "/courses/#{c}/files/#{html.id}?fd_cookie_set=1", "teacher", 200],
  ["text cookie set", "/courses/#{c}/files/#{txt.id}?fd_cookie_set=1", "teacher", 200],
]
puts({ teacher_p: tp.id, pages: }.to_json)

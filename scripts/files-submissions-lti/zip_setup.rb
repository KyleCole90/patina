# frozen_string_literal: true
# Fixture for gradebooks#submissions_zip_upload with an attachment_id (wave 15).
# One assignment and one teacher-owned zip per server, so the rows each
# server writes can be compared.
require "json"
account = Account.default
course = Course.create!(name: "Zip Course", account:)
course.offer!
pw = "asdfasdf1234"
teacher = User.create!(name: "Zip Teacher")
tp = teacher.pseudonyms.create!(unique_id: "zipt_#{SecureRandom.hex(4)}@example.com", account:, password: pw, password_confirmation: pw)
student = User.create!(name: "Zip Student")
sp = student.pseudonyms.create!(unique_id: "zips_#{SecureRandom.hex(4)}@example.com", account:, password: pw, password_confirmation: pw)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
zip = Rails.root.join("spec/fixtures/files/submissions.zip").to_s
upload = ->(name) { Rack::Test::UploadedFile.new(zip, "application/zip", true, original_filename: name) }
out = { teacher: tp.unique_id, student: sp.unique_id, course: course.id }
%w[rails rust].each do |side|
  a = course.assignments.create!(title: "Zip #{side}", submission_types: "online_upload", points_possible: 10)
  att = teacher.attachments.create!(uploaded_data: upload.("submissions.zip"))
  att2 = teacher.attachments.create!(uploaded_data: upload.("submissions.zip"))
  out[side] = { asg: a.id, att: att.id, att2: att2.id }
end
out[:foreign_att] = student.attachments.create!(uploaded_data: upload.("s.zip")).id
puts out.to_json

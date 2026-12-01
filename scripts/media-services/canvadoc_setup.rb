# frozen_string_literal: true
# Fixture for POST /api/v1/canvadoc_session (w16 media-services): assignments_spec's
# student annotation assignment, with twin students so Rails and Rust each create a
# draft annotation context.
require "json"
tag = SecureRandom.hex(4)
c = Course.create!(name: "MS16 annot", account: Account.default)
c.offer!
t = User.create!(name: "MS16 annot teacher")
t.pseudonyms.create!(unique_id: "ms16at_#{tag}@example.com", account: Account.default)
c.enroll_teacher(t, enrollment_state: "active")
att = c.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4"), filename: "doc.pdf", content_type: "application/pdf")
a = c.assignments.create!(name: "Student Annotation", submission_types: "student_annotation,online_text_entry",
                          annotatable_attachment_id: att.id, workflow_state: "published")
limited = c.assignments.create!(name: "One attempt", submission_types: "student_annotation",
                                annotatable_attachment_id: att.id, workflow_state: "published", allowed_attempts: 1)
out = { teacher_token: t.access_tokens.create!(purpose: "ms16").full_token }
%w[a b].each do |k|
  u = User.create!(name: "MS16 annot #{k}")
  u.pseudonyms.create!(unique_id: "ms16a#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(u, enrollment_state: "active")
  out["token_#{k}"] = u.access_tokens.create!(purpose: "ms16").full_token
  out["sub_#{k}"] = a.submissions.find_by(user: u).id
  ls = limited.submissions.find_by(user: u)
  ls.update_columns(attempt: 1)
  out["limited_#{k}"] = ls.id
end
puts out.to_json

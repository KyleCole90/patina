# frozen_string_literal: true
# Fixture for submissions/previews#show with Canvadocs on (w16 media-tail):
# assignments_submissions_student_spec's "shows preview link after submitting a canvadocable
# file type". Twins a (Rails) and b (Rust). canvadoc_cleanup.rb turns the plugin off again.
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: "canvadocs").delete_all
PluginSetting.create!(name: "canvadocs", settings: { "api_key" => "blahblahblahblahblah", "base_url" => "http://example.com", "disabled" => false })
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 cdoc #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 cdoc teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16d#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "MT16 cdoc student #{k}")
  s.pseudonyms.create!(unique_id: "mt16ds#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")
  a = c.assignments.create!(name: "Upload", submission_types: "online_upload", workflow_state: "published")
  pdf = s.attachments.create!(uploaded_data: StringIO.new("%PDF-1.4"), filename: "doc.pdf", content_type: "application/pdf")
  txt = s.attachments.create!(uploaded_data: StringIO.new("<p>x</p>"), filename: "page.html", content_type: "text/html")
  sub = a.submit_homework(s, submission_type: "online_upload", attachments: [pdf, txt])
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}_p"] = s.pseudonyms.first.id
  out["teacher_#{k}"] = t.id
  out["student_#{k}"] = s.id
  out["course_#{k}"] = c.id
  out["asg_#{k}"] = a.id
  out["sub_#{k}"] = sub.id
  out["pdf_#{k}"] = pdf.id
  out["txt_#{k}"] = txt.id
end
puts out.to_json

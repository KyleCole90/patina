# frozen_string_literal: true
# Fixture for Turnitin resubmit: online_upload (turnitinable + non-turnitinable),
# VeriCite, and LTI outcome_response (w16 routes-media-conf).
require "json"
tag = SecureRandom.hex(4)
PluginSetting.where(name: "vericite").delete_all
if ENV["VERICITE"] == "1"
  PluginSetting.create!(name: "vericite", settings: { account_id: "vc", shared_secret: "vcsecret", service_url: "https://vc.example.com" })
end
out = {}
%w[a b].each do |k|
  acc = Account.default.sub_accounts.create!(name: "RMC TII #{k} #{tag}")
  acc.turnitin_account_id = "12345"
  acc.turnitin_shared_secret = "secret"
  acc.settings[:enable_turnitin] = true
  acc.save!

  c = Course.create!(name: "RMC TII #{k}", account: acc)
  c.offer!
  t = User.create!(name: "RMC TII teacher #{k}")
  t.pseudonyms.create!(unique_id: "rmctiit#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "RMC TII student #{k}")
  s.pseudonyms.create!(unique_id: "rmctiis#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")

  # 1. File upload assignment with 1 PDF (turnitinable) + 1 PNG (not turnitinable)
  a_up = c.assignments.create!(title: "Upload #{k}", submission_types: "online_upload", turnitin_enabled: true, vericite_enabled: true, workflow_state: "published")
  pdf = Attachment.create!(context: a_up, filename: "essay.pdf", display_name: "essay.pdf", content_type: "application/pdf", uploaded_data: StringIO.new("%PDF-1.4"))
  png = Attachment.create!(context: a_up, filename: "pic.png", display_name: "pic.png", content_type: "image/png", uploaded_data: StringIO.new("\x89PNG"))
  sub_up = a_up.submit_homework(s, submission_type: "online_upload", attachments: [pdf, png])
  sub_up.update_column(:turnitin_data, { status: "error", "attachment_#{pdf.id}" => { status: "error", error_code: 42 } })

  # 2. LTI outcome_response assignment with ContextExternalTool
  a_lti = c.assignments.create!(title: "LTI #{k}", submission_types: "online_upload", turnitin_enabled: true, workflow_state: "published")
  tool = c.context_external_tools.create!(name: "TII Tool #{k}", consumer_key: "k", shared_secret: "s", url: "https://tii.example.com/launch")
  a_lti.create_external_tool_tag!(content: tool, url: tool.url)
  sub_lti = a_lti.submit_homework(s, submission_type: "online_text_entry", body: "hello lti")
  sub_lti.update_column(:turnitin_data, { "attachment_99" => { status: "error", outcome_response: { "sourcedid" => "abc", "score" => 10 } } })

  out["course_#{k}"] = c.id
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}"] = s.id
  out["asg_up_#{k}"] = a_up.id; out["sub_up_#{k}"] = sub_up.id; out["pdf_#{k}"] = pdf.id; out["png_#{k}"] = png.id
  out["asg_lti_#{k}"] = a_lti.id; out["sub_lti_#{k}"] = sub_lti.id; out["tool_#{k}"] = tool.id
end
puts out.to_json

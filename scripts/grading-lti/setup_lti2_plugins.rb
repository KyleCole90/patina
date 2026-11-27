# frozen_string_literal: true

require "json"
require "securerandom"

root = Account.default
course = Course.create!(account: root, name: "Lti2PluginsGate1", workflow_state: "available", sis_source_id: "sis_lti2_#{SecureRandom.hex(3)}")
course.enable_feature!(:post_grades)

teacher = User.create!(name: "Teacher")
teacher.pseudonyms.create!(account: root, unique_id: "l2p_teacher_#{course.id}@example.com", password: "password", password_confirmation: "password")
course.enroll_teacher(teacher, enrollment_state: "active")

student = User.create!(name: "Student")
student.pseudonyms.create!(account: root, unique_id: "l2p_student_#{course.id}@example.com", password: "password", password_confirmation: "password")
course.enroll_student(student, enrollment_state: "active")

outsider = User.create!(name: "Outsider")
outsider.pseudonyms.create!(account: root, unique_id: "l2p_out_#{course.id}@example.com", password: "password", password_confirmation: "password")

asg = course.assignments.create!(title: "CanvaDoc Asg", points_possible: 10, workflow_state: "published", submission_types: "online_upload")
page = course.wiki_pages.create!(title: "CanvaDoc Page", body: "<p>Hello world</p>", workflow_state: "active")

# Enable grade_export and canvadocs plugins
ge_plugin = Canvas::Plugin.find!("grade_export")
ge = PluginSetting.find_or_initialize_by(name: "grade_export")
ge.settings = ge_plugin.default_settings
ge.disabled = false
ge.save!

cd = PluginSetting.find_or_initialize_by(name: "canvadocs")
cd.settings = { "base_url" => "http://canvadocs.example.com", "api_key" => "test_key" }
cd.disabled = false
cd.save!
Rails.cache.clear
MultiCache.reset

# Create an LTI 2 MessageHandler with post_grades placement (NOT a nav tab!)
pf = Lti::ProductFamily.create!(
  vendor_code: "pg_v_#{SecureRandom.hex(3)}",
  product_code: "pg_p_#{SecureRandom.hex(3)}",
  vendor_name: "Acme",
  root_account: root
)
tp = Lti::ToolProxy.create!(
  context: root,
  guid: SecureRandom.uuid,
  shared_secret: "secret",
  product_family: pf,
  product_version: "1",
  workflow_state: "active",
  raw_data: { "proxy" => "v" },
  lti_version: "LTI-2p0"
)
Lti::ToolProxyBinding.create!(tool_proxy: tp, context: root, enabled: true)
rh = Lti::ResourceHandler.create!(resource_type_code: "post_grades_rh", name: "Post Grades LTI2", tool_proxy: tp)
mh = Lti::MessageHandler.create!(
  message_type: "basic-lti-launch-request",
  launch_path: "http://example.com/lti2/post_grades",
  resource_handler: rh,
  capabilities: []
)
Lti::ResourcePlacement.create!(message_handler: mh, placement: "post_grades")

puts JSON.generate(
  root_id: root.id,
  course_id: course.id,
  asg_id: asg.id,
  page_url: page.url,
  teacher_p: teacher.pseudonyms.first.id,
  student_p: student.pseudonyms.first.id,
  outsider_p: outsider.pseudonyms.first.id
)

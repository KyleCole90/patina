# frozen_string_literal: true
# Gate 1 fixture: module modal menu tools on /courses/:id/modules and course home.
require "json"
Account.site_admin.enable_feature!(:create_external_apps_side_tray_overrides)
course = Course.create!(name: "Menu Tools", account: Account.default, default_view: "modules")
course.offer!
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name}_#{SecureRandom.hex(3)}@x.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("mteacher")
student, student_p = mk("mstudent")
outsider, outsider_p = mk("moutsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
m1 = course.context_modules.create!(name: "module1")
a = course.assignments.create!(title: "a1", submission_types: "online_text_entry")
m1.add_item(type: "assignment", id: a.id)
t1 = course.context_external_tools.create!(name: "Index Modal Tool", consumer_key: "k", shared_secret: "s",
                                           url: "http://www.example.com/ims/lti", privacy_level: "public")
t1.module_index_menu_modal = { enabled: true, message_type: "LtiResourceLinkRequest" }
t1.module_index_menu = { enabled: true }
t1.save!
t2 = course.context_external_tools.create!(name: "a Module Modal", consumer_key: "k", shared_secret: "s",
                                           url: "http://www.example.com/lti2", privacy_level: "public",
                                           settings: { "module_menu_modal" => { "message_type" => "LtiResourceLinkRequest", "launch_width" => 500 },
                                                       "module_group_menu" => { "message_type" => "LtiResourceLinkRequest" } })
t2.save!
puts({ course: course.id, module: m1.id, teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id }.to_json)

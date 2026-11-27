# frozen_string_literal: true
require "json"

account = Account.default
teacher = User.create!(name: "T7 Teacher")
t_p = teacher.pseudonyms.create!(unique_id: "t7-teacher@example.com", password: "password", password_confirmation: "password", account: account)
s1 = User.create!(name: "T7 Student")
s1_p = s1.pseudonyms.create!(unique_id: "t7-s1@example.com", password: "password", password_confirmation: "password", account: account)
out = User.create!(name: "T7 Outsider")
o_p = out.pseudonyms.create!(unique_id: "t7-out@example.com", password: "password", password_confirmation: "password", account: account)

course = Course.create!(name: "T7 Writes Course", account: account, root_account: account, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

m1 = course.context_modules.create!(name: "Mod One", position: 1, workflow_state: "active")
m2 = course.context_modules.create!(name: "Mod Two", position: 2, workflow_state: "active")
wp1 = course.wiki_pages.create!(title: "Page One", body: "hello", workflow_state: "active")
wp2 = course.wiki_pages.create!(title: "Page Two", body: "world", workflow_state: "active")
t1 = m1.add_item(type: "wiki_page", id: wp1.id)
t2 = m1.add_item(type: "wiki_page", id: wp2.id)
m1.completion_requirements = [{ id: t1.id, type: "must_mark_done" }, { id: t2.id, type: "must_view" }]
m1.save!
m2.prerequisites = [{ id: m1.id, type: "context_module", name: m1.name }]
m2.save!
t3 = m2.add_item(type: "wiki_page", id: wp2.id)

tool = course.context_external_tools.create!(name: "Tool1", domain: "tool.example.com", url: "https://tool.example.com/launch", consumer_key: "k", shared_secret: "s")
t_tool = m1.add_item(type: "context_external_tool", id: tool.id, url: "https://tool.example.com/launch?a=1", title: "My Tool")
t_tool.publish!

puts({
  course: course.id, m1: m1.id, m2: m2.id, t1: t1.id, t2: t2.id, t3: t3.id, t_tool: t_tool.id,
  s1: s1.id, teacher_pid: t_p.id, student1_pid: s1_p.id, outsider_pid: o_p.id
}.to_json)

# frozen_string_literal: true
# Sets up identical course pairs (A/B standard, HA/HB horizon) to diff
# ContextModulesApiController#create (complex params) and #update.
require "json"

Account.ensure_dummy_root_account
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default
root.settings[:enable_as_lms] = true
root.save!

def mk_user(name, email)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: email, account: Account.default, workflow_state: "active")
  [u, p.id]
end

teacher_a, teacher_a_pid = mk_user("Teacher A", "cma_ta@example.com")
teacher_b, teacher_b_pid = mk_user("Teacher B", "cma_tb@example.com")
student, student_pid = mk_user("Student", "cma_s@example.com")

def build_course(name, root, teacher, student, horizon: false)
  c = root.courses.create!(name:, workflow_state: "available", horizon_course: horizon)
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")

  m1 = c.context_modules.create!(name: "Mod 1", workflow_state: "unpublished")
  m2 = c.context_modules.create!(name: "Mod 2", workflow_state: "active")
  m3 = c.context_modules.create!(name: "Mod 3", workflow_state: "unpublished")

  asg1 = c.assignments.create!(title: "Draft Asg", points_possible: 10, submission_types: "online_text_entry", workflow_state: "unpublished")
  page1 = c.wiki_pages.create!(title: "Draft Page", body: "x", workflow_state: "unpublished")
  m1.add_item(type: "assignment", id: asg1.id)
  m1.add_item(type: "wiki_page", id: page1.id)
  m1.add_item(type: "context_module_sub_header", title: "Sub 1")

  asg_sub = c.assignments.create!(title: "Sub Asg", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  asg_sub.submit_homework(student, body: "done")
  page2 = c.wiki_pages.create!(title: "Pub Page", body: "y", workflow_state: "active")
  m2.add_item(type: "assignment", id: asg_sub.id)
  m2.add_item(type: "wiki_page", id: page2.id)
  t_sub2 = m2.add_item(type: "context_module_sub_header", title: "Sub 2")
  t_sub2.publish!

  hidden_folder = c.folders.create!(name: "hidden", parent_folder: Folder.root_folders(c).first, hidden: true)
  hidden_att = c.attachments.create!(display_name: "secret.txt", filename: "secret.txt", content_type: "text/plain", uploaded_data: StringIO.new("secret"), folder: hidden_folder, file_state: "available")
  m3.add_item(type: "attachment", id: hidden_att.id)

  { course: c.id, m1: m1.id, m2: m2.id, m3: m3.id }
end

a = build_course("CMA A", root, teacher_a, student)
b = build_course("CMA B", root, teacher_b, student)
ha = build_course("CMA H A", root, teacher_a, student, horizon: true)
hb = build_course("CMA H B", root, teacher_b, student, horizon: true)

puts({
  teacher_a_pid:, teacher_b_pid:, student_pid:,
  a:, b:, ha:, hb:
}.to_json)

# frozen_string_literal: true
# Sets up two identical courses (A for Rails, B for Rust) to diff
# ContextModuleItemsApiController#create, #update, and POST .../done.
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

teacher_a, teacher_a_pid = mk_user("Teacher A", "mia_ta@example.com")
teacher_b, teacher_b_pid = mk_user("Teacher B", "mia_tb@example.com")
student, student_pid = mk_user("Student", "mia_s@example.com")
outsider, outsider_pid = mk_user("Outsider", "mia_o@example.com")

def build_course(name, root, teacher, student)
  c = root.courses.create!(name:, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")

  m1 = c.context_modules.create!(name: "Mod 1", workflow_state: "active")
  m2 = c.context_modules.create!(name: "Mod 2", workflow_state: "active")

  asg1 = c.assignments.create!(title: "Asg 1", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  asg2 = c.assignments.create!(title: "Asg 2", points_possible: 10, submission_types: "online_text_entry", workflow_state: "unpublished")
  asg3 = c.assignments.create!(title: "Asg 3", points_possible: 5, submission_types: "online_text_entry", workflow_state: "published")
  asg_sub = c.assignments.create!(title: "Asg Sub", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  asg_sub.submit_homework(student, body: "hello")

  page1 = c.wiki_pages.create!(title: "Page One", body: "body", workflow_state: "active")
  page2 = c.wiki_pages.create!(title: "Page Two", body: "body2", workflow_state: "active")
  page_del = c.wiki_pages.create!(title: "Deleted Page", body: "gone")
  page_del.update!(workflow_state: "deleted")

  att1 = c.attachments.create!(display_name: "doc.txt", filename: "doc.txt", content_type: "text/plain", uploaded_data: StringIO.new("doc"), file_state: "available")
  quiz1 = c.quizzes.create!(title: "Quiz One", workflow_state: "available", quiz_type: "assignment", points_possible: 5)

  t_asg = m1.add_item(type: "assignment", id: asg1.id)
  t_sub = m1.add_item(type: "context_module_sub_header", title: "Header 1")
  t_url = m1.add_item(type: "external_url", title: "Link 1", url: "https://example.com/one", new_tab: "0")
  t_page = m1.add_item(type: "wiki_page", id: page1.id)
  t_asg_sub = m1.add_item(type: "assignment", id: asg_sub.id)

  m1.completion_requirements = {
    t_asg.id => { type: "must_view" },
    t_page.id => { type: "must_mark_done" }
  }
  m1.save!

  t_m2 = m2.add_item(type: "context_module_sub_header", title: "Mod 2 Header")

  {
    course: c.id, m1: m1.id, m2: m2.id,
    asg1: asg1.id, asg2: asg2.id, asg3: asg3.id, asg_sub: asg_sub.id,
    page1: page1.id, page1_url: page1.url,
    page2: page2.id, page2_url: page2.url,
    page_del_url: page_del.url,
    att1: att1.id, quiz1: quiz1.id,
    t_asg: t_asg.id, t_sub: t_sub.id, t_url: t_url.id, t_page: t_page.id,
    t_asg_sub: t_asg_sub.id, t_m2: t_m2.id
  }
end

a = build_course("MIA A", root, teacher_a, student)
b = build_course("MIA B", root, teacher_b, student)

puts({
  teacher_a_id: teacher_a.id, teacher_a_pid:,
  teacher_b_id: teacher_b.id, teacher_b_pid:,
  student_id: student.id, student_pid:,
  outsider_pid:,
  a:, b:
}.to_json)

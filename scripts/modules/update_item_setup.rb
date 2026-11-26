# frozen_string_literal: true

# Seeds canvas_test_<slot> for the context_modules#update_item parity diff.
# Two identical courses (A for Rails, B for Rust) + two identical Horizon courses (HA, HB).
require "json"

Account.ensure_dummy_root_account
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
root = Account.default
root.enable_feature!(:horizon_course_setting)

def make_user(name, unique_id, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id:, account: root, workflow_state: "active")
  [u, p.id]
end

teacher_a, teacher_a_pid = make_user("Prof Upd A", "prof_upd_a@example.com", root)
teacher_b, teacher_b_pid = make_user("Prof Upd B", "prof_upd_b@example.com", root)
student, student_pid = make_user("Stud Upd", "stud_upd@example.com", root)

def build_course(name, root, teacher, student, horizon:)
  c = Course.create!(name:, account: root, root_account: root, workflow_state: "available", horizon_course: horizon)
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")

  asg = c.assignments.create!(title: "HW 1", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
  page = c.wiki_pages.create!(title: "Page Alpha", body: "hello", workflow_state: "unpublished")
  quiz = c.quizzes.create!(title: "Quiz Alpha", quiz_type: "assignment")
  disc = c.discussion_topics.create!(title: "Disc Alpha", message: "hi")
  att = Attachment.create!(context: c, filename: "f.txt", display_name: "f.txt", uploaded_data: StringIO.new("data"))
  tool = c.context_external_tools.create!(name: "Tool A", consumer_key: "k", shared_secret: "s", url: "http://tool.example.org/launch")

  m = c.context_modules.create!(name: "Mod 1")
  m2 = c.context_modules.create!(name: "Mod 2")
  t_asg = m.add_item(type: "assignment", id: asg.id)
  t_asg2 = m2.add_item(type: "assignment", id: asg.id)
  t_page = m.add_item(type: "wiki_page", id: page.id)
  t_quiz = m.add_item(type: "quiz", id: quiz.id)
  t_disc = m.add_item(type: "discussion_topic", id: disc.id)
  t_att = m.add_item(type: "attachment", id: att.id)
  t_sub = m.add_item(type: "context_module_sub_header", title: "Sub 1")
  t_url = m.add_item(type: "external_url", title: "Link 1", url: "https://example.com/one", new_tab: "0")
  t_tool = m.add_item(type: "context_external_tool", title: "Tool Link", id: tool.id, url: "http://tool.example.org/a", new_tab: "0")

  {
    course: c.id,
    t_asg: t_asg.id, t_asg2: t_asg2.id, t_page: t_page.id, t_quiz: t_quiz.id,
    t_disc: t_disc.id, t_att: t_att.id, t_sub: t_sub.id, t_url: t_url.id, t_tool: t_tool.id,
    asg: asg.id, page: page.id, quiz: quiz.id, disc: disc.id
  }
end

a = build_course("Upd A", root, teacher_a, student, horizon: false)
b = build_course("Upd B", root, teacher_b, student, horizon: false)
ha = build_course("Upd Horizon A", root, teacher_a, student, horizon: true)
hb = build_course("Upd Horizon B", root, teacher_b, student, horizon: true)

puts({
  teacher_a_id: teacher_a.id, teacher_a_pid:,
  teacher_b_id: teacher_b.id, teacher_b_pid:,
  student_pid:,
  a:, b:, ha:, hb:
}.to_json)

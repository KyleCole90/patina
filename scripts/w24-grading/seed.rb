# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w24-grading gate 1 cases.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
outsider, outsider_p = make_user(root, "Outsider One")
fr, fr_p = make_user(root, "French Teacher")
fr.update!(locale: "fr")
fradmin, fradmin_p = make_user(root, "French Admin")
fradmin.update!(locale: "fr")
root.account_users.create!(user: fradmin)

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_teacher(fr, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

# module external tool items
tool = course.context_external_tools.create!(name: "Tool", consumer_key: "k", shared_secret: "s",
                                              url: "https://tool.example.com/launch", privacy_level: "anonymous")
wide = course.context_external_tools.create!(name: "Wide", consumer_key: "k", shared_secret: "s",
                                              url: "https://wide.example.com/launch", privacy_level: "anonymous",
                                              settings: { assignment_selection: { display_type: "full_width", url: "https://wide.example.com/launch" } })
mod = course.context_modules.create!(name: "Tools")
tool_tag = mod.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Tool item")
wide_tag = mod.add_item(type: "context_external_tool", id: wide.id, url: wide.url, title: "Wide item")
tab_tag = mod.add_item(type: "context_external_tool", id: tool.id, url: tool.url, title: "Tab item", new_tab: true)
mod.publish
ContentTag.where(id: [tool_tag.id, wide_tag.id, tab_tag.id]).update_all(workflow_state: "active")

# rubric association destroy: points that differ, and a second grading association
rubric_data = [{ id: "c1", description: "Crit", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }, { id: "r2", description: "None", points: 0 }] }]
asg = course.assignments.create!(title: "Graded", points_possible: 10, workflow_state: "published")
rubric = Rubric.create!(context: course, title: "Grading Rubric", data: rubric_data, points_possible: 5, user: teacher)
ra = rubric.associate_with(asg, course, purpose: "grading", use_for_grading: true)
Assignment.where(id: asg.id).update_all(points_possible: 10)
other = Rubric.create!(context: course, title: "Other Rubric", data: rubric_data, points_possible: 5, user: teacher)
oa = other.associate_with(course, course, purpose: "bookmark")
RubricAssociation.where(id: oa.id).update_all(association_type: "Assignment", association_id: asg.id, purpose: "grading")

# quiz deletion: the quiz assignment's grading rubric, points differ, and a duplicate grading association
quiz = course.quizzes.create!(title: "Quiz", quiz_type: "assignment", points_possible: 4)
quiz.publish!
qasg = quiz.assignment
qrubric = Rubric.create!(context: course, title: "Quiz Rubric", data: rubric_data, points_possible: 5, user: teacher)
qra = qrubric.associate_with(qasg, course, purpose: "grading", use_for_grading: true)
Assignment.where(id: qasg.id).update_all(points_possible: 4)
qother = Rubric.create!(context: course, title: "Quiz Other", data: rubric_data, points_possible: 5, user: teacher)
qoa = qother.associate_with(course, course, purpose: "bookmark")
RubricAssociation.where(id: qoa.id).update_all(association_type: "Assignment", association_id: qasg.id, purpose: "grading")

# AI rubrics course
ai = root.courses.create!(name: "AI Course", workflow_state: "available")
ai.enroll_teacher(teacher, enrollment_state: "active")
ai.enable_feature!(:enhanced_rubrics)
ai.enable_feature!(:ai_rubrics)
ai_asg = ai.assignments.create!(title: "AI Graded", points_possible: 10, workflow_state: "published", description: "<p>Write</p>")
ai_rubric = Rubric.create!(context: ai, title: "AI Rubric", data: rubric_data, points_possible: 5, user: teacher)
ai_rubric.associate_with(ai, ai, purpose: "bookmark")

# legacy rubric pages in French
legacy = Rubric.create!(context: course, title: "Legacy Rubric", data: rubric_data, points_possible: 5, user: teacher)
legacy.associate_with(course, course, purpose: "bookmark")
acct_rubric = Rubric.create!(context: root, title: "Account Rubric", data: rubric_data, points_possible: 5)
acct_rubric.associate_with(root, root, purpose: "bookmark")

# an eportfolio entry with a URL submission and no screenshot
url_asg = course.assignments.create!(title: "URL", points_possible: 10, submission_types: "online_url", workflow_state: "published")
url_sub = url_asg.submit_homework(student, submission_type: "online_url", url: "https://example.com/work")
portfolio = Eportfolio.create!(user: student, name: "Portfolio", public: true)
category = portfolio.eportfolio_categories.create!(name: "Cat")
entry = portfolio.eportfolio_entries.create!(name: "Entry", eportfolio_category: category)

puts({ root: root.id, site_admin: site_admin.id, course: course.id, ai: ai.id,
       admin: admin.id, admin_p: admin_p.id, teacher: teacher.id, teacher_p: teacher_p.id,
       student: student.id, student_p: student_p.id, outsider: outsider.id, outsider_p: outsider_p.id,
       fr: fr.id, fr_p: fr_p.id, fradmin_p: fradmin_p.id,
       tool_tag: tool_tag.id, wide_tag: wide_tag.id, tab_tag: tab_tag.id,
       asg: asg.id, rubric: rubric.id, ra: ra.id, oa: oa.id, quiz: quiz.id, qra: qra.id,
       ai_asg: ai_asg.id, ai_rubric: ai_rubric.id, legacy: legacy.id, acct_rubric: acct_rubric.id,
       url_sub: url_sub.id, portfolio: portfolio.id, entry: entry.id }.to_json)

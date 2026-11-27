# frozen_string_literal: true

# Seeds setup.rb's fixtures plus HTML-view extras (modules_perf, names that
# need escaping, a locked module) and prints the merged setup JSON.

require "json"
require "stringio"

out = StringIO.new
orig = $stdout
$stdout = out
load File.expand_path("setup.rb", __dir__)
$stdout = orig
s = JSON.parse(out.string.lines.grep(/^\{/).last)

course = Course.find(s["course"])
course.root_account.enable_feature!(:modules_perf)
m_x = course.context_modules.create!(name: "<b>Bold</b> & \"q\" 'a'", position: 30, workflow_state: "active")
t_x = m_x.add_item(type: "external_url", title: "<script>alert(1)</script>", url: "https://example.org/x?a=1&b=<2>")
t_x.publish!
m_lock = course.context_modules.create!(name: "Later Mod", position: 31, workflow_state: "active", unlock_at: 3.days.from_now.change(usec: 0))
t_lock = m_lock.add_item(type: "external_url", title: "Later Link", url: "https://example.org/later")
t_lock.publish!

# A course without selective-release overrides, so students render in Rust.
plain = Course.create!(name: "Plain <i>Course</i>", account: course.root_account, root_account: course.root_account, workflow_state: "available")
plain.enroll_teacher(User.find(s["teacher_id"]), enrollment_state: "active")
plain.enroll_student(User.find(s["student1_id"]), enrollment_state: "active")
pa = plain.assignments.create!(title: "Plain HW <u>", points_possible: 3, workflow_state: "published", submission_types: "online_text_entry")
pu = plain.assignments.create!(title: "Secret Draft", points_possible: 3, workflow_state: "unpublished", submission_types: "online_text_entry")
pw = plain.wiki_pages.create!(title: "Secret Page", body: "x", workflow_state: "unpublished")
pd = plain.discussion_topics.create!(title: "Plain Disc", message: "m", workflow_state: "active")
pq = plain.quizzes.create!(title: "Plain Quiz", workflow_state: "published", points_possible: 1)
pm1 = plain.context_modules.create!(name: "P One & <two>", position: 1, workflow_state: "active", require_sequential_progress: true)
pt_a = pm1.add_item(type: "assignment", id: pa.id)
pm1.add_item(type: "assignment", id: pu.id)
pm1.add_item(type: "wiki_page", id: pw.id)
pm1.add_item(type: "discussion_topic", id: pd.id)
pm1.add_item(type: "quiz", id: pq.id)
pm1.add_item(type: "sub_header", title: "Hidden Header")
pm1.completion_requirements = [{ id: pt_a.id, type: "must_submit" }]
pm1.save!
pm2 = plain.context_modules.create!(name: "P Two", position: 2, workflow_state: "active")
pm2.prerequisites = "module_#{pm1.id}"
pm2.save!
pm2.add_item(type: "external_url", title: "After Link", url: "https://example.org/after").publish!
pm3 = plain.context_modules.create!(name: "P Draft Secret", position: 3, workflow_state: "unpublished")
pm3.add_item(type: "external_url", title: "Draft Secret Link", url: "https://example.org/ds").publish!
pm4 = plain.context_modules.create!(name: "P Later", position: 4, workflow_state: "active", unlock_at: 2.days.from_now.change(usec: 0))
pm4.add_item(type: "external_url", title: "Later Secret", url: "https://example.org/ls").publish!
# A V2 student-view course (modules_page_rewrite_student_view enabled).
v2 = Course.create!(name: "V2 Student Course", account: course.root_account, root_account: course.root_account, workflow_state: "available")
v2.enable_feature!(:modules_page_rewrite_student_view)
v2.enroll_teacher(User.find(s["teacher_id"]), enrollment_state: "active")
v2.enroll_student(User.find(s["student1_id"]), enrollment_state: "active")
v2.enroll_user(User.find(s["observer_id"]), "ObserverEnrollment", enrollment_state: "active")
v2m1 = v2.context_modules.create!(name: "V2 Mod 1", position: 1, workflow_state: "active")
v2a = v2.assignments.create!(title: "V2 HW", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry")
v2m1.add_item(type: "assignment", id: v2a.id)

s.merge!("m_x" => m_x.id, "m_lock" => m_lock.id, "plain" => plain.id,
         "pm" => [pm1.id, pm2.id, pm3.id, pm4.id], "v2" => v2.id)
puts s.to_json

# Runs under `rails runner` (test env) on a slot's DB. Empties it, then
# builds one course with a teacher, two students and an account admin,
# plus content for every page pages.py visits. Prints ids as JSON.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

Time.zone = "UTC"
t0 = Time.zone.parse("2026-12-01 12:00:00")
site_admin = Account.site_admin
root = Account.default
root.update!(name: "Root Account", default_time_zone: "America/Denver")
if ENV["LAYOUT_VARIANT"]
  Setting.set("show_opensource_linkback", "true")
  case ENV.fetch("LAYOUT_VARIANT")
  when "consent"
    root.settings[:onetrust_consent_domain_id] = "layout-test"
    root.save!
    root.enable_feature!(:send_usage_metrics_after_consent)
    root.enable_feature!(:cookie_consent_necessary)
  when "classic"
    root.settings[:enable_usage_metrics] = true
    root.save!
    root.enable_feature!(:send_usage_metrics)
  else
    raise "Unknown layout variant"
  end
end
sub = root.sub_accounts.create!(name: "Sub Account")
term = root.enrollment_terms.create!(name: "Fall", start_at: t0 - 30.days, end_at: t0 + 90.days)

def user(name, root)
  u = User.create!(name:, short_name: name.split.first, sortable_name: name.split.reverse.join(", "))
  u.register!
  u.pseudonyms.create!(unique_id: "#{name.split.first.downcase}@example.com", password: "asdfasdf1234",
                       password_confirmation: "asdfasdf1234", account: root)
  u.communication_channels.create!(path: "#{name.split.first.downcase}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  u
end
teacher = user("Tess Teacher", root)
student = user("Sam Student", root)
student2 = user("Sue Student", root)
admin = user("Ada Admin", root)
siteadmin = user("Sid Siteadmin", root)
root.account_users.create!(user: admin)
site_admin.account_users.create!(user: siteadmin)

course = sub.courses.create!(name: "Biology 101", course_code: "BIO101", enrollment_term: term,
                             start_at: t0 - 20.days, conclude_at: t0 + 80.days)
course.offer!
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(student2, enrollment_state: "active")
other = root.courses.create!(name: "Chemistry 201", course_code: "CHEM201")
other.enroll_teacher(teacher, enrollment_state: "active")

group = course.assignment_groups.create!(name: "Homework")
asg = course.assignments.create!(title: "Lab Report", description: "<p>Write it up</p>", points_possible: 10,
                                 due_at: t0 + 7.days, submission_types: "online_text_entry", assignment_group: group,
                                 workflow_state: "published")
asg2 = course.assignments.create!(title: "Essay", points_possible: 20, due_at: t0 - 2.days,
                                  submission_types: "online_upload", assignment_group: group, workflow_state: "published")
asg.submit_homework(student, body: "my lab", submission_type: "online_text_entry")
asg.grade_student(student2, grade: 8, grader: teacher)

topic = course.discussion_topics.create!(title: "Week 1 Chat", message: "<p>Say hi</p>", user: teacher, workflow_state: "active")
topic.reply_from(user: student, text: "hi all")
ann = course.announcements.create!(title: "Welcome", message: "<p>Welcome to class</p>", user: teacher)
page = course.wiki_pages.create!(title: "Syllabus Notes", body: "<p>notes</p>", workflow_state: "active")
mod = course.context_modules.create!(name: "Unit 1")
mod.add_item(type: "assignment", id: asg.id)
mod.add_item(type: "wiki_page", id: page.id)
quiz = course.quizzes.create!(title: "Pop Quiz", quiz_type: "assignment", points_possible: 5)
quiz.publish!

folder = Folder.root_folders(course).first
att = Attachment.create!(context: course, folder:, uploaded_data: StringIO.new("hello file"),
                         filename: "notes.txt", display_name: "notes.txt", content_type: "text/plain")
uatt = Attachment.create!(context: student, folder: Folder.root_folders(student).first,
                          uploaded_data: StringIO.new("mine"), filename: "mine.txt", content_type: "text/plain")

asg_del = course.assignments.create!(title: "Old Lab", workflow_state: "published")
asg_del.destroy
topic_del = course.discussion_topics.create!(title: "Old Chat", message: "x", user: teacher)
topic_del.destroy
quiz_del = course.quizzes.create!(title: "Old Quiz")
quiz_del.publish!
quiz_del.destroy

ev = course.calendar_events.create!(title: "Field Trip", start_at: t0 + 3.days, end_at: t0 + 3.days + 2.hours)
conv = Conversation.initiate([teacher, student], false)
conv.add_message(teacher, "Please see me after class")

# w32 http-tail: an eportfolio with its default section and page, for the wizard box
ep = Eportfolio.create!(user: student, name: "Student Portfolio")
ep.ensure_defaults

# Both student-view sessions should use the same stored UUID and usage metrics id.
course.student_view_student
root.manually_created_courses_account

puts({ variant: ENV["LAYOUT_VARIANT"], root: root.id, sub: sub.id, site_admin: site_admin.id, course: course.id, other: other.id,
       teacher: teacher.id, student: student.id, student2: student2.id, admin: admin.id, siteadmin: siteadmin.id,
       teacher_p: teacher.pseudonym.id, student_p: student.pseudonym.id, admin_p: admin.pseudonym.id,
       siteadmin_p: siteadmin.pseudonym.id, asg: asg.id, asg2: asg2.id, topic: topic.id, ann: ann.id,
       page: page.url, mod: mod.id, quiz: quiz.id, att: att.id, uatt: uatt.id, ev: ev.id, conv: conv.id,
       group: group.id, term: term.id, asg_del: asg_del.id, topic_del: topic_del.id, quiz_del: quiz_del.id, eportfolio: ep.id }.to_json)

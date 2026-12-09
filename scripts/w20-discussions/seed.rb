# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the w20 discussions gate 1: module-gated
# topic and page (prerequisite module with a min_score quiz, progressions not
# yet evaluated), a front page in a course whose Pages tab is hidden, pages
# whose bodies link files (attachment associations), a horizon root account
# with horizon_block_content_editor on, and an account group with pages.
# Prints one JSON line.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

(Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES + [Quizzes::QuizSubmissionEvent]).each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end
[Quizzes::QuizSubmissionEventPartitioner, SimplyVersioned::Partitioner].each(&:process)

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
root.enable_feature!(:allow_attachment_association_creation)
root.enable_feature!(:file_association_access)
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
_outsider, outsider_p = make_user(root, "Out Sider")

Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(name: "Course One", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  $course = course
end
course = $course
c = course.id

# context_module_spec "progressing before job is run"
quiz = nil
mod1 = mod2 = topic = page = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 1, 0)) do
  quiz = course.quizzes.create!(title: "new quiz", shuffle_answers: true)
  quiz.publish!
  mod1 = course.context_modules.create!(name: "some module")
  mod1.require_sequential_progress = true
  mod1.save!
  tag1 = mod1.add_item(type: "quiz", id: quiz.id)
  mod1.completion_requirements = { tag1.id => { type: "min_score", min_score: 1 } }
  mod1.save!
end
Timecop.freeze(Time.utc(2026, 5, 4, 11, 2, 0)) do
  mod2 = course.context_modules.create!(name: "dependant module")
  mod2.prerequisites = "module_#{mod1.id}"
  mod2.save!
  topic = course.discussion_topics.create!(title: "topic", message: '<div id="test_content">yay!</div>')
  mod2.add_item(type: "discussion_topic", id: topic.id)
  page = course.wiki_pages.create!(title: "wiki", body: '<div id="test_content">yay!</div>')
  mod2.add_item(type: "wiki_page", id: page.id)
end
# s2 has completed the quiz (score 1); s1 has not
Timecop.freeze(Time.utc(2026, 5, 4, 11, 3, 0)) do
  qs = quiz.generate_submission(s2)
  Quizzes::SubmissionGrader.new(qs).grade_submission
  qs.workflow_state = "complete"
  qs.manually_scored = true
  qs.kept_score = 1
  qs.save!
end

# attachment associations (wiki_pages_api_controller_spec "attachment associations")
att1 = att2 = nil
aa_page = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 4, 0)) do
  mk = lambda do |name|
    Attachment.create!(context: course, filename: name, display_name: name,
                       uploaded_data: Rack::Test::UploadedFile.new(Tempfile.new(["f", ".txt"]).tap { |f| f.write("hello #{name}"); f.flush }.path, "text/plain"))
  end
  att1 = mk.call("doc.txt")
  att2 = mk.call("audio.txt")
  aa_page = course.wiki_pages.build(title: "Placeholder", body: "<p>Here is a link to a file: <a href=\"/courses/#{c}/files/#{att1.id}/download\">doc.doc</a></p>")
  aa_page.saving_user = teacher
  aa_page.save!
end
base_html = "<p>Here is a link to a file: <a href=\"/courses/#{c}/files/#{att1.id}/download\">doc.doc</a></p>"
added_html = "<p>Here is a link to a file: <a href=\"/courses/#{c}/files/#{att1.id}/download\">doc.doc</a>, and to the audio: <a href=\"/courses/#{c}/files/#{att2.id}/download\">292.mp3</a></p>"

# front page with the Pages tab hidden
c2 = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 5, 0)) do
  course2 = root.courses.create!(name: "Course Two", workflow_state: "available")
  course2.enroll_teacher(teacher, enrollment_state: "active")
  course2.enroll_student(s1, enrollment_state: "active")
  fp = course2.wiki_pages.create!(title: "Front", body: "<p>front</p>")
  course2.wiki.set_front_page_url!(fp.url)
  course2.update!(tab_configuration: [{ id: Course::TAB_PAGES, hidden: true }])
  c2 = course2.id
end

# horizon root account with the block content editor flag
hz = nil
hz_teacher_p = nil
hz_course = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 6, 0)) do
  hz = Account.create!(name: "Horizon Root")
  hz.settings[:horizon_account] = { value: true }
  hz.save!
  hz.enable_feature!(:horizon_block_content_editor)
  hz_teacher = User.create!(name: "Hz Teacher", workflow_state: "registered")
  hz_teacher_p = hz_teacher.pseudonyms.create!(account: hz, unique_id: "hz.teacher@example.com", password: "password123", password_confirmation: "password123")
  hz_course = hz.courses.create!(name: "Hz Course", workflow_state: "available")
  hz_course.enroll_teacher(hz_teacher, enrollment_state: "active")
  pg = hz_course.wiki_pages.create!(title: "show page", body: "<p>show</p>")
  pg.create_external_content_reference(content_id: "abc-123")
  hz_course.wiki_pages.create!(title: "no ref page", body: "<p>no ref</p>")
end

# account group with pages
grp = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 7, 0)) do
  gc = root.group_categories.create!(name: "Account Cat")
  grp = root.groups.create!(name: "Account Group", group_category: gc)
  grp.add_user(s1, "accepted")
  gp = grp.wiki_pages.create!(title: "ponies", body: "<p>ponies</p>")
  gp.update!(body: "<p>ponies 2</p>")
  grp.wiki.set_front_page_url!(gp.url)
  grp.wiki_pages.create!(title: "later", body: "<p>later</p>", unlock_at: Time.utc(2026, 6, 1))
end

# non-UTC users: REST topic writes and course-group discussion pages
tz_teacher, tz_teacher_p = make_user(root, "Tz Teacher")
tz_teacher.update!(time_zone: "America/Denver")
tz_s, tz_s_p = make_user(root, "Tz Student")
tz_s.update!(time_zone: "America/Denver")
tz_topic = cg = cg_topic = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 5, 0)) do
  course.enroll_teacher(tz_teacher, enrollment_state: "active")
  course.enroll_student(tz_s, enrollment_state: "active")
  tz_topic = course.discussion_topics.create!(title: "tz topic", message: "<p>tz</p>", user: teacher, workflow_state: "active")
  cat = course.group_categories.create!(name: "Projects")
  cg = course.groups.create!(name: "Proj 1", group_category: cat)
  cg.add_user(tz_s, "accepted")
  cg.add_user(s1, "accepted")
  cg_topic = cg.discussion_topics.create!(title: "group topic", message: "<p>g</p>", user: s1, workflow_state: "active")
end

puts({
  root: root.id, course: c, course2: c2, hz_root: hz.id, hz_course: hz_course.id, group: grp.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id, hz_teacher_p: hz_teacher_p.id,
  tz_teacher_p: tz_teacher_p.id, tz_s_p: tz_s_p.id, tz_topic: tz_topic.id, cgroup: cg.id, cg_topic: cg_topic.id,
  topic: topic.id, page: page.url, aa_page: aa_page.url, att1: att1.id, att2: att2.id,
  base_html:, added_html:,
}.to_json)

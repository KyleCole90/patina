# frozen_string_literal: true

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
root.update!(default_time_zone: defined?(ROOT_TZ) ? ROOT_TZ : "UTC")
Account.site_admin.enable_feature!(:disallow_threaded_replies_manage)
root.enable_feature!(:allow_attachment_association_creation)
root.enable_feature!(:file_association_access)
root.enable_feature!(:youtube_overlay)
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
denver, denver_p = make_user(root, "Denver Teacher")
denver.update!(time_zone: "America/Denver")

course = nil
topic = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(name: "Course One", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_teacher(denver, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  course.enable_feature!(:discussion_insights)
end

# 1. materialized views: missing row, blank structure, bad JSON, stale
mv_missing = mv_blank = mv_bad = mv_ok = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 1, 0)) do
  mv_missing = course.discussion_topics.create!(title: "MV Missing", message: "<p>m</p>", user: teacher)
  mv_missing.discussion_entries.create!(message: "<p>e1</p>", user: s1)
  mv_blank = course.discussion_topics.create!(title: "MV Blank", message: "<p>b</p>", user: teacher)
  mv_bad = course.discussion_topics.create!(title: "MV Bad", message: "<p>x</p>", user: teacher)
  mv_ok = course.discussion_topics.create!(title: "MV Ok", message: "<p>ok</p>", user: teacher)
  mv_ok.discussion_entries.create!(message: "<p>e2</p>", user: s1)
  mv_ok.create_materialized_view
end
DiscussionTopic::MaterializedView.where(discussion_topic_id: mv_missing.id).delete_all
DiscussionTopic::MaterializedView.where(discussion_topic_id: mv_blank.id).update_all(json_structure: nil, updated_at: Time.utc(2026, 5, 4, 11, 30))
DiscussionTopic::MaterializedView.where(discussion_topic_id: mv_bad.id).update_all(json_structure: "{bad json", updated_at: Time.utc(2026, 5, 4, 11, 30))

# 2. module items: two must_view items on one topic (+ its group child via root), a must_contribute one
mod_topic = mod_root = nil
grp = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 2, 0)) do
  mod_topic = course.discussion_topics.create!(title: "Module Topic", message: "<p>mt</p>", user: teacher, workflow_state: "active")
  m1 = course.context_modules.create!(name: "M1")
  m2 = course.context_modules.create!(name: "M2")
  t1 = m1.add_item(type: "discussion_topic", id: mod_topic.id)
  t2 = m2.add_item(type: "discussion_topic", id: mod_topic.id)
  m1.update!(completion_requirements: { t1.id => { type: "must_view" } })
  m2.update!(completion_requirements: { t2.id => { type: "must_contribute" } })
  gc = course.group_categories.create!(name: "Project Groups")
  grp = course.groups.create!(name: "G1", group_category: gc)
  grp.add_user(s1)
  grp.add_user(teacher)
  mod_root = course.discussion_topics.create!(title: "Group Root", message: "<p>gr</p>", user: teacher, group_category: gc, workflow_state: "active")
  mod_root.refresh_subtopics
  m3 = course.context_modules.create!(name: "M3")
  t3 = m3.add_item(type: "discussion_topic", id: mod_root.id)
  m3.update!(completion_requirements: { t3.id => { type: "must_contribute" } })
end
child = mod_root.child_topics.find_by(context: grp)
gtopic = Timecop.freeze(Time.utc(2026, 5, 4, 11, 2, 30)) { grp.discussion_topics.create!(title: "Group Own", message: "<p>go</p>", user: teacher) }

# 3. side comment topics for update_discussion_types, insights
side = nil
ins_entry = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 3, 0)) do
  side = course.discussion_topics.create!(title: "Side", message: "<p>s</p>", user: teacher, discussion_type: "side_comment")
  side.update_columns(discussion_type: "side_comment")
  itopic = course.discussion_topics.create!(title: "Insights", message: "<p>i</p>", user: teacher)
  ie = itopic.discussion_entries.create!(message: "<p>student says</p>", user: s1)
  ins = DiscussionTopicInsight.create!(user: teacher, discussion_topic: itopic, workflow_state: "completed")
  ins_entry = ins.entries.create!(discussion_topic: itopic, discussion_entry: ie, discussion_entry_version: ie.discussion_entry_versions.first,
                                  locale: "en", dynamic_content_hash: "h", ai_evaluation: { "relevance_classification" => "relevant" })
  ins_entry = [itopic.id, ins_entry.id]
end

# 4. topics for web destroy / entries
ann = plain = att_topic = gc_topic = nil
del_entry = live_entry = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 4, 0)) do
  ann = course.announcements.create!(title: "Ann One", message: "<p>a</p>", user: teacher)
  plain = course.discussion_topics.create!(title: "Plain", message: "<p>p</p>", user: teacher)
  att = Attachment.create!(context: course, filename: "a.txt", display_name: "a.txt", content_type: "text/plain",
                           uploaded_data: Rack::Test::UploadedFile.new(Tempfile.new(["a", ".txt"]).tap { |f| f.write("a"); f.flush }.path, "text/plain"))
  att_topic = course.discussion_topics.create!(title: "Att Topic", message: "<p>t</p>", user: teacher, attachment: att)
  gc2 = course.group_categories.create!(name: "Empty Cat")
  gc_topic = course.discussion_topics.create!(title: "GC Topic", message: "<p>g</p>", user: teacher, group_category: gc2)
  live_entry = plain.discussion_entries.create!(message: "<p>live</p>", user: s1)
  del_entry = plain.discussion_entries.create!(message: "<p>gone</p>", user: s1)
  del_entry.destroy
end

# 4a. require_initial_post topic: s2's only entry, s2 subscribed explicitly; s1 posted twice
rip = rip_entry = rip_entry1 = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 4, 0)) do
  rip = course.discussion_topics.create!(title: "RIP", message: "<p>r</p>", user: teacher, require_initial_post: true)
  rip_entry = rip.discussion_entries.create!(message: "<p>mine</p>", user: s2)
  rip.subscribe(s2)
  rip_entry1 = rip.discussion_entries.create!(message: "<p>one</p>", user: s1)
  rip.discussion_entries.create!(message: "<p>two</p>", user: s1)
  rip.subscribe(s1)
end

# 4c. a must_contribute topic with s2's entry, and s1's entry on the group child topic
mod2 = mod2_entry = child_entry = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 5, 0)) do
  mod2 = course.discussion_topics.create!(title: "Module Two", message: "<p>m2</p>", user: teacher, workflow_state: "active")
  m4 = course.context_modules.create!(name: "M4")
  t4 = m4.add_item(type: "discussion_topic", id: mod2.id)
  m4.update!(completion_requirements: { t4.id => { type: "must_contribute" } })
  mod2_entry = mod2.discussion_entries.create!(message: "<p>s2 says</p>", user: s2)
  child_entry = child.discussion_entries.create!(message: "<p>in group</p>", user: s1)
end

# 4e. a group root topic (no module item) with a live and a deleted child
gr2 = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 6, 0)) do
  gc3 = course.group_categories.create!(name: "Root Cat")
  ga = course.groups.create!(name: "GA", group_category: gc3)
  gb = course.groups.create!(name: "GB", group_category: gc3)
  ga.add_user(s1)
  gr2 = course.discussion_topics.create!(title: "Root Two", message: "<p>r2</p>", user: teacher, group_category: gc3, workflow_state: "active")
  gr2.refresh_subtopics
  gr2.child_topics.find_by(context: gb).destroy
end

# 4b. a second course with a default due time and grading periods (edit page js_env)
course2 = Course.create!(name: "C2", account: root, workflow_state: "available")
course2.enroll_teacher(teacher, enrollment_state: "active")
course2.default_due_time = "16:00:00"
course2.usage_rights_required = true
course2.save!
gpg = course2.grading_period_groups.create!(title: "GPG", weighted: false)
Timecop.freeze(Time.utc(2026, 5, 4, 11, 4, 0)) do
  gpg.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 6, 30), close_date: Time.utc(2026, 7, 1))
  gpg.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 7, 1), end_date: Time.utc(2026, 12, 30), close_date: Time.utc(2026, 12, 31))
end
c2_topic = course2.discussion_topics.create!(title: "C2 Topic", message: "<p>c</p>", user: teacher)
c2_att = Attachment.create!(context: course2, filename: "b.txt", display_name: "b.txt", content_type: "text/plain",
                            uploaded_data: Rack::Test::UploadedFile.new(Tempfile.new(["b", ".txt"]).tap { |f| f.write("b"); f.flush }.path, "text/plain"))
c2_att_topic = course2.discussion_topics.create!(title: "C2 Att", message: "<p>a</p>", user: teacher, attachment: c2_att)
c2_ann_u = c2_ann_d = c2_ann_web = untitled = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 4, 0)) do
  c2_ann_u = course2.announcements.create!(title: "C2 Ann U", message: "<p>u</p>", user: teacher)
  c2_ann_d = course2.announcements.create!(title: "C2 Ann D", message: "<p>d</p>", user: teacher)
  c2_ann_web = course2.announcements.create!(title: "C2 Ann W", message: "<p>w</p>", user: teacher)
  untitled = course.announcements.create!(title: "x", message: "<p>n</p>", user: teacher)
end
untitled.update_column(:title, nil)
course2.lock_all_announcements = true
course2.save!

# 4d. an unpublished course: a new topic streams to its admins only
course3 = Course.create!(name: "C3", account: root, workflow_state: "claimed")
course3.enroll_teacher(teacher, enrollment_state: "active")
course3.enroll_student(s1, enrollment_state: "active")

# 5. a subaccount for announcements 500s
sub = root.sub_accounts.create!(name: "Sub")
AccountUser.create!(account: root, user: teacher) # admin

flat = flat_parent = side_parent = old = draft = unavailable = group2 = group2_topic = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 10)) do
  flat = course.discussion_topics.create!(title: "Flat", user: teacher)
  flat.update_column(:discussion_type, "flat")
  flat_parent = flat.discussion_entries.create!(message: "2026-05-04T11:12:13 in my time zone", user: s1)
  side_parent = side.discussion_entries.create!(message: "side", user: s1)
  old = course.discussion_topics.create!(title: "Old", user: teacher)
  old.update_column(:created_at, 15.days.ago)
  old.discussion_entries.create!(message: "recent", user: s2)
  draft = course.discussion_topics.create!(title: "Draft", user: teacher, workflow_state: "unpublished")
  unavailable = course3.discussion_topics.create!(title: "Inactive Course", user: teacher)
  group2 = course2.groups.create!(name: "Periods")
  group2.add_user(teacher)
  group2_topic = group2.discussion_topics.create!(title: "GP Topic", user: teacher)
end
course.enable_feature!(:discussion_summary)
def seed_summary(topic, viewer, text, obsolete)
  input = "  Discuss & compare  "
  content = DiscussionTopic::PromptPresenter.new(topic).content_for_summary
  focus = DiscussionTopic::PromptPresenter.focus_for_summary(user_input: input)
  digest = Digest::SHA256.hexdigest({ CONTENT: content, FOCUS: focus }.to_json)
  attrs = { user: viewer, user_input: input, input_tokens: 2, output_tokens: 4, generation_time: 0.2, locale: "en" }
  raw = topic.summaries.create!(**attrs, summary: "Raw", llm_config_version: "raw-V4_A",
                                dynamic_content_hash: obsolete ? "old" : digest)
  topic.summaries.create!(**attrs, parent: raw, summary: text, llm_config_version: "refined-V2_A",
                          dynamic_content_hash: "refined")
end
current = seed_summary(plain, teacher, "Current", false)
stale = seed_summary(mv_ok, teacher, "Obsolete", true)
# Deleted file links use the full display path if no replacement_id is set.
files = Folder.root_folders(course).first
def linked_file(course, folder, name)
  file = Tempfile.new(["link", ".txt"])
  file.write("text")
  file.flush
  Attachment.create!(context: course, folder:, filename: name, display_name: name, content_type: "text/plain",
                     uploaded_data: Rack::Test::UploadedFile.new(file.path, "text/plain"))
end
deleted = linked_file(course, files, "Résumé One.txt")
deleted.update_columns(file_state: "deleted", folder_id: nil, replacement_attachment_id: nil)
encoded = linked_file(course, files, "encoded.txt")
encoded.update_column(:display_name, "résumé%20one.TXT")
sub1 = course.folders.create!(parent_folder: files, name: "Docs", workflow_state: "visible")
sub2 = course.folders.create!(parent_folder: files, name: "Other", workflow_state: "visible")
sub2.update_columns(name: sub1.name, full_name: sub1.full_name)
old_link = linked_file(course, sub1, "doc.txt")
old_link.update_columns(file_state: "deleted", replacement_attachment_id: nil)
linked_file(course, sub2, "doc.txt")
markup = [deleted, old_link].map { |f| %(<a href="/courses/#{course.id}/files/#{f.id}/download">file</a>) }.join
link_topic = course.discussion_topics.create!(title: "Links", message: "<p>links</p>", user: teacher)
link_topic.update_column(:message, markup)
youtube_topics = [
  '<iframe src="https://youtube.com/embed/abc"></iframe>',
  '<iframe src="https://www.youtube-nocookie.com/embed/abc"></iframe>',
  '<a href="https://youtube.com/embed/abc">Link</a>',
  '<p>This page has embedded YouTube content that may display advertisements.</p><iframe src="https://youtube.com/embed/abc"></iframe>'
].map do |message|
  t = course.discussion_topics.create!(title: "Embedded video", user: teacher)
  t.update_column(:message, message)
  t.id
end
graded = DiscussionTopic.create_graded_topic!(course:, title: "Graded topic", user: teacher)
sections_topic = course.discussion_topics.create!(title: "Section topic", user: teacher)
sections_topic.update_column(:is_section_specific, true)
sections_topic.course_sections << course.default_section
deleted_topic = course.discussion_topics.create!(title: "Deleted topic", user: teacher)
deleted_topic.update_column(:workflow_state, "deleted")
deleted_group = grp.discussion_topics.create!(title: "Deleted group", user: teacher)
deleted_group.update_column(:workflow_state, "deleted")
career = root.courses.create!(name: "Career", workflow_state: "available")
career.enroll_teacher(teacher, enrollment_state: "active")
career_topic = career.discussion_topics.create!(title: "Pre-existing", user: teacher)
root.enable_feature!(:horizon_course_setting)
career.update_column(:horizon_course, true)
group_draft = grp.discussion_topics.create!(title: "Draft", user: teacher, workflow_state: "unpublished")
graded_entry = graded.discussion_entries.create!(message: "second student entry", user: s2)
delayed = Timecop.freeze(Time.utc(2026, 5, 4, 11, 20)) do
  course.announcements.create!(title: "Scheduled", message: "Later", user: teacher, workflow_state: "post_delayed", delayed_post_at: Time.utc(2026, 5, 12))
end
course3.enroll_user(s2, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
legacy = root.courses.create!(name: "Legacy", workflow_state: "available")
legacy.update_column(:uuid, nil)
misplaced = legacy.discussion_topics.create!(title: "Course child", user: teacher)
misplaced.update_columns(root_topic_id: mod_root.id, group_category_id: mod_root.group_category_id)
public_course = root.courses.create!(name: "Public", workflow_state: "available", is_public: true)
public_topic = public_course.discussion_topics.create!(title: "Public forum", user: teacher)
public_deleted = public_course.discussion_topics.create!(title: "Deleted forum", user: teacher)
public_deleted.update_column(:workflow_state, "deleted")
future = root.courses.create!(name: "Future", workflow_state: "available")
future.restrict_student_future_view = true
future.start_at = Time.utc(2027, 1, 20)
future.restrict_enrollments_to_course_dates = true
future.save!
future.enroll_student(s1, enrollment_state: "active")
mastery = root.courses.create!(name: "Mastery", workflow_state: "available")
mastery.conditional_release = true
mastery.save!
mastery.enroll_teacher(teacher, enrollment_state: "active")
mastery.enroll_student(s1, enrollment_state: "active")
standard = mastery.grading_standards.create!(title: "Two levels", data: [["Pass", 0.7], ["Fail", 0]])
mastery_topic = DiscussionTopic.create_graded_topic!(course: mastery, title: "Mastery topic", user: teacher)
mastery_topic.assignment.update_column(:grading_standard_id, standard.id)
mastery_topic.assignment.assignment_overrides.create!(set: mastery.default_section, title: "Main section")
puts({
  mastery: mastery.id, mastery_topic: mastery_topic.id,
  future: future.id, public_course: public_course.id, public_topic: public_topic.id, public_deleted: public_deleted.id,
  legacy: legacy.id, misplaced: misplaced.id,
  delayed: delayed.id,
  graded_entry: graded_entry.id, group_draft: group_draft.id,
  graded: graded.id, sections_topic: sections_topic.id, deleted_topic: deleted_topic.id, deleted_group: deleted_group.id,
  youtube_topics:, link_topic: link_topic.id, encoded: encoded.id, career: career.id, career_topic: career_topic.id,
  section: course.default_section.id, other_section: course2.default_section.id,
  current: current.id, stale: stale.id,
  flat: flat.id, flat_parent: flat_parent.id, side_parent: side_parent.id,
  old: old.id, draft: draft.id, unavailable: unavailable.id,
  group2: group2.id, group2_topic: group2_topic.id,
  root: root.id, sub: sub.id, course: course.id, teacher: teacher.id, s1: s1.id, s2: s2.id, denver: denver.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id, denver_p: denver_p.id,
  mv_missing: mv_missing.id, mv_blank: mv_blank.id, mv_bad: mv_bad.id, mv_ok: mv_ok.id,
  mod_topic: mod_topic.id, mod_root: mod_root.id, grp: grp.id, child: child&.id, gtopic: gtopic.id,
  side: side.id, ins_topic: ins_entry[0], ins_entry: ins_entry[1],
  ann: ann.id, plain: plain.id, att_topic: att_topic.id, gc_topic: gc_topic.id,
  live_entry: live_entry.id, del_entry: del_entry.id, course2: course2.id, course3: course3.id, c2_att_topic: c2_att_topic.id, c2_topic: c2_topic.id, c2_ann_u: c2_ann_u.id, c2_ann_d: c2_ann_d.id, c2_ann_web: c2_ann_web.id, untitled: untitled.id, rip: rip.id, rip_entry: rip_entry.id, rip_entry1: rip_entry1.id, mod2: mod2.id, mod2_entry: mod2_entry.id, child_entry: child_entry.id, gr2: gr2.id,
}.to_json)

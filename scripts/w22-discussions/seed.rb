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

puts({
  root: root.id, sub: sub.id, course: course.id, teacher: teacher.id, s1: s1.id, s2: s2.id, denver: denver.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id, denver_p: denver_p.id,
  mv_missing: mv_missing.id, mv_blank: mv_blank.id, mv_bad: mv_bad.id, mv_ok: mv_ok.id,
  mod_topic: mod_topic.id, mod_root: mod_root.id, grp: grp.id, child: child&.id, gtopic: gtopic.id,
  side: side.id, ins_topic: ins_entry[0], ins_entry: ins_entry[1],
  ann: ann.id, plain: plain.id, att_topic: att_topic.id, gc_topic: gc_topic.id,
  live_entry: live_entry.id, del_entry: del_entry.id, course2: course2.id, course3: course3.id, c2_att_topic: c2_att_topic.id, c2_topic: c2_topic.id, c2_ann_u: c2_ann_u.id, c2_ann_d: c2_ann_d.id, c2_ann_web: c2_ann_web.id, untitled: untitled.id, rip: rip.id, rip_entry: rip_entry.id, rip_entry1: rip_entry1.id, mod2: mod2.id, mod2_entry: mod2_entry.id, child_entry: child_entry.id, gr2: gr2.id,
}.to_json)

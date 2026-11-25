# frozen_string_literal: true
# Seeds a discussions test world in the current DB (slot 10) and prints JSON
# with tokens and IDs for rust/scripts/discussions/http_diff.py.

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
if Role.count == 0
  Role.seed_built_in_roles if Role.respond_to?(:seed_built_in_roles)
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
root.settings[:can_add_pronouns] = true
root.save!

def make_user(root, name, email, pronouns: nil)
  u = User.create!(name: name, short_name: name, sortable_name: name, pronouns: pronouns)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "disc_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token, p.id]
end

admin, admin_tok, admin_pid = make_user(root, "Disc Admin", "disc_admin@example.com")
root.account_users.create!(user: admin)
teacher, teacher_tok, teacher_pid = make_user(root, "Disc Teacher", "disc_teacher@example.com", pronouns: "she_her")
student1, student1_tok, student1_pid = make_user(root, "Disc Student One", "disc_student1@example.com", pronouns: "they_them")
student2, student2_tok, _ = make_user(root, "Disc Student Two", "disc_student2@example.com")
observer, observer_tok, _ = make_user(root, "Disc Observer", "disc_observer@example.com")
outsider, outsider_tok, _ = make_user(root, "Disc Outsider", "disc_outsider@example.com")

course = Course.create!(name: "Discussions 101", account: root, workflow_state: "available")
sec1 = course.course_sections.create!(name: "Section A")
sec2 = course.course_sections.create!(name: "Section B")
course.enroll_teacher(teacher, enrollment_state: "active", section: sec1)
course.enroll_student(student1, enrollment_state: "active", section: sec1)
course.enroll_student(student2, enrollment_state: "active", section: sec2)
obs_enr = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", section: sec1)
obs_enr.update!(associated_user: student1)

gc = course.group_categories.create!(name: "Study Groups")
group = gc.groups.create!(name: "Team Alpha", context: course)
group.add_user(student1)

# Topics
t_plain = course.discussion_topics.create!(
  title: "Plain Topic",
  message: "<p>Hello class</p>",
  user: teacher,
  discussion_type: "threaded",
  pinned: true,
  position: 1,
  allow_rating: true
)
e1 = t_plain.reply_from(user: teacher, text: "<p>First root entry</p>")
e1_r1 = t_plain.reply_from(user: student1, text: "<p>First reply</p>", parent: e1)
e2 = t_plain.reply_from(user: student2, text: "<p>Second root entry</p>")
e_del = t_plain.reply_from(user: student1, text: "<p>Deleted entry</p>")
e_del.update!(workflow_state: "deleted", editor: teacher)
t_plain.change_read_state("read", teacher)
t_plain.change_read_state("read", student1)
e1.change_read_state("read", student1)
e1.change_rating(1, teacher)

t_req = course.discussion_topics.create!(
  title: "Initial Post Required",
  message: "Post before reading",
  user: teacher,
  discussion_type: "threaded",
  require_initial_post: true,
  allow_rating: true,
  only_graders_can_rate: true
)
t_req.reply_from(user: student1, text: "Student 1 initial post")

t_delayed = course.discussion_topics.create!(
  title: "Future Delayed",
  message: "Hidden until future",
  user: teacher,
  delayed_post_at: now + 3 * 86_400
)

t_locked = course.discussion_topics.create!(
  title: "Manually Locked",
  message: "No more replies",
  user: teacher,
  locked: true
)

t_unpub = course.discussion_topics.create!(
  title: "Unpublished Draft",
  message: "Teacher draft",
  user: teacher,
  workflow_state: "unpublished"
)

t_graded = course.discussion_topics.create!(
  title: "Graded Discussion",
  message: "<p>Graded prompt</p>",
  user: teacher,
  discussion_type: "threaded"
)
asg = course.assignments.create!(
  title: "Graded Discussion",
  points_possible: 10,
  submission_types: "discussion_topic",
  workflow_state: "published",
  due_at: now + 5 * 86_400
)
t_graded.update!(assignment: asg)

t_group_root = course.discussion_topics.create!(
  title: "Group Discussion",
  message: "Discuss in teams",
  user: teacher,
  group_category: gc
)
t_group_child = t_group_root.child_topics.find_by!(context: group)
t_group_child.reply_from(user: student1, text: "Group team reply")

t_group_own = group.discussion_topics.create!(
  title: "Group Standalone",
  message: "Standalone group topic",
  user: student1
)

# Section-specific ungraded topic (tests ungraded_discussion_overrides)
t_sec = course.discussion_topics.create!(
  title: "Section A Discussion",
  message: "<p>Section A only</p>",
  user: teacher,
  is_section_specific: true,
  course_sections: [sec1]
)

# Module-locked topic (tests module lock_info + exclude_context_module_locked_topics)
t_mod_locked = course.discussion_topics.create!(
  title: "Module Locked Topic",
  message: "<p>Locked by module</p>",
  user: teacher
)
mod_future = course.context_modules.create!(
  name: "Future Module",
  workflow_state: "active",
  unlock_at: now + 7 * 86_400
)
mod_future.add_item(type: "discussion_topic", id: t_mod_locked.id)

# Paired topics for update and duplicate parity
t_upd_rails = course.discussion_topics.create!(
  title: "Update Parity Topic",
  message: "<p>Original</p>",
  user: teacher,
  workflow_state: "unpublished",
  anonymous_state: "full_anonymity"
)
t_upd_rust = course.discussion_topics.create!(
  title: "Update Parity Topic",
  message: "<p>Original</p>",
  user: teacher,
  workflow_state: "unpublished",
  anonymous_state: "full_anonymity"
)
t_dup_rails = course.discussion_topics.create!(
  title: "Dup Source Rails",
  message: "<p>Copy me</p>",
  user: teacher,
  workflow_state: "unpublished",
  anonymous_state: "full_anonymity",
  is_section_specific: true,
  course_sections: [sec1]
)
t_dup_rust = course.discussion_topics.create!(
  title: "Dup Source Rust",
  message: "<p>Copy me</p>",
  user: teacher,
  workflow_state: "unpublished",
  anonymous_state: "full_anonymity",
  is_section_specific: true,
  course_sections: [sec1]
)

# Announcements
a_gen = course.announcements.create!(
  title: "General Announcement",
  message: "<p>Welcome everyone</p>",
  user: teacher,
  posted_at: now - 86_400,
  position: 1
)
a_sec = course.announcements.create!(
  title: "Section A Announcement",
  message: "Only for section A",
  user: teacher,
  posted_at: now - 2 * 86_400,
  position: 2
)
a_sec.is_section_specific = true
a_sec.course_sections = [sec1]
a_sec.save!

a_future = course.announcements.create!(
  title: "Future Announcement",
  message: "Next week",
  user: teacher,
  delayed_post_at: now + 5 * 86_400,
  position: 3
)

# Two identical section-specific announcements with stream_items + planner_overrides
# for destroy write-parity (Rails deletes a_del_rails; Rust deletes a_del_rust).
a_del_rails = course.announcements.create!(
  title: "Delete Parity Announcement",
  message: "Will be deleted by parity test",
  user: teacher,
  posted_at: now - 3600,
  is_section_specific: true,
  course_sections: [sec1]
)
a_del_rust = course.announcements.create!(
  title: "Delete Parity Announcement",
  message: "Will be deleted by parity test",
  user: teacher,
  posted_at: now - 3600,
  is_section_specific: true,
  course_sections: [sec1]
)
[a_del_rails, a_del_rust].each do |ann|
  StreamItem.generate_all(ann, [teacher.id, student1.id]) unless ann.stream_item
  PlannerOverride.create!(user: student1, plannable: ann, marked_complete: true)
end

# External feeds
ef_course = course.external_feeds.create!(
  user: teacher,
  url: "https://example.org/course-feed.xml",
  verbosity: "full"
)
ef_group = group.external_feeds.create!(
  user: student1,
  url: "https://example.org/group-feed.xml",
  verbosity: "truncate"
)

# Extra entries for update/destroy parity on t_plain
e_upd_rails = t_plain.reply_from(user: teacher, text: "Original message")
e_upd_rust = t_plain.reply_from(user: teacher, text: "Original message")
e_del_rails = t_plain.reply_from(user: teacher, text: "Delete me")
e_del_rust = t_plain.reply_from(user: teacher, text: "Delete me")

# Sub-account with a11y_checker_ga1, discussion_summary, discussion_insights enabled
feat_acc = root.sub_accounts.create!(name: "Disc Feature Sub")
feat_acc.enable_feature!(:a11y_checker_ga1)
feat_acc.enable_feature!(:discussion_summary)
feat_acc.enable_feature!(:discussion_insights)
feat_course = Course.create!(name: "Disc Features 101", account: feat_acc, root_account: root, workflow_state: "available")
feat_course.enroll_teacher(teacher, enrollment_state: "active")
feat_course.enroll_student(student1, enrollment_state: "active")
feat_topic = feat_course.discussion_topics.create!(title: "Feature Topic", message: "<p>Topic body</p>", user: teacher)
a_scan_rails = feat_course.announcements.create!(title: "Scan Ann R", message: '<img src="x.png">', user: teacher, posted_at: now - 600)
a_scan_rust = feat_course.announcements.create!(title: "Scan Ann U", message: '<img src="x.png">', user: teacher, posted_at: now - 600)
a_qscan_rails = feat_course.announcements.create!(title: "QScan Ann R", message: "<p>Hello</p>", user: teacher, posted_at: now - 600)
a_qscan_rust = feat_course.announcements.create!(title: "QScan Ann U", message: "<p>Hello</p>", user: teacher, posted_at: now - 600)

# Backdate course.updated_at so touch_context on destroy is observable
Course.where(id: course.id).update_all(updated_at: now - 86_400)

# api_user_content file links: own-course file vs another course's file
require "rack/test"
def make_file(ctx, name)
  tf = Tempfile.new([name, ".txt"]); tf.write("x"); tf.rewind
  att = ctx.attachments.new(filename: "#{name}.txt", display_name: "#{name}.txt", content_type: "text/plain")
  att.uploaded_data = Rack::Test::UploadedFile.new(tf.path, "text/plain")
  att.save!
  att
end
other_course = Course.create!(name: "Other 101", account: root, workflow_state: "available")
own_file = make_file(course, "own")
other_file = make_file(other_course, "other")
t_file_own = course.discussion_topics.create!(title: "File Own", user: teacher,
  message: "<p><img src=\"/courses/#{course.id}/files/#{own_file.id}/preview\"></p>")
t_file_other = course.discussion_topics.create!(title: "File Other", user: teacher,
  message: "<p><img src=\"/courses/#{course.id}/files/#{other_file.id}/preview\"></p>")
t_file_other_ctx = course.discussion_topics.create!(title: "File Other Ctx", user: teacher,
  message: "<p><img src=\"/courses/#{other_course.id}/files/#{other_file.id}/preview\"></p>")

# Refusal cases: a section of another course, and student1's own graded topic
# assigned only to section B (Rails refuses it in check_differentiated_assignments)
other_sec = other_course.course_sections.create!(name: "Other Section")
a_own_hidden = course.assignments.create!(title: "Own Hidden", submission_types: "discussion_topic",
  only_visible_to_overrides: true, workflow_state: "published")
a_own_hidden.assignment_overrides.create!(set: sec2)
t_own_hidden = a_own_hidden.discussion_topic
DiscussionTopic.where(id: t_own_hidden.id).update_all(user_id: student1.id)

puts JSON.generate(
  other_sec_id: other_sec.id,
  t_own_hidden: t_own_hidden.id,
  t_file_own: t_file_own.id,
  t_file_other: t_file_other.id,
  t_file_other_ctx: t_file_other_ctx.id,
  now: now.iso8601,
  root_id: root.id,
  course_id: course.id,
  feat_course_id: feat_course.id,
  feat_topic_id: feat_topic.id,
  a_scan_rails: a_scan_rails.id,
  a_scan_rust: a_scan_rust.id,
  a_qscan_rails: a_qscan_rails.id,
  a_qscan_rust: a_qscan_rust.id,
  group_id: group.id,
  sec1_id: sec1.id,
  sec2_id: sec2.id,
  admin: admin_tok,
  teacher: teacher_tok,
  student1: student1_tok,
  student2: student2_tok,
  observer: observer_tok,
  outsider: outsider_tok,
  teacher_id: teacher.id,
  teacher_pid: teacher_pid,
  student1_id: student1.id,
  student1_pid: student1_pid,
  admin_pid: admin_pid,
  student2_id: student2.id,
  t_plain: t_plain.id,
  t_req: t_req.id,
  t_delayed: t_delayed.id,
  t_locked: t_locked.id,
  t_unpub: t_unpub.id,
  t_graded: t_graded.id,
  t_group_root: t_group_root.id,
  t_group_child: t_group_child.id,
  t_group_own: t_group_own.id,
  t_sec: t_sec.id,
  t_mod_locked: t_mod_locked.id,
  t_upd_rails: t_upd_rails.id,
  t_upd_rust: t_upd_rust.id,
  t_dup_rails: t_dup_rails.id,
  t_dup_rust: t_dup_rust.id,
  e1: e1.id,
  e1_r1: e1_r1.id,
  e2: e2.id,
  e_del: e_del.id,
  e_upd_rails: e_upd_rails.id,
  e_upd_rust: e_upd_rust.id,
  e_del_rails: e_del_rails.id,
  e_del_rust: e_del_rust.id,
  a_gen: a_gen.id,
  a_sec: a_sec.id,
  a_future: a_future.id,
  a_del_rails: a_del_rails.id,
  a_del_rust: a_del_rust.id,
  ef_course: ef_course.id,
  ef_group: ef_group.id
)

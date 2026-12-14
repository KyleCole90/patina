# frozen_string_literal: true

# Gate 1 seed for wave 25 shell-dashboard. W25_SET=shard keeps (or makes) a
# default Switchman shard and a second one, as Switchman::TestHelper does,
# with an account and course on the second; W25_SET=noshard removes them.
require "json"
set = ENV["W25_SET"].to_s
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?

sharded = set == "shard"
Switchman.cache.clear
if sharded
  if Shard.default(reload: true).is_a?(Switchman::DefaultShard)
    Shard.create!(default: true)
    Shard.default(reload: true)
  end
  server = Shard.default.database_server
  shard1 = server.shards.where(name: "canvas_test_shard_1").first || server.create_new_shard(name: "canvas_test_shard_1")
else
  conn.execute("DELETE FROM public.switchman_shards")
  # the next shard seed recreates it; a leftover schema stops create_new_shard
  conn.execute("DROP SCHEMA IF EXISTS canvas_test_shard_1 CASCADE")
  Shard.default(reload: true)
end
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

root.settings[:teachers_can_create_courses] = true
root.save!
root.manually_created_courses_account
sub = root.sub_accounts.create!(name: "Sub")
k5 = root.sub_accounts.create!(name: "K5")
k5.settings[:enable_as_k5_account] = { value: true }
k5.save!

def make_user(acct, name, email: nil)
  u = User.create!(name:, workflow_state: "registered")
  login = "#{name.downcase.tr(" ", ".")}@example.com"
  p = u.pseudonyms.create!(account: acct, unique_id: login, password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: email || login).confirm!
  u.save!
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
sub_admin, sub_admin_p = make_user(root, "Sub Admin")
sub.account_users.create!(user: sub_admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
_d1, = make_user(root, "Dup One", email: "dup@example.com")
_d2, = make_user(root, "Dup Two", email: "dup@example.com")

c1 = Course.create!(name: "Biology", course_code: "BIO", account: root, workflow_state: "available")
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(s1, enrollment_state: "active")
c1.enroll_student(s2, enrollment_state: "active")
ck5 = Course.create!(name: "Reading", course_code: "RD", account: k5, workflow_state: "available")
ck5.enroll_student(s2, enrollment_state: "active")
g1 = c1.groups.create!(name: "Team")
g1.add_user(s1, "accepted")

ev = c1.calendar_events.create!(title: "Lab", start_at: Time.utc(2026, 12, 10, 15), end_at: Time.utc(2026, 12, 10, 16))
ag = AppointmentGroup.create!(title: "Office hours", contexts: [c1],
                              new_appointments: [[Time.utc(2026, 12, 11, 15), Time.utc(2026, 12, 11, 16)]])
ag.publish!

conv = Conversation.initiate([teacher, s1], false)
conv.add_message(teacher, "Hello there")

# an RCE editor button whose description is Markdown (rendered with Redcarpet)
ContextExternalTool.create!(context: root, name: "Markdown Tool", consumer_key: "k", shared_secret: "s",
                            url: "http://tool.example/launch", domain: "tool.example",
                            description: "A *tool* with [a link](http://tool.example/x)\n\n* one\n* <script>x</script>two\n\n`code` & more",
                            settings: { editor_button: { url: "http://tool.example/eb", icon_url: "http://tool.example/i.png" } })

# audit records (authentication, grade change, course)
Auditors::Authentication.record(s1_p, "login")
Auditors::Authentication.record(s1_p, "logout")
asg = c1.assignments.create!(title: "Essay", points_possible: 10, workflow_state: "published")
asg.grade_student(s1, grade: 8, grader: teacher)
Auditors::Course.record_created(c1, admin, { name: [nil, "Biology"] }, source: :manual)
Auditors::Course.record_copied(c1, ck5, admin, source: :api)

out = {
  root: root.id, sub: sub.id, k5: k5.id, c1: c1.id, ck5: ck5.id, g1: g1.id, ev: ev.id, ag: ag.id, conv: conv.id, asg: asg.id,
  admin: admin.id, s1: s1.id, teacher: teacher.id,
  admin_p: admin_p.id, sub_admin_p: sub_admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id,
  base: sharded ? Shard.default.id * Shard::IDS_PER_SHARD : 0,
}
if sharded
  # a record only Switchman's second shard has
  out[:shard1] = shard1.id
  out[:s1_account] = shard1.activate { Account.create!(name: "Elsewhere").id }
end
# a stream item, planner note or peer review only direct SQL makes (W25_SET=odd_<case>)
odd = set.delete_prefix("odd_")
if set.start_with?("odd_")
  topic = c1.discussion_topics.create!(title: "Week 1", message: "hello", user: teacher)
  StreamItem.generate_all(topic, [s1.id, s2.id])
  si = StreamItem.where(asset_type: "DiscussionTopic", asset_id: topic.id).first
  case odd
  when "dt_ctx_nil" then si.update_columns(context_type: nil)
  when "dt_ctx_user" then si.update_columns(context_type: "User", context_id: s1.id)
  when "dt_ctx_foo" then si.update_columns(context_type: "Foo")
  when "dt_ctx_acct" then si.update_columns(context_type: "Account", context_id: root.id)
  when "dt_ctx_user_missing" then si.update_columns(context_type: "User", context_id: 999999)
  when "dt_ctx_empty" then si.update_columns(context_type: "")
  when "ann_asset_nil"
    ann = c1.announcements.create!(title: "News", message: "hi", user: teacher)
    StreamItem.generate_all(ann, [s1.id])
    si.destroy
    si = StreamItem.where(asset_type: "DiscussionTopic", asset_id: ann.id).first
    si.update_columns(asset_id: nil)
  when "conv_author_nil"
    StreamItem.generate_all(conv, [s1.id]) unless StreamItem.where(asset_type: "Conversation").exists?
    conv.conversation_messages.update_all(author_id: nil)
  when /\Anote_/
    a = c1.assignments.create!(title: "A1", workflow_state: "published")
    note = s1.planner_notes.create!(title: "Read", todo_date: Time.utc(2026, 12, 10), course: c1, linked_object: a)
    case odd
    when "note_nocourse" then note.update_columns(course_id: nil)
    when "note_foo" then note.update_columns(linked_object_type: "Foo")
    when "note_user" then note.update_columns(linked_object_type: "User")
    when "note_wiki_nocourse" then note.update_columns(linked_object_type: "WikiPage", course_id: nil)
    when "note_topic_nocourse" then note.update_columns(linked_object_type: "DiscussionTopic", course_id: nil)
    when "note_quiz_nocourse" then note.update_columns(linked_object_type: "Quizzes::Quiz", course_id: nil)
    when "note_ann_nocourse" then note.update_columns(linked_object_type: "Announcement", course_id: nil)
    end
    out[:note] = note.id
  when "anon_pr"
    a = c1.assignments.create!(title: "PR", workflow_state: "published", submission_types: "online_text_entry", peer_reviews: true,
                               anonymous_peer_reviews: true, due_at: Time.utc(2026, 12, 12), peer_reviews_due_at: Time.utc(2026, 12, 12))
    a.submit_homework(s1, body: "mine")
    sub2 = a.submit_homework(s2, body: "theirs")
    a.assign_peer_review(s1, s2)
    sub2.update_columns(anonymous_id: nil)
  when "dt_ctxid_nil" then si.update_columns(context_id: nil)
  when "dt_asset_nil" then si.update_columns(asset_id: nil)
  when "conv_asset_nil"
    csi = StreamItem.where(asset_type: "Conversation").first
    csi ||= begin; StreamItem.generate_all(conv, [s1.id]); StreamItem.where(asset_type: "Conversation").first; end
    csi&.update_columns(asset_id: nil)
  end
  out[:si] = si&.id
end
# a teacher who also peer reviews as a student (W25_SET=review_<case>)
if set.start_with?("review_")
  kind = set.delete_prefix("review_")
  c2 = Course.create!(name: "Chemistry", course_code: "CHEM", account: root, workflow_state: "available")
  [teacher, s1, s2].each { |u| c2.enroll_student(u, enrollment_state: "active") }
  anon = kind.start_with?("anon")
  a = c2.assignments.create!(title: "Lab <report>", workflow_state: "published", submission_types: "online_text_entry",
                             points_possible: 5, peer_reviews: true, anonymous_peer_reviews: anon,
                             due_at: Time.now.utc + 3.days, peer_reviews_due_at: (kind == "nodue" ? nil : Time.now.utc + 4.days))
  sub = a.submit_homework(s1, body: "mine")
  a.submit_homework(teacher, body: "teacher's") if kind == "submitted"
  a.assign_peer_review(teacher, s1)
  if kind == "two"
    a.submit_homework(s2, body: "theirs")
    a.assign_peer_review(teacher, s2)
  end
  sub.update_columns(anonymous_id: nil) if kind == "anon_nil"
  s1.update!(pronouns: "she_her") if kind == "pronouns"
  root.settings[:can_add_pronouns] = true if kind == "pronouns"
  root.save!
  out[:c2] = c2.id
end
puts out.to_json

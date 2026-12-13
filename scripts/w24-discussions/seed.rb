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

mention = Notification.create!(name: "Discussion Mention", category: "DiscussionMention")
entry_n = Notification.create!(name: "New Discussion Entry", category: "DiscussionEntry")

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
s3, s3_p = make_user(root, "Student Three")
outsider, outsider_p = make_user(root, "Out Sider")
# s2 immediately, s3 daily, teacher immediately for both; outsider weekly
{ s2 => "immediately", s3 => "daily", teacher => "immediately", outsider => "weekly" }.each do |u, f|
  cc = u.communication_channels.first
  [mention, entry_n].each { |n| NotificationPolicy.find_or_create_by!(notification: n, communication_channel: cc).update!(frequency: f) }
end

course = topic = anon = rip = gtopic = grp = s1_entry = s1_reply_parent = rip_entry = nil
Timecop.freeze(Time.utc(2026, 5, 4, 11, 0, 0)) do
  course = root.courses.create!(name: "Course One", course_code: "C1", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2, s3].each { |u| course.enroll_student(u, enrollment_state: "active") }
  topic = course.discussion_topics.create!(title: "Mentions", message: "<p>m</p>", user: teacher, workflow_state: "active")
  topic.subscribe(s2)
  s1_entry = topic.discussion_entries.create!(message: "<p>first</p>", user: s1)
  s1_reply_parent = topic.discussion_entries.create!(message: "<p>parent</p>", user: s2)
  anon = course.discussion_topics.create!(title: "Anon", message: "<p>a</p>", user: teacher, anonymous_state: "full_anonymity", workflow_state: "active")
  rip = course.discussion_topics.create!(title: "RIP", message: "<p>r</p>", user: teacher, require_initial_post: true, workflow_state: "active")
  rip_entry = rip.discussion_entries.create!(message: "<p>rip</p>", user: s1)
  gc = course.group_categories.create!(name: "Project Groups")
  grp = course.groups.create!(name: "G1", group_category: gc)
  grp.add_user(s1)
  grp.add_user(s2)
  gtopic = grp.discussion_topics.create!(title: "Group Own", message: "<p>go</p>", user: teacher)
end

# rendered-only content (skips sanitize on save) for api_user_content
def deep(tag, n) = ("<#{tag}>" * n) + "x" + ("</#{tag}>" * n)
attrs = (1..401).map { |i| "data-a#{i}=\"v\"" }.join(" ")
odd = {}
Timecop.freeze(Time.utc(2026, 5, 4, 11, 1, 0)) do
  {
    select: "<p>a<select><option>b<p>i</select>c</p><select><b>bold</b></select>",
    css: '<object width="1e400" height="12em"></object><embed style="width: -0x1A; height: 1_000px"><object width="NaN"><param key="height" value="7.0"></object>',
    css_inf: '<object width="1e400"></object>',
    media: '<a id="media_comment_0_abc" class="instructure_inline_media_comment video_comment" href="/x">v</a>' \
           '<a id="x&#10;media_comment_0_a b/c?d" class="instructure_inline_media_comment audio_comment">a</a>' \
           '<a id="media_comment_ " class="instructure_inline_media_comment">blank</a>',
    deep_ok: deep("div", 400),
    deep_canvas: deep("p", 10_001),
    attrs: "<p #{attrs}>x</p>",
  }.each do |k, html|
    t = course.discussion_topics.create!(title: "UC #{k}", message: "<p>t</p>", user: teacher, workflow_state: "active")
    t.update_column(:message, html)
    odd[k] = t.id
  end
end

puts({
  root: root.id, course: course.id, topic: topic.id, anon: anon.id, rip: rip.id, gtopic: gtopic.id, grp: grp.id,
  teacher: teacher.id, s1: s1.id, s2: s2.id, s3: s3.id, outsider: outsider.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, s3_p: s3_p.id, outsider_p: outsider_p.id,
  s1_entry: s1_entry.id, s2_entry: s1_reply_parent.id, rip_entry: rip_entry.id, odd:,
}.to_json)

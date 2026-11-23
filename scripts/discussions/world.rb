# Seeds a deterministic world of discussion topics, announcements, entries,
# replies, ratings, read states, attachments, sections, groups, graded
# discussions, and external feeds for the Ruby-vs-Rust differential test.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

SEED = Integer(ENV.fetch("SERIALIZER_SEED", "4242"))
srand(SEED)

# Clean tables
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
RequestCache.clear

root = Account.default
root.settings[:can_add_pronouns] = true
root.save!
site_admin = Account.site_admin

def mk_user(name, short_name: nil, pronouns: nil)
  u = User.create!(name:, short_name: short_name || name, pronouns:)
  u.pseudonyms.create!(unique_id: "#{name.downcase.gsub(/\W+/, "_")}_#{u.id}@example.com", account: Account.default)
  u
end

teacher = mk_user("Prof Ada", short_name: "Ada", pronouns: "she_her")
student1 = mk_user("Student One", short_name: "Stu1", pronouns: "they_them")
student2 = mk_user("Student Two", short_name: "Stu2")
observer = mk_user("Observer Mom", short_name: "Obs")
admin = mk_user("Account Admin", short_name: "Admin")
root.account_users.create!(user: admin)

course = Course.create!(name: "Rust Discussions 101", account: root)
course.offer!
sec1 = course.course_sections.create!(name: "Section A")
sec2 = course.course_sections.create!(name: "Section B")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student1, enrollment_state: "active", section: sec1)
course.enroll_student(student2, enrollment_state: "active", section: sec2)
obs_enr = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
obs_enr.update!(associated_user_id: student1.id)

# Group category & group
gcat = course.group_categories.create!(name: "Study Groups")
group = gcat.groups.create!(name: "Group Alpha", context: course)
group.add_user(student1)

# 1. Plain active discussion topic with entries, replies, ratings, read states
t_plain = course.discussion_topics.create!(
  title: "Plain Topic",
  message: "<p>Hello world</p>",
  user: teacher,
  allow_rating: true,
  pinned: true,
  discussion_type: "threaded"
)
e1 = t_plain.discussion_entries.create!(user: teacher, message: "<p>Teacher post</p>")
e2 = t_plain.discussion_entries.create!(user: student1, message: "Student root post")
r1 = e1.discussion_subentries.create!(user: student1, message: "<p>Reply one</p>", discussion_topic: t_plain)
r2 = r1.discussion_subentries.create!(user: teacher, message: "Nested reply", discussion_topic: t_plain)
e_del = t_plain.discussion_entries.create!(user: student2, message: "Will be deleted")
e_del.editor = teacher
e_del.destroy

# Mark some read states and ratings
t_plain.change_read_state("read", student1)
e1.change_read_state("read", student1, forced: true)
e1.change_rating(1, student1)
t_plain.subscribe(student1)

# 2. Require initial post + locked topic
t_req = course.discussion_topics.create!(
  title: "Initial Post Required",
  message: "Post first please",
  user: teacher,
  require_initial_post: true,
  only_graders_can_rate: true,
  allow_rating: true
)
t_req.discussion_entries.create!(user: student1, message: "My initial post")

# 3. Future delayed_post_at (locked until) and past lock_at (locked after)
t_future = course.discussion_topics.create!(
  title: "Future Delayed",
  message: "Secret until tomorrow",
  user: teacher,
  delayed_post_at: 3.days.from_now
)
t_past_lock = course.discussion_topics.create!(
  title: "Past Locked",
  message: "Closed yesterday",
  user: teacher,
  lock_at: 2.days.ago
)
t_manual_lock = course.discussion_topics.create!(
  title: "Manually Locked",
  message: "Closed manually",
  user: teacher,
  locked: true
)

# 4. Unpublished draft topic
t_unpub = course.discussion_topics.create!(
  title: "Draft Topic",
  message: "Draft body",
  user: teacher,
  workflow_state: "unpublished"
)

# 5. Podcast enabled topic
t_podcast = course.discussion_topics.create!(
  title: "Podcast Topic",
  message: "Listen up",
  user: teacher,
  podcast_enabled: true,
  podcast_has_student_posts: true
)

# 6. Graded discussion topic (with assignment)
asg = course.assignments.create!(
  title: "Graded Discussion",
  points_possible: 25,
  submission_types: "discussion_topic",
  workflow_state: "published",
  due_at: 5.days.from_now
)
t_graded = asg.discussion_topic
t_graded.update!(message: "<p>Grade me</p>", user: teacher)

# 7. Group discussion (root topic + child topic)
t_root = course.discussion_topics.create!(
  title: "Group Discussion",
  message: "Discuss in groups",
  user: teacher,
  group_category: gcat
)
t_child = t_root.ensure_child_topic_for(group)

# 8. Standalone group topic
t_group = group.discussion_topics.create!(
  title: "Standalone Group Topic",
  message: "Just for alpha",
  user: student1
)

# 9. Announcements (regular, section-specific, delayed)
a_all = course.announcements.create!(
  title: "General Announcement",
  message: "<p>Welcome class</p>",
  user: teacher,
  posted_at: 1.day.ago
)
a_sec = course.announcements.create!(
  title: "Section A Only",
  message: "Just for A",
  user: teacher,
  posted_at: 2.days.ago
)
a_sec.is_section_specific = true
a_sec.course_sections = [sec1]
a_sec.save!

a_delayed = course.announcements.create!(
  title: "Future Announcement",
  message: "Coming soon",
  user: teacher,
  workflow_state: "post_delayed",
  delayed_post_at: 5.days.from_now
)

# 10. Topic & entry with attachment
att1 = course.attachments.create!(
  display_name: "syllabus.txt",
  filename: "syllabus.txt",
  content_type: "text/plain",
  size: 12,
  uploaded_data: StringIO.new("hello world\n"),
  user: teacher
)
t_att = course.discussion_topics.create!(
  title: "With Attachment",
  message: "See attached",
  user: teacher,
  attachment: att1
)
e_att = t_att.discussion_entries.create!(
  user: teacher,
  message: "Entry with file",
  attachment: att1
)

# 11. Anonymous topic
t_anon = course.discussion_topics.create!(
  title: "Anonymous Topic",
  message: "No names",
  user: student1,
  anonymous_state: "full_anonymity"
)

# 12. External feeds
ef1 = course.external_feeds.create!(url: "http://example.com/rss.xml", user: teacher, verbosity: "full")
ef1.external_feed_entries.create!(user: teacher)
ef2 = group.external_feeds.create!(url: "https://blog.example.com/feed", user: student1, header_match: "news", verbosity: "truncate")

world = {
  course: course.id,
  group: group.id,
  users: [teacher.id, student1.id, student2.id, observer.id, admin.id],
  topics: [
    t_plain.id, t_req.id, t_future.id, t_past_lock.id, t_manual_lock.id,
    t_unpub.id, t_podcast.id, t_graded.id, t_root.id, t_child.id,
    t_group.id, a_all.id, a_sec.id, a_delayed.id, t_att.id, t_anon.id
  ],
  entries: [e1.id, e2.id, r1.id, r2.id, e_del.id, e_att.id],
  external_feeds: [ef1.id, ef2.id]
}
puts world.to_json

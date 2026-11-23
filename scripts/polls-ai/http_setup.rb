# frozen_string_literal: true
# Seeds slot DB with courses, sections, users, polls, choices, sessions,
# submissions, ai_experiences, and ai_conversations for the polls-ai HTTP parity gate.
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

Account.site_admin
root = Account.default
root.enable_feature!(:ai_experiences)

def mk_user(root, name, site_admin: false)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  Account.site_admin.account_users.create!(user: u) if site_admin
  token = u.access_tokens.create!(purpose: "http_diff").full_token
  { id: u.id, token: token, pseudonym: p.id }
end

course1 = Course.create!(name: "Polls Course 1", course_code: "PC1", account: root, root_account: root, workflow_state: "available")
section1a = course1.course_sections.create!(name: "Section 1A")
section1b = course1.course_sections.create!(name: "Section 1B")

course2 = Course.create!(name: "Polls Course 2", course_code: "PC2", account: root, root_account: root, workflow_state: "available")
section2a = course2.course_sections.create!(name: "Section 2A")

disabled_root = Account.create!(name: "Disabled AI Root")
disabled_root.disable_feature!(:ai_experiences)
disabled_course = Course.create!(name: "Disabled AI Course", course_code: "DAI", account: disabled_root, root_account: disabled_root, workflow_state: "available")

smart_course = Course.create!(name: "Smart Search Course", course_code: "SSC", account: root, root_account: root, workflow_state: "available")
smart_course.enable_feature!(:smart_search)

teacher = mk_user(root, "Teacher One")
other_teacher = mk_user(root, "Teacher Two")
student = mk_user(root, "Student One")
student2 = mk_user(root, "Student Two")
outsider = mk_user(root, "Outsider User")
site_admin = mk_user(root, "Site Admin", site_admin: true)

u_teacher = User.find(teacher[:id])
u_other_teacher = User.find(other_teacher[:id])
u_student = User.find(student[:id])
u_student2 = User.find(student2[:id])
u_site_admin = User.find(site_admin[:id])

course1.enroll_teacher(u_teacher, enrollment_state: "active", section: section1a)
course2.enroll_teacher(u_teacher, enrollment_state: "active", section: section2a)
disabled_course.enroll_teacher(u_teacher, enrollment_state: "active")
smart_course.enroll_teacher(u_teacher, enrollment_state: "active")
course2.enroll_teacher(u_other_teacher, enrollment_state: "active", section: section2a)
course1.enroll_student(u_student, enrollment_state: "active", section: section1a)
course1.enroll_student(u_student2, enrollment_state: "active", section: section1a)

# Create polls (with distinct timestamps for deterministic order)
polls = []
3.times do |i|
  p = u_teacher.polls.create!(
    question: "Poll Question #{i + 1}",
    description: i == 0 ? "Desc 1" : nil,
    created_at: Time.utc(2026, 11, 20, 12, i, 0),
    updated_at: Time.utc(2026, 11, 20, 12, i, 0)
  )
  polls << p
end
poll1, poll2, poll3 = polls
admin_poll = u_site_admin.polls.create!(question: "Admin Poll", created_at: Time.utc(2026, 11, 20, 13, 0, 0))

c1 = poll1.poll_choices.create!(text: "Choice B", is_correct: false, position: 2)
c2 = poll1.poll_choices.create!(text: "Choice A", is_correct: true, position: 1)
c3 = poll1.poll_choices.create!(text: "Choice C", is_correct: false, position: 3)

# Sessions for poll1:
# s_open_pub: published, public results, section1a
s_open_pub = poll1.poll_sessions.create!(course: course1, course_section: section1a, is_published: true, has_public_results: true)
# s_open_priv: published, private results, section1a
s_open_priv = poll1.poll_sessions.create!(course: course1, course_section: section1a, is_published: true, has_public_results: false)
# s_closed_sub: closed, student submitted -> makes poll1 closed_and_viewable_for?(student) == true
s_closed_sub = poll1.poll_sessions.create!(course: course1, course_section: section1a, is_published: true, has_public_results: false)
sub_closed = s_closed_sub.poll_submissions.create!(poll: poll1, poll_choice: c2, user: u_student)
s_closed_sub.close!
# s_other_sec: published, section1b (student is NOT in section1b)
s_other_sec = poll1.poll_sessions.create!(course: course1, course_section: section1b, is_published: true, has_public_results: false)
# s_open_sub: submission by student2 in s_open_pub
sub_pub = s_open_pub.poll_submissions.create!(poll: poll1, poll_choice: c1, user: u_student2)

# Poll2: open session ONLY (student has NOT submitted to closed session -> is_correct hidden)
p2_c1 = poll2.poll_choices.create!(text: "P2 Choice 1", is_correct: true, position: 1)
p2_s_open = poll2.poll_sessions.create!(course: course1, course_section: nil, is_published: true, has_public_results: false)

# Poll3: NO sessions at all (student forbidden)
p3_c1 = poll3.poll_choices.create!(text: "P3 Choice 1", is_correct: true, position: 1)

# AI Experiences
exp_pub = course1.ai_experiences.create!(
  title: "Published Experience",
  description: "Pub desc",
  facts: "Secret facts",
  learning_objective: "Learn pub",
  pedagogical_guidance: "Teacher guidance",
  workflow_state: "published"
)
exp_pub_with_conv = course1.ai_experiences.create!(
  title: "Published With Conv",
  description: "Conv desc",
  facts: "Conv facts",
  learning_objective: "Learn conv",
  pedagogical_guidance: "Conv guidance",
  workflow_state: "published"
)
exp_pub_done = course1.ai_experiences.create!(
  title: "Published Completed",
  learning_objective: "Learn done",
  pedagogical_guidance: "Done guidance",
  workflow_state: "published"
)
exp_unpub = course1.ai_experiences.create!(
  title: "Unpublished Experience",
  learning_objective: "Learn unpub",
  pedagogical_guidance: "Unpub guidance",
  workflow_state: "unpublished"
)
exp_del = course1.ai_experiences.create!(
  title: "Deleted Experience",
  learning_objective: "Learn del",
  pedagogical_guidance: "Del guidance",
  workflow_state: "deleted"
)

# Conversations: active on exp_pub_with_conv, completed on exp_pub_done
AiConversation.create!(
  root_account: root,
  account: root,
  course: course1,
  user: u_student,
  ai_experience: exp_pub_with_conv,
  llm_conversation_id: "llm-conv-active-1",
  workflow_state: "active"
)
AiConversation.create!(
  root_account: root,
  account: root,
  course: course1,
  user: u_student,
  ai_experience: exp_pub_done,
  llm_conversation_id: "llm-conv-done-1",
  workflow_state: "completed"
)

# Pre-create badge counts so HTML pages don't mutate DB on first visit
CourseAccountAssociation.where(course_id: course1.id).first
[u_teacher, u_student].each do |u|
  SubmissionLifecycleManager.recompute_course(course1) if false
end

puts JSON.generate({
  root_id: root.id,
  course1: course1.id,
  section1a: section1a.id,
  section1b: section1b.id,
  course2: course2.id,
  section2a: section2a.id,
  disabled_course: disabled_course.id,
  smart_course: smart_course.id,
  teacher: teacher,
  other_teacher: other_teacher,
  student: student,
  student2: student2,
  outsider: outsider,
  site_admin: site_admin,
  poll1: poll1.id,
  poll2: poll2.id,
  poll3: poll3.id,
  admin_poll: admin_poll.id,
  c1: c1.id,
  c2: c2.id,
  c3: c3.id,
  p2_c1: p2_c1.id,
  p3_c1: p3_c1.id,
  s_open_pub: s_open_pub.id,
  s_open_priv: s_open_priv.id,
  s_closed_sub: s_closed_sub.id,
  s_other_sec: s_other_sec.id,
  p2_s_open: p2_s_open.id,
  sub_closed: sub_closed.id,
  sub_pub: sub_pub.id,
  exp_pub: exp_pub.id,
  exp_pub_with_conv: exp_pub_with_conv.id,
  exp_pub_done: exp_pub_done.id,
  exp_unpub: exp_unpub.id,
  exp_del: exp_del.id,
})

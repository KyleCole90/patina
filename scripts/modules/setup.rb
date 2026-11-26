# frozen_string_literal: true

# Seeds canvas_test_<slot> for modules HTTP parity diff. Prints setup JSON to stdout.

require "json"

Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
Account.site_admin
root = Account.default
root.update!(name: "Modules HTTP Root")

def make_user(name, unique_id, root)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id:, account: root, workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "http_diff").full_token
  [u, p.id, tok]
end

teacher, teacher_pid, teacher_tok = make_user("Prof Mod", "prof_mod@example.com", root)
student1, student1_pid, student1_tok = make_user("Stud One", "stud1_mod@example.com", root)
student2, student2_pid, student2_tok = make_user("Stud Two", "stud2_mod@example.com", root)
observer, observer_pid, observer_tok = make_user("Obs One", "obs1_mod@example.com", root)
outsider, outsider_pid, outsider_tok = make_user("Out One", "out1_mod@example.com", root)

course = Course.create!(name: "Modules Course", account: root, root_account: root, workflow_state: "available")
public_course = Course.create!(name: "Public Modules", account: root, root_account: root, workflow_state: "available", is_public: true)
sec1 = course.course_sections.create!(name: "Section A")
sec2 = course.course_sections.create!(name: "Section B")

course.enroll_teacher(teacher, enrollment_state: "active", section: sec1)
course.enroll_student(student1, enrollment_state: "active", section: sec1)
course.enroll_student(student2, enrollment_state: "active", section: sec2)
oe = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", section: sec1)
oe.update!(associated_user_id: student1.id)
public_course.enroll_teacher(teacher, enrollment_state: "active")

# Content items
asg1 = course.assignments.create!(
  title: "HW 1",
  points_possible: 20,
  due_at: 3.days.from_now.change(usec: 0),
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg_past = course.assignments.create!(
  title: "Past Due HW",
  points_possible: 10,
  due_at: 2.days.ago.change(usec: 0),
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg_unpub = course.assignments.create!(
  title: "Draft HW",
  points_possible: 5,
  workflow_state: "unpublished",
  submission_types: "online_text_entry"
)
asg_target = course.assignments.create!(
  title: "Follow-on HW",
  points_possible: 15,
  workflow_state: "published",
  submission_types: "online_text_entry"
)

wp1 = course.wiki_pages.create!(title: "Welcome Page", body: "<p>Hello</p>", workflow_state: "active")
course.wiki.update!(front_page_url: wp1.url)
wp2 = course.wiki_pages.create!(title: "Notes Page", body: "<p>Notes</p>", workflow_state: "active", todo_date: 2.days.from_now.change(usec: 0))

att1 = course.attachments.create!(
  display_name: "guide.txt",
  filename: "guide.txt",
  content_type: "text/plain",
  uploaded_data: StringIO.new("guide text"),
  file_state: "available"
)
disc1 = course.discussion_topics.create!(title: "Intro Discussion", message: "Say hi", workflow_state: "active")
quiz1 = course.quizzes.create!(title: "Quick Quiz", workflow_state: "published", points_possible: 10)
tool1 = course.context_external_tools.create!(
  name: "Mod Tool",
  domain: "tool.example.com",
  url: "https://tool.example.com/lti",
  consumer_key: "k",
  shared_secret: "s"
)

# Module 1: active, multiple item types
m1 = course.context_modules.create!(name: "Module One", position: 1, workflow_state: "active")
t_sub = m1.add_item(type: "sub_header", title: "Start Here")
t_sub.publish!
t_asg1 = m1.add_item(type: "assignment", id: asg1.id, indent: 1)
t_asg_past = m1.add_item(type: "assignment", id: asg_past.id, indent: 1)
t_asg_unpub = m1.add_item(type: "assignment", id: asg_unpub.id)
t_wp1 = m1.add_item(type: "wiki_page", id: wp1.id)
t_wp2 = m1.add_item(type: "wiki_page", id: wp2.id)
t_att1 = m1.add_item(type: "attachment", id: att1.id)
t_url1 = m1.add_item(type: "external_url", title: "Docs Link", url: "https://example.org/docs", new_tab: true)
t_url1.publish!
t_tool1 = m1.add_item(type: "context_external_tool", id: tool1.id, title: "Tool Item", url: "https://tool.example.com/lti")
t_tool1.publish!
t_disc1 = m1.add_item(type: "discussion_topic", id: disc1.id)
t_quiz1 = m1.add_item(type: "quiz", id: quiz1.id)

m1.completion_requirements = [
  { id: t_wp2.id, type: "must_view" },
  { id: t_asg1.id, type: "min_score", min_score: 10 }
]
m1.save!

# Module 2: active with prerequisite m1 + overrides (section + adhoc)
m2 = course.context_modules.create!(
  name: "Module Two",
  position: 2,
  workflow_state: "active"
)
m2.prerequisites = "module_#{m1.id}"
m2.save!
t2_url = m2.add_item(type: "external_url", title: "Ref Link", url: "https://example.org/ref", new_tab: false)
t2_url.publish!

ov_sec = m2.assignment_overrides.create!(course_section: sec1, title: sec1.name)
ov_adhoc = m2.assignment_overrides.build(title: "Selected Students")
ov_adhoc.assignment_override_students.build(user: student2)
ov_adhoc.save!

# Module 3: unpublished
m3 = course.context_modules.create!(name: "Module Draft", position: 3, workflow_state: "unpublished")
t3_url = m3.add_item(type: "external_url", title: "Hidden Link", url: "https://example.org/hidden")

# Public course module
pm1 = public_course.context_modules.create!(name: "Public Mod", position: 1, workflow_state: "active")
pt_url = pm1.add_item(type: "external_url", title: "Public Link", url: "https://example.org/pub")
pt_url.publish!

# Estimated durations
EstimatedDuration.create!(assignment_id: asg1.id, duration: ActiveSupport::Duration.build(1200), root_account_id: root.id)
EstimatedDuration.create!(content_tag_id: t_url1.id, duration: ActiveSupport::Duration.build(300), root_account_id: root.id)

# Pre-evaluate progressions for teacher & student1 so progressions exist and are current
[m1, m2].each do |m|
  p_s1 = m.evaluate_for(student1)
  p_s1.update_columns(current: true, evaluated_at: Time.now.utc + 1.minute)
  p_t = m.evaluate_for(teacher)
  p_t.update_columns(current: true, evaluated_at: Time.now.utc + 1.minute)
end

# ConditionalRelease rule
rule1 = ConditionalRelease::Rule.create!(course:, trigger_assignment: asg1)
sr1 = rule1.scoring_ranges.create!(lower_bound: 0.7, upper_bound: 1.0, position: 1)
aset1 = sr1.assignment_sets.create!(position: 1)
aset1.assignment_set_associations.create!(assignment: asg_target, position: 1)

rule2 = ConditionalRelease::Rule.create!(course:, trigger_assignment: asg_past)
rule_del_rails = ConditionalRelease::Rule.create!(course:, trigger_assignment: asg_unpub)
rule_del_rust = ConditionalRelease::Rule.create!(course:, trigger_assignment: asg_target)

# Blueprint master course
master_course = Course.create!(name: "Master Blueprint", account: root, root_account: root, workflow_state: "available")
master_course.enroll_teacher(teacher, enrollment_state: "active")
tmpl = MasterCourses::MasterTemplate.set_as_master_course(master_course)
mm1 = master_course.context_modules.create!(name: "Master Mod", position: 1, workflow_state: "active")
masg = master_course.assignments.create!(title: "Master Asg", workflow_state: "published")
mt_asg = mm1.add_item(type: "assignment", id: masg.id)
tmpl.create_content_tag_for!(masg, restrictions: { content: true, points: false })

# Assignment with section override for assignment_info override parity
asg_ov = course.assignments.create!(
  title: "Overridden HW",
  points_possible: 30,
  due_at: 5.days.from_now.change(usec: 0),
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg_ov.assignment_overrides.create!(
  course_section: sec1,
  title: sec1.name,
  due_at: 4.days.from_now.change(usec: 0),
  due_at_overridden: true
)
t_asg_ov = m1.add_item(type: "assignment", id: asg_ov.id)

# Extra disposable modules/items for write parity (relock, destroy, batch_update, overrides, web writes)
m_relock = course.context_modules.create!(name: "Relock Mod", position: 4, workflow_state: "unpublished")
m_del_api_rails = course.context_modules.create!(name: "Del API R", position: 5, workflow_state: "unpublished")
m_del_api_rust = course.context_modules.create!(name: "Del API U", position: 6, workflow_state: "unpublished")
m_del_web_rails = course.context_modules.create!(name: "Del Web R", position: 7, workflow_state: "unpublished")
m_del_web_rust = course.context_modules.create!(name: "Del Web U", position: 8, workflow_state: "unpublished")
m_batch_rails = course.context_modules.create!(name: "Batch R", position: 9, workflow_state: "unpublished")
m_batch_rust = course.context_modules.create!(name: "Batch U", position: 10, workflow_state: "unpublished")
m_ov_rails = course.context_modules.create!(name: "Ov Mod R", position: 11, workflow_state: "unpublished")
m_ov_rust = course.context_modules.create!(name: "Ov Mod U", position: 12, workflow_state: "unpublished")
m_upd_web_rails = course.context_modules.create!(name: "Upd Web R", position: 13, workflow_state: "unpublished")
m_upd_web_rust = course.context_modules.create!(name: "Upd Web U", position: 14, workflow_state: "unpublished")
m_del_ov_rails = course.context_modules.create!(name: "Del Ov R", position: 15, workflow_state: "unpublished")
m_del_ov_rust = course.context_modules.create!(name: "Del Ov U", position: 16, workflow_state: "unpublished")
m_reord_rails = course.context_modules.create!(name: "Reord R", position: 17, workflow_state: "unpublished")
t_reord_r1 = m_reord_rails.add_item(type: "sub_header", title: "R1")
t_reord_r2 = m_reord_rails.add_item(type: "sub_header", title: "R2")
m_reord_rust = course.context_modules.create!(name: "Reord U", position: 18, workflow_state: "unpublished")
t_reord_u1 = m_reord_rust.add_item(type: "sub_header", title: "U1")
t_reord_u2 = m_reord_rust.add_item(type: "sub_header", title: "U2")
t_del_api_rails = m1.add_item(type: "sub_header", title: "Temp Del API R")
t_del_api_rust = m1.add_item(type: "sub_header", title: "Temp Del API U")
t_del_web_rails = m1.add_item(type: "sub_header", title: "Temp Del Web R")
t_del_web_rust = m1.add_item(type: "sub_header", title: "Temp Del Web U")
t_upd_web_rails = m1.add_item(type: "external_url", title: "Upd Link R", url: "https://example.org/r", new_tab: false)
t_upd_web_rust = m1.add_item(type: "external_url", title: "Upd Link U", url: "https://example.org/u", new_tab: false)
t_del_ov_rails = m1.add_item(type: "sub_header", title: "Temp Del Ov R")
t_del_ov_rust = m1.add_item(type: "sub_header", title: "Temp Del Ov U")

# checkpointed discussion (selenium "with discussion_checkpoints enabled")
root.enable_feature!(:discussion_checkpoints)
ck_topic = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed topic")
m1.add_item({ id: ck_topic.id, type: "discussion_topic" })
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ck_topic, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC, dates: [{ type: "everyone", due_at: 5.years.ago }], points_possible: 5)
Checkpoints::DiscussionCheckpointCreatorService.call(discussion_topic: ck_topic, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY, dates: [{ type: "everyone", due_at: 5.years.ago }], points_possible: 5, replies_required: 2)

# wave 8 web update_module pairs: tags for requirements, one active pair for relock_warning
upd = {}
[["rails", 19], ["rust", 20]].each do |side, pos|
  m = course.context_modules.create!(name: "Upd Tray #{side}", position: pos, workflow_state: "active")
  upd["m_tray_#{side}"] = m.id
  upd["t_tray_asg_#{side}"] = m.add_item({ id: asg1.id, type: "assignment" }).id
  upd["t_tray_page_#{side}"] = m.add_item({ id: wp1.id, type: "wiki_page" }).id
  upd["t_tray_sub_#{side}"] = m.add_item(type: "sub_header", title: "Hdr #{side}").id
end

puts({
  **upd.transform_keys(&:to_sym),
  course: course.id,
  public_course: public_course.id,
  master_course: master_course.id,
  sec1_id: sec1.id,
  sec2_id: sec2.id,
  teacher_id: teacher.id,
  teacher_pid: teacher_pid,
  teacher_tok: teacher_tok,
  student1_id: student1.id,
  student1_pid: student1_pid,
  student1_tok: student1_tok,
  student2_id: student2.id,
  student2_pid: student2_pid,
  student2_tok: student2_tok,
  observer_id: observer.id,
  observer_pid: observer_pid,
  observer_tok: observer_tok,
  outsider_id: outsider.id,
  outsider_pid: outsider_pid,
  outsider_tok: outsider_tok,
  m1: m1.id,
  m2: m2.id,
  m3: m3.id,
  m_relock: m_relock.id,
  m_del_api_rails: m_del_api_rails.id,
  m_del_api_rust: m_del_api_rust.id,
  m_del_web_rails: m_del_web_rails.id,
  m_del_web_rust: m_del_web_rust.id,
  m_batch_rails: m_batch_rails.id,
  m_batch_rust: m_batch_rust.id,
  m_ov_rails: m_ov_rails.id,
  m_ov_rust: m_ov_rust.id,
  m_upd_web_rails: m_upd_web_rails.id,
  m_upd_web_rust: m_upd_web_rust.id,
  m_del_ov_rails: m_del_ov_rails.id,
  m_del_ov_rust: m_del_ov_rust.id,
  m_reord_rails: m_reord_rails.id,
  m_reord_rust: m_reord_rust.id,
  t_reord_r1: t_reord_r1.id,
  t_reord_r2: t_reord_r2.id,
  t_reord_u1: t_reord_u1.id,
  t_reord_u2: t_reord_u2.id,
  t_upd_web_rails: t_upd_web_rails.id,
  t_upd_web_rust: t_upd_web_rust.id,
  t_del_ov_rails: t_del_ov_rails.id,
  t_del_ov_rust: t_del_ov_rust.id,
  t_asg_ov: t_asg_ov.id,
  asg_ov: asg_ov.id,
  pm1: pm1.id,
  t_sub: t_sub.id,
  t_asg1: t_asg1.id,
  t_asg_past: t_asg_past.id,
  t_asg_unpub: t_asg_unpub.id,
  t_wp1: t_wp1.id,
  t_wp2: t_wp2.id,
  t_att1: t_att1.id,
  t_url1: t_url1.id,
  t_tool1: t_tool1.id,
  t_disc1: t_disc1.id,
  t_quiz1: t_quiz1.id,
  t2_url: t2_url.id,
  t3_url: t3_url.id,
  t_del_api_rails: t_del_api_rails.id,
  t_del_api_rust: t_del_api_rust.id,
  t_del_web_rails: t_del_web_rails.id,
  t_del_web_rust: t_del_web_rust.id,
  asg1: asg1.id,
  wp1_url: wp1.url,
  att1: att1.id,
  disc1: disc1.id,
  quiz1: quiz1.id,
  rule1: rule1.id,
  rule2: rule2.id,
  rule_del_rails: rule_del_rails.id,
  rule_del_rust: rule_del_rust.id,
  ov_sec: ov_sec.id,
  ov_adhoc: ov_adhoc.id
}.to_json)

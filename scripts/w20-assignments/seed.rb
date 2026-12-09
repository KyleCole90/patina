# frozen_string_literal: true

# Gate 1 seed for w20 assignments: public syllabi, assignments#show in other
# zones, a section-limited TA, and learning_object_dates updates with odd
# dates and a due date notification. Request clock: 2026-05-04 12:00 UTC.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com", path_type: "email")
  [u, p]
end

out = { root: root.id }
users = {}
{ "teach" => nil, "teach_den" => "America/Denver", "stu" => nil, "stu_den" => "America/Denver", "stu_kol" => "Asia/Kolkata",
  "ta" => nil, "stu2" => nil, "other" => nil }.each do |k, tz|
  u, p = make_user(root, k.tr("_", " "), tz)
  users[k] = u
  out[k] = u.id
  out["#{k}_p"] = p.id
end

# --- syllabus
{ pub: { public_syllabus: true }, auth: { public_syllabus_to_auth: true }, open: { is_public: true }, closed: {} }.each do |k, attrs|
  c = root.courses.create!(name: "Syl #{k}", workflow_state: "available")
  c.enroll_teacher(users["teach"], enrollment_state: "active")
  c.enroll_student(users["stu"], enrollment_state: "active")
  att = Attachment.create!(context: c, filename: "s.txt", uploaded_data: StringIO.new("hello"))
  locked = Attachment.create!(context: c, filename: "l.txt", uploaded_data: StringIO.new("locked"), locked: true)
  c.syllabus_body = "<p><a href=\"/courses/#{c.id}/files/#{att.id}/download\">linky</a> <a href=\"/courses/#{c.id}/files/#{locked.id}/download\">locked</a></p>"
  attrs.each { |a, v| c.send(:"#{a}=", v) }
  c.saving_user = users["teach"]
  c.save!
  c.assignment_groups.create!(name: "Group A")
  c.assignments.create!(title: "Syl asg", due_at: Time.utc(2026, 5, 10, 15), workflow_state: "published")
  out["syl_#{k}"] = c.id
end

# --- assignments#show in zones: a course in Kolkata
kc = root.courses.create!(name: "Zoned", workflow_state: "available", time_zone: "Asia/Kolkata")
kc.enroll_teacher(users["teach"], enrollment_state: "active")
kc.enroll_teacher(users["teach_den"], enrollment_state: "active")
%w[stu stu_den stu_kol].each { |k| kc.enroll_student(users[k], enrollment_state: "active") }
sec = kc.course_sections.create!(name: "Late section")
kc.enroll_student(users["stu2"], section: sec, enrollment_state: "active")
a1 = kc.assignments.create!(title: "Zoned dates", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                            due_at: Time.utc(2026, 5, 6, 18, 29, 59), unlock_at: Time.utc(2026, 5, 1, 3), lock_at: Time.utc(2026, 5, 20, 22, 15))
ov = a1.assignment_overrides.create!(set: sec, due_at: Time.utc(2026, 5, 4, 23, 30), due_at_overridden: true)
a2 = kc.assignments.create!(title: "Fancy midnight", submission_types: "online_upload", points_possible: 5, workflow_state: "published",
                            due_at: Time.utc(2026, 5, 4, 18, 29, 59))
a3 = kc.assignments.create!(title: "Locked until", submission_types: "online_text_entry", points_possible: 5, workflow_state: "published",
                            unlock_at: Time.utc(2026, 5, 9, 4, 30), due_at: Time.utc(2026, 5, 12, 4, 30))
a4 = kc.assignments.create!(title: "No dates", submission_types: "online_text_entry", points_possible: 5, workflow_state: "published")
sub = a1.submit_homework(users["stu_den"], submission_type: "online_text_entry", body: "hi")
Submission.where(id: sub.id).update_all(submitted_at: Time.utc(2026, 5, 3, 20, 10))
a1.submission_for_student(users["stu_den"]).add_comment(author: users["teach"], comment: "nice")
out.merge!(kc: kc.id, a1: a1.id, a2: a2.id, a3: a3.id, a4: a4.id, ov: ov.id, kg: a1.assignment_group_id)

# a UTC course a Denver teacher views (Local/Course tooltips)
uc = root.courses.create!(name: "UTC course", workflow_state: "available", time_zone: "Etc/UTC")
uc.enroll_teacher(users["teach_den"], enrollment_state: "active")
uc.enroll_student(users["stu"], enrollment_state: "active")
ua = uc.assignments.create!(title: "UTC dates", submission_types: "online_text_entry", points_possible: 3, workflow_state: "published",
                            due_at: Time.utc(2026, 5, 7, 5, 59, 59), lock_at: Time.utc(2026, 5, 9, 12))
out.merge!(uc: uc.id, ua: ua.id)

# --- a section-limited TA
lc = root.courses.create!(name: "Limited", workflow_state: "available")
lc.enroll_teacher(users["teach"], enrollment_state: "active")
lsec = lc.course_sections.create!(name: "S2")
lc.enroll_student(users["stu"], enrollment_state: "active")
lc.enroll_student(users["stu2"], section: lsec, enrollment_state: "active")
tae = lc.enroll_ta(users["ta"], section: lsec, enrollment_state: "active")
tae.update!(limit_privileges_to_course_section: true)
la = lc.assignments.create!(title: "Limited asg", submission_types: "online_upload,online_text_entry", points_possible: 10, workflow_state: "published")
la.submit_homework(users["stu"], submission_type: "online_text_entry", body: "one")
la.submit_homework(users["stu2"], submission_type: "online_text_entry", body: "two")
lb = lc.assignments.create!(title: "Limited sec override", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published",
                            due_at: Time.utc(2026, 5, 8, 12))
lb.assignment_overrides.create!(set: lsec, due_at: Time.utc(2026, 5, 9, 12), due_at_overridden: true)
lb.submit_homework(users["stu2"], submission_type: "online_text_entry", body: "x")
lb.grade_student(users["stu2"], grade: 5, grader: users["teach"])
lc2 = lc.assignments.create!(title: "Limited adhoc", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
ah = lc2.assignment_overrides.create!(set_type: "ADHOC", due_at: Time.utc(2026, 5, 9, 12), due_at_overridden: true)
ah.assignment_override_students.create!(user: users["stu"])
out.merge!(lc: lc.id, la: la.id, lb: lb.id, lc2: lc2.id)

# --- learning_object_dates updates
dc = root.courses.create!(name: "Dates", workflow_state: "available")
dc.enroll_teacher(users["teach"], enrollment_state: "active")
dc.enroll_student(users["stu"], enrollment_state: "active")
d1 = dc.assignments.create!(title: "LOD plain", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry",
                            due_at: Time.utc(2026, 5, 10, 12))
d2 = dc.assignments.create!(title: "LOD overridden", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry",
                            due_at: Time.utc(2026, 5, 10, 12))
d2.assignment_overrides.create!(set: dc.default_section, due_at: Time.utc(2026, 5, 11, 12), due_at_overridden: true)
d3 = dc.assignments.create!(title: "LOD unpublished", points_possible: 5, workflow_state: "unpublished", due_at: Time.utc(2026, 5, 10, 12))
page = dc.wiki_pages.create!(title: "LOD page", body: "b")
topic = dc.discussion_topics.create!(title: "LOD topic", message: "m", user: users["teach"])
quiz = dc.quizzes.create!(title: "LOD survey", quiz_type: "survey")
quiz.publish!
gquiz = dc.quizzes.create!(title: "LOD graded", quiz_type: "assignment", due_at: Time.utc(2026, 5, 10, 12))
gquiz.publish!
out.merge!(dc: dc.id, d1: d1.id, d2: d2.id, d3: d3.id, page: page.url, topic: topic.id, quiz: quiz.id, gquiz: gquiz.id)

# --- grading periods: a weighted term group, a course group, an unweighted term group
wterm = root.enrollment_terms.create!(name: "Weighted term")
wg = GradingPeriodGroup.create!(title: "WG", root_account: root, weighted: true)
wg.enrollment_terms << wterm
wg.grading_periods.create!(title: "Q2", start_date: Time.utc(2026, 6, 1), end_date: Time.utc(2026, 8, 1), weight: 60)
wg.grading_periods.create!(title: "Q1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 4, 1), close_date: Time.utc(2026, 4, 2), weight: 40.5)
uterm = root.enrollment_terms.create!(name: "Unweighted term")
ug = GradingPeriodGroup.create!(title: "UG", root_account: root, weighted: false)
ug.enrollment_terms << uterm
ug.grading_periods.create!(title: "Only", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 12, 1))
{ gpw: wterm, gpu: uterm, gpc: nil }.each do |k, term|
  c = root.courses.create!(name: "GP #{k}", workflow_state: "available", enrollment_term: term || root.default_enrollment_term,
                           group_weighting_scheme: "percent")
  if term.nil?
    cg = GradingPeriodGroup.create!(title: "CG", course: c)
    cg.grading_periods.create!(title: "Course GP", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 12, 1))
  end
  c.enroll_teacher(users["teach"], enrollment_state: "active")
  c.enroll_student(users["stu"], enrollment_state: "active")
  c.assignment_groups.create!(name: "HW", group_weight: 25)
  closed = c.assignments.create!(title: "In closed period", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry",
                                 due_at: Time.utc(2026, 3, 1, 12))
  open = c.assignments.create!(title: "In open period", points_possible: 5, workflow_state: "published", submission_types: "online_text_entry",
                               due_at: Time.utc(2026, 7, 1, 12))
  out.merge!(k => c.id, "#{k}_closed" => closed.id, "#{k}_open" => open.id)
end

# --- a course with no assignment group yet
ec = root.courses.create!(name: "Empty", workflow_state: "available")
ec.enroll_teacher(users["teach"], enrollment_state: "active")
out[:ec] = ec.id

# --- peer review sub assignments (peer_review_allocation_and_grading)
pc = root.courses.create!(name: "Peer", workflow_state: "available")
pc.enable_feature!(:peer_review_allocation_and_grading)
pc.enroll_teacher(users["teach"], enrollment_state: "active")
pc.enroll_student(users["stu"], enrollment_state: "active")
pa = pc.assignments.create!(title: "PR parent", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry",
                            unlock_at: Time.utc(2026, 5, 1), due_at: Time.utc(2026, 5, 10), lock_at: Time.utc(2026, 5, 20))
pb = pc.assignments.create!(title: "PR off", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry",
                            unlock_at: Time.utc(2026, 5, 1), due_at: Time.utc(2026, 5, 10), lock_at: Time.utc(2026, 5, 20))
pt = pc.assignments.create!(title: "PR tool", points_possible: 10, workflow_state: "published", submission_types: "external_tool")
begin
  pa.update!(peer_reviews: true)
  PeerReview::PeerReviewCreatorService.call(parent_assignment: pa.reload, due_at: Time.utc(2026, 5, 12))
rescue => e
  warn "peer review seed: #{e.class}: #{e.message}"
end
out.merge!(pc: pc.id, pa: pa.id, pb: pb.id, pt: pt.id)

# notifications: only in the `notify` variant (SEED_NOTIFY=1)
if ENV["SEED_NOTIFY"] == "1"
  Notification.create!(name: "Assignment Due Date Changed", category: "Due Date")
  Notification.create!(name: "Assignment Due Date Override Changed", category: "Due Date")
  Notification.create!(name: "Assignment Changed", category: "Course Content")
  Notification.create!(name: "Assignment Created", category: "Due Date")
end

puts out.to_json

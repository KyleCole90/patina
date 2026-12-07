# frozen_string_literal: true

# Gate 1 seed for cp18-tail: module items of every content type behind
# prerequisites, sequential progress, a pending and an unpublished module,
# date-locked items; progresses whose results hold a TimeWithZone; a SAML
# provider on an account with no saml_entity_id; an assignment for the
# calendar API's due date update.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
Time.zone = "UTC"
now = Time.zone.parse("2026-12-01T12:00:00Z")
test_now = Time.zone.parse("2026-12-05T12:00:00Z") # flows.py's TEST_NOW
Timecop.freeze(now) do
  root = Account.default(force_create: true)
  Account.site_admin(force_create: true)
  root.update!(name: "Default Account", default_time_zone: "UTC")
  root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?

  mkuser = lambda do |name|
    u = User.create!(name:, workflow_state: "registered")
    p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", password: "password123", password_confirmation: "password123")
    [u, p]
  end
  t, t_p = mkuser.call("Teacher")
  s1, s1_p = mkuser.call("Sam")
  s2, s2_p = mkuser.call("Sue")
  o, o_p = mkuser.call("Olive")
  u, u_p = mkuser.call("Outsider")
  admin, admin_p = mkuser.call("Admin")
  root.account_users.create!(user: admin)

  c = root.courses.create!(name: "Locks", workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_student(s2, enrollment_state: "active")
  oe = c.enroll_user(o, "ObserverEnrollment", enrollment_state: "active")
  oe.update!(associated_user: s1)

  page = ->(title, **kw) { c.wiki_pages.create!(title:, body: "<p>#{title}</p>", **kw) }
  quiz = lambda do |title, type|
    q = c.quizzes.create!(title:, quiz_type: type)
    q.quiz_questions.create!(question_data: { question_type: "true_false_question", points_possible: 1, question_text: "?",
                                              answers: [{ answer_text: "True", weight: 100 }, { answer_text: "False", weight: 0 }] })
    q.generate_quiz_data
    q.workflow_state = "available"
    q.save!
    q
  end
  folder = Folder.root_folders(c).first
  file = lambda do |name, f = folder, **kw|
    c.attachments.create!(uploaded_data: StringIO.new("hello #{name}"), filename: name, folder: f, **kw)
  end

  m1 = c.context_modules.create!(name: "Intro")
  p1 = page.call("Welcome")
  t_p1 = m1.add_item(type: "wiki_page", id: p1.id)
  m1.completion_requirements = { t_p1.id => { type: "must_view" } }
  m1.save!

  m2 = c.context_modules.create!(name: "Gated")
  m2.prerequisites = "module_#{m1.id}"
  m2.save!
  a1 = c.assignments.create!(title: "Gated essay", submission_types: "online_text_entry", points_possible: 5)
  q1 = quiz.call("Gated quiz", "assignment")
  d1 = c.discussion_topics.create!(title: "Gated talk", message: "hi", user: t)
  p2 = page.call("Gated page")
  f1 = file.call("gated.txt")
  gated = {
    "a1" => m2.add_item(type: "assignment", id: a1.id),
    "q1" => m2.add_item(type: "quiz", id: q1.id),
    "d1" => m2.add_item(type: "discussion_topic", id: d1.id),
    "p2" => m2.add_item(type: "wiki_page", id: p2.id),
    "f1" => m2.add_item(type: "attachment", id: f1.id),
    "url" => m2.add_item(type: "external_url", url: "http://example.com/x", title: "Link"),
    "sub" => m2.add_item(type: "context_module_sub_header", title: "Header"),
  }

  m3 = c.context_modules.create!(name: "Sequential", require_sequential_progress: true)
  a2 = c.assignments.create!(title: "Step one", submission_types: "online_text_entry")
  p3 = page.call("Step two")
  t_a2 = m3.add_item(type: "assignment", id: a2.id)
  t_p3 = m3.add_item(type: "wiki_page", id: p3.id)
  m3.completion_requirements = { t_a2.id => { type: "must_submit" }, t_p3.id => { type: "must_view" } }
  m3.save!

  m4 = c.context_modules.create!(name: "Later", unlock_at: Time.zone.parse("2027-01-01T00:00:00Z"))
  a3 = c.assignments.create!(title: "Next year")
  t_a3 = m4.add_item(type: "assignment", id: a3.id)

  m5 = c.context_modules.create!(name: "Hidden")
  p4 = page.call("Hidden page")
  t_p4 = m5.add_item(type: "wiki_page", id: p4.id)
  m5.workflow_state = "unpublished"
  m5.save!

  m6 = c.context_modules.create!(name: "Open")
  a4 = c.assignments.create!(title: "Not yet", unlock_at: Time.zone.parse("2027-02-01T00:00:00Z"))
  a5 = c.assignments.create!(title: "Too late", lock_at: Time.zone.parse("2026-11-01T00:00:00Z"))
  a6 = c.assignments.create!(title: "Overridden")
  a6.assignment_overrides.create!(set: c.default_section, unlock_at: Time.zone.parse("2027-03-01T00:00:00Z"), unlock_at_overridden: true)
  a7 = c.assignments.create!(title: "Soon", unlock_at: test_now + 30.minutes)
  d2a = c.assignments.create!(title: "Graded talk", submission_types: "discussion_topic", lock_at: Time.zone.parse("2026-11-01T00:00:00Z"))
  d2 = c.discussion_topics.create!(title: "Graded talk", message: "x", user: t, assignment: d2a)
  d3 = c.discussion_topics.create!(title: "Locked talk", message: "x", user: t, locked: true)
  q2 = quiz.call("Practice", "practice_quiz")
  f2 = file.call("locked.txt", locked: true)
  sub = Folder.create!(name: "sub", context: c, parent_folder: folder, locked: true)
  f3 = file.call("in_locked.txt", sub)
  p5 = page.call("Plain page")
  a8 = c.assignments.create!(title: "Due moved", unlock_at: Time.zone.parse("2026-11-01T00:00:00Z"))
  a8.assignment_overrides.create!(set: c.default_section, due_at: Time.zone.parse("2027-03-01T00:00:00Z"), due_at_overridden: true)
  open_items = {}
  { "a8" => ["assignment", a8], "a4" => ["assignment", a4], "a5" => ["assignment", a5], "a6" => ["assignment", a6], "a7" => ["assignment", a7],
    "d2" => ["discussion_topic", d2], "d3" => ["discussion_topic", d3], "q2" => ["quiz", q2],
    "f2" => ["attachment", f2], "f3" => ["attachment", f3], "p5" => ["wiki_page", p5] }.each do |k, (type, obj)|
    open_items[k] = m6.add_item(type:, id: obj.id)
  end

  # s2 viewed the intro page (m1 complete, m2 open); s2's m6 progression is collapsed
  t_p1.context_module_action(s2, :read)
  m2.evaluate_for(s2)
  m6.evaluate_for(s2).update!(collapsed: true)

  # a public course, visited logged out
  pc = root.courses.create!(name: "Public", workflow_state: "available", is_public: true)
  pm = pc.context_modules.create!(name: "Public module")
  pub = {}
  pub["pa"] = pm.add_item(type: "assignment", id: pc.assignments.create!(title: "Public essay").id)
  pub["psoon"] = pm.add_item(type: "assignment", id: pc.assignments.create!(title: "Public soon", unlock_at: test_now + 30.minutes).id)
  pq = pc.quizzes.create!(title: "Public quiz", quiz_type: "assignment")
  pq.workflow_state = "available"
  pq.save!
  pub["pq"] = pm.add_item(type: "quiz", id: pq.id)
  pub["pp"] = pm.add_item(type: "wiki_page", id: pc.wiki_pages.create!(title: "Public page", body: "x").id)

  items = gated.merge(open_items).merge("p1" => t_p1, "a2" => t_a2, "p3" => t_p3, "a3" => t_a3, "p4" => t_p4).transform_values(&:id)

  # progresses whose results hold a TimeWithZone in a non-UTC zone
  denver = Time.zone.parse("2026-11-30T15:04:05Z").in_time_zone("America/Denver")
  done = Progress.create!(context: c, tag: "gate", user: t)
  done.set_results({ assignment_id: a1.id, posted_at: denver, user_ids: [s1.id] })
  done.update_columns(workflow_state: "completed", completion: 100)
  queued = Progress.create!(context: c, tag: "gate", user: t)
  queued.set_results({ posted_at: denver.utc, at: denver })
  queued.update_columns(workflow_state: "queued")

  # SAML provider on an account with no saml_entity_id yet
  root.authentication_providers.create!(auth_type: "saml", idp_entity_id: "http://idp.example.com/saml")
  root.reload
  root.settings.delete(:saml_entity_id)
  root.save!

  cal = c.assignments.create!(title: "Calendar due")

  rubric = c.rubrics.create!(title: "R", data: [{ points: 1, description: "c", id: "c1", ratings: [{ points: 1, description: "ok", id: "r1" }] }])

  puts JSON.generate({ root: root.id, course: c.id, t_p: t_p.id, s1_p: s1_p.id, s2_p: s2_p.id, o_p: o_p.id, u_p: u_p.id,
                       admin_p: admin_p.id, items:, pub_course: pc.id, pub: pub.transform_values(&:id), done: done.id, queued: queued.id, cal: cal.id, d1: d1.id, rubric: rubric.id })
end

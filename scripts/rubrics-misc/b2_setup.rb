# frozen_string_literal: true
# Gate 1 world for batch 2: bookmarks and rubric assessment imports.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
root = Account.default
sub = root.sub_accounts.create!(name: "Sub")
mk = lambda do |name|
  u = User.create!(name:, short_name: name, sortable_name: name, workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  [u, p]
end
admin, adminp = mk.call("admin")
root.account_users.create!(user: admin)
subadmin, subadminp = mk.call("subadmin")
sub.account_users.create!(user: subadmin)
root.settings[:discovery_page] = { primary: [{ authentication_provider_id: root.authentication_providers.active.first.id, label: "A & B <x>", icon: "github" }], active: true }
root.save!
out = { root: root.id, admin_pid: adminp.id, subadmin_pid: subadminp.id }
csv = lambda do
  f = Tempfile.new(["imp", ".csv"])
  f.write("Student Name,Student ID\n"); f.rewind
  ActionDispatch::Http::UploadedFile.new(tempfile: f, filename: "imp.csv", type: "text/csv")
end
%w[a b].each do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t, tp = mk.call("teacher#{side}")
  course.enroll_teacher(t, enrollment_state: "active")
  s, sp = mk.call("student#{side}")
  course.enroll_student(s, enrollment_state: "active")
  data = [{ description: "c1", points: 5, id: "c1", ratings: [{ description: "full", points: 5, id: "r1" }, { description: "none", points: 0, id: "r2" }] }]
  mkasg = lambda do |title, anon: false, rubric: true|
    a = course.assignments.create!(title:, points_possible: 5, anonymous_grading: anon)
    if rubric
      r = course.rubrics.create!(title: "R #{title}", data:, points_possible: 5, user: t)
      r.associate_with(a, course, purpose: "grading")
    end
    a
  end
  asg = mkasg.call("A #{side}")
  bare = mkasg.call("Bare #{side}", rubric: false)
  anon = mkasg.call("Anon #{side}", anon: true)
  imp = RubricAssessmentImport.create_with_attachment(asg, csv.call, t)
  b = Bookmarks::Bookmark
  bk1 = b.create!(user_id: t.id, name: "one", url: "/one")
  bk2 = b.create!(user_id: t.id, name: "two", url: "/two", data: { "a" => 1, "s" => "<x>" })
  bk3 = b.create!(user_id: t.id, name: "three", url: "/three")
  bko = b.create!(user_id: s.id, name: "other", url: "/other")
  poll = Polling::Poll.create!(user: t, question: "Q #{side}")
  choice = poll.poll_choices.create!(text: "C #{side}", is_correct: true)
  psess = poll.poll_sessions.create!(course:, is_published: true)
  Polling::PollSubmission.create!(poll:, poll_choice: choice, poll_session: psess, user: s)
  other = Course.create!(name: "Other #{side}", account: root)
  osec = other.course_sections.create!(name: "OS #{side}")
  grp = course.groups.create!(name: "UG #{side}")
  grp.add_user(s, "accepted")
  AssetUserAccess.create!(user: s, context: grp, asset_code: "home:group_#{grp.id}", asset_category: "home", display_name: "UG #{side}", view_score: 3, action_level: "view", last_access: Time.zone.parse("2026-01-02T03:04:05Z"))
  AssetUserAccess.create!(user: s, context: grp, asset_code: "wiki:#{grp.id}", asset_category: "wiki", display_name: "wiki:#{grp.id} - Front", view_score: 1, participate_score: 2, action_level: "participate", last_access: Time.zone.parse("2026-01-03T03:04:05Z"))
  conv = t.initiate_conversation([s])
  conv.add_message("hi")
  out[side] = { conv: conv.conversation_id, grp: grp.id, poll: poll.id, choice: choice.id, psess: psess.id, osec: osec.id,  course: course.id, teacher: t.id, tpid: tp.id, student: s.id, spid: sp.id, asg: asg.id, bare: bare.id, anon: anon.id,
                imp: imp.id, imp_att: imp.attachment_id, bk1: bk1.id, bk2: bk2.id, bk3: bk3.id, bko: bko.id }
end
puts out.to_json

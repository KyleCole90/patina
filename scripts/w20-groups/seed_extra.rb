# w20 groups: rows for the join/leave, people tab, group conference and
# accessibility cases, on top of groups-a's seed_conf.rb (its ids in $seed).
s3, s3_p = make_user(root, "Student Three")
course.enroll_student(s3, enrollment_state: "active")

# self-signup groups: join, leave, full
ss = course.group_categories.create!(name: "Self Signup")
ss.configure_self_signup(true, false)
ss.save!
jg1 = course.groups.create!(name: "Signup One", group_category: ss)
jg1.add_user(s1, "accepted")
jg2 = course.groups.create!(name: "Signup Two", group_category: ss)
jg_full = course.groups.create!(name: "Signup Full", group_category: ss, max_membership: 2)
jg_full.add_user(s3, "accepted")
jg_full.add_user(admin, "accepted")

# a course whose People tab is hidden
ph = root.courses.create!(name: "Hidden People", workflow_state: "available")
ph.enroll_teacher(teacher, enrollment_state: "active")
ph.enroll_student(s1, enrollment_state: "active")
ph.tab_configuration = [{ id: Course::TAB_PEOPLE, hidden: true }]
ph.save!

# group conferences whose dates settle `active?` (the test clock is 2026-05-04 12:00 UTC)
at = Time.zone.parse("2026-05-04 11:30:00")
gconf_row = WebConference.find($seed[:gconf])
gconf_row.update_columns(start_at: at, started_at: at, end_at: at + 2.hours)
gconf2 = group.web_conferences.create!(title: "Ended *Conf*", conference_type: "BigBlueButton", user: s1)
gconf2.add_initiator(s1)
gconf2.update_columns(start_at: at - 1.day, started_at: at - 1.day, ended_at: at - 23.hours, end_at: at - 23.hours)
# the course conference active too, with s1 invited (course home notices)
conf_row = WebConference.find($seed[:conf])
conf_row.update_columns(start_at: at, started_at: at, end_at: at + 2.hours)
conf_row.add_invitee(s1)
# a feed-view course home lists active conferences
cf = root.courses.create!(name: "Feed Course", workflow_state: "available", default_view: "feed")
cf.enroll_teacher(teacher, enrollment_state: "active")
cf.enroll_student(s1, enrollment_state: "active")
cf.enroll_student(s2, enrollment_state: "active")
cf_conf = cf.web_conferences.create!(title: "Feed Conf", conference_type: "BigBlueButton", user: teacher)
cf_conf.add_initiator(teacher)
cf_conf.add_invitee(s1)
cf_conf.update_columns(start_at: at, started_at: at, end_at: at + 2.hours)
# a group with a conference only the plugin's API could settle
g_api = course.groups.create!(name: "Team API", group_category: cat)
g_api.add_user(s2, "accepted")
c_api = g_api.web_conferences.create!(title: "Unstarted", conference_type: "BigBlueButton", user: s2)
c_api.add_initiator(s2)

# accessibility resource scans
site_admin.enable_feature!(:a11y_checker_close_issues)
root.enable_feature!(:a11y_checker)
img = '<p>x</p><img src="/a.png">'
pages = (1..3).map { |i| course.wiki_pages.create!(title: "A11y #{i}", body: img * i) }
pages.each { |pg| Accessibility::ResourceScannerService.new(resource: pg).call_sync }
scan_ids = AccessibilityResourceScan.where(course:).order(:id).pluck(:id)
AccessibilityResourceScan.find(scan_ids[2]).bulk_close_issues!(user_id: teacher.id)
other = root.courses.create!(name: "Other A11y", workflow_state: "available")
other.enroll_teacher(teacher, enrollment_state: "active")
opage = other.wiki_pages.create!(title: "Other", body: img)
Accessibility::ResourceScannerService.new(resource: opage).call_sync
other_scan = AccessibilityResourceScan.where(course: other).first.id

# web conference invitations notify; a private eportfolio with an entry
Notification.create!(name: "Web Conference Invitation", category: "Invitation")
ep = Eportfolio.create!(user: s1, name: "S1 Folio", public: false)
ep_cat = ep.eportfolio_categories.create!(name: "Home")
ep_entry = ep.eportfolio_entries.create!(name: "Entry", eportfolio_category: ep_cat)

puts($seed.merge(
  s3_p: s3_p.id, s3_id: s3.id, jg1: jg1.id, jg2: jg2.id, jg_full: jg_full.id, ph: ph.id,
  g_api: g_api.id, gconf2: gconf2.id, scans: scan_ids, other_scan:,
  ep: ep.id, ep_entry: ep_entry.id, cf: cf.id
).to_json)

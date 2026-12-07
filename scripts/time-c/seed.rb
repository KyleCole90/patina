# frozen_string_literal: true

# Gate 1 seed for w19 time-c (w18 time-yaml's, plus locked pages and
# assignments, zoned students, course audit events and odd zone names). root has no default zone (UTC under the
# harness); root2 defaults to Asia/Kolkata. Site admins in UTC, Denver (DST
# ends 2026-11-01), Kolkata (+05:30) and Auckland. Rows sit near 2026-11-01 so
# a param read in the wrong zone selects a different set.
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
sa_acct = Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
root2 = Account.create!(name: "Root Two", default_time_zone: "Asia/Kolkata")
Setting.set("enable_page_views", "db")

def make_user(acct, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

out = { root: root.id, root2: root2.id }
admins = { "sa_utc" => nil, "sa_den" => "America/Denver", "sa_kol" => "Asia/Kolkata", "sa_ak" => "Pacific/Auckland" }
admins.each do |key, tz|
  u, p = make_user(root, key.tr("_", " "), tz)
  sa_acct.account_users.create!(user: u)
  root.account_users.create!(user: u)
  out["#{key}_p"] = p.id
  out[key] = u.id
end
tgt, tgt_p = make_user(root, "Target User", "America/Denver")
other, other_p = make_user(root, "Other User")
out.merge!(tgt: tgt.id, tgt_p: tgt_p.id, other: other.id, other_p: other_p.id)

course = root.courses.create!(name: "C NY", workflow_state: "available", time_zone: "America/New_York")
course.enroll_teacher(User.find(out["sa_den"]), enrollment_state: "active")
course.enroll_student(tgt, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")
out[:course] = course.id

stamps = [Time.utc(2026, 10, 31, 18), Time.utc(2026, 10, 31, 20, 30), Time.utc(2026, 11, 1, 1, 45), Time.utc(2026, 11, 1, 7, 15),
          Time.utc(2026, 11, 1, 8, 15), Time.utc(2026, 11, 1, 14), Time.utc(2026, 11, 2, 6)]

stamps.each_with_index do |ts, i|
  PageView.new(request_id: SecureRandom.uuid, user: tgt, account: root, url: "http://www.example.com/courses/#{course.id}?n=#{i}",
               controller: "courses", action: "show", http_method: "get", remote_ip: "10.0.0.1", interaction_seconds: 5.0,
               user_request: true, participated: false, context: course, created_at: ts, updated_at: ts).save!
  # (the slot DBs have auditor partitions from 2026-11 on)
  rec = ts.month == 10 ? nil : Auditors::Authentication::Record.new("id" => SecureRandom.uuid, "created_at" => ts, "pseudonym" => tgt_p,
                                             "event_type" => (i.even? ? "login" : "logout"), "request_id" => SecureRandom.uuid)
  Auditors::Authentication::Stream.insert(rec) if rec
  # messages are partitioned by week, from 2026-11-23 on: four weeks later
  mts = ts + 28.days
  Message.create!(user: tgt, to: "t#{i}@example.com", subject: "S#{i}", body: "b#{i}", path_type: "email",
                  notification_name: "Assignment Submitted", workflow_state: "sent", sent_at: mts, created_at: mts, updated_at: mts)
end

# deleted conversation messages at the stamps
conv = User.find(out["sa_utc"]).initiate_conversation([tgt], false, subject: "Deleted Thread", context: course).conversation
msgs = stamps.map { |ts| conv.add_message(User.find(out["sa_utc"]), "m #{ts.iso8601}") }
cp = conv.conversation_participants.find_by!(user_id: tgt.id)
cp.remove_messages(:all)
msgs.zip(stamps).each do |m, ts|
  ConversationMessageParticipant.where(conversation_message_id: m.id, user_id: tgt.id).update_all(deleted_at: ts)
end

# announcements with lock_at at the stamps
stamps.each_with_index do |ts, i|
  a = course.announcements.create!(title: "Ann #{i}", message: "m", user: User.find(out["sa_den"]))
  a.update_columns(lock_at: ts, posted_at: Time.utc(2026, 10, 20), created_at: Time.utc(2026, 10, 20))
end

# an account notification each admin can update
an = root.announcements.create!(subject: "Note", message: "hi", user: User.find(out["sa_utc"]),
                                start_at: Time.utc(2026, 10, 1), end_at: Time.utc(2026, 12, 1))
out[:an] = an.id

# write targets for the "writes" set
term = root.enrollment_terms.create!(name: "T1")
sec = course.course_sections.create!(name: "S1")
mod = course.context_modules.create!(name: "M1")
pg = course.wiki_pages.create!(title: "P1", body: "b")
course_utc = root.courses.create!(name: "C UTC", workflow_state: "available", time_zone: "Etc/UTC")
pg_utc = course_utc.wiki_pages.create!(title: "P2", body: "b")
att = Attachment.create!(context: course, filename: "a.txt", uploaded_data: StringIO.new("hello"))
gps = GradingPeriodGroup.create!(title: "G", root_account: root)
gps.enrollment_terms << root.default_enrollment_term
gp = gps.grading_periods.create!(title: "GP", start_date: Time.utc(2026, 9, 1), end_date: Time.utc(2026, 12, 20))
ev = course.calendar_events.create!(title: "E", start_at: Time.utc(2026, 11, 1, 7), end_at: Time.utc(2026, 11, 1, 8))
tok = tgt.access_tokens.create!(purpose: "t", permanent_expires_at: Time.utc(2026, 11, 1, 8, 30))
tok.update_column(:last_used_at, Time.utc(2026, 11, 1, 6, 15))
%w[sa_kol sa_den].each do |k|
  t = User.find(out[k]).access_tokens.create!(purpose: "t", permanent_expires_at: Time.utc(2026, 11, 1, 8, 30))
  t.update_column(:last_used_at, Time.utc(2026, 3, 8, 9, 15))
end
PluginSetting.create!(name: "etherpad", settings: { domain: "etherpad.example.com" })
course.root_account.enable_feature!(:course_paces) rescue nil
course.update!(enable_course_paces: true) rescue nil
out.merge!(term: term.id, sec: sec.id, mod: mod.id, pg: pg.url, course_utc: course_utc.id, pg_utc: pg_utc.url, att: att.id, gp: gp.id, gps: gps.id, ev: ev.id)


# YAML: stored preferences, eportfolio content, collaboration data
Time.use_zone("America/Denver") do
  twz = Time.zone.local(2026, 11, 1, 1, 30)
  prefs = { "twz" => twz, :float => 1.5, 3 => "int key", nil => "nil key", :sym => :value, :date => Date.new(2026, 11, 1),
            :list => [Time.zone.local(2026, 11, 1, 1, 30), 2.25], :nested => { "a" => { 1 => true } } }
  User.where(id: tgt.id).update_all(["preferences = ?", YAML.dump(prefs)])
end
User.where(id: other.id).update_all(["preferences = ?", YAML.dump({ "plain" => 1, :f => 0.1 })])

ep = Eportfolio.create!(user: tgt, name: "Folio", public: true)
cat = ep.eportfolio_categories.create!(name: "Cat")
e1 = cat.eportfolio_entries.create!(eportfolio: ep, name: "Sym Entry")
EportfolioEntry.where(id: e1.id).update_all(["content = ?", "---\n- :section_type: rich_text\n  :content: \"<p>hi</p>\"\n- plain text\n- :section_type: html\n  :content: \"<b>x</b>\"\n"])
e2 = cat.eportfolio_entries.create!(eportfolio: ep, name: "Odd Entry")
EportfolioEntry.where(id: e2.id).update_all(["content = ?", "---\n- section_type: rich_text\n  content: one\n  3: 1.5\n- :sym\n"])
e3 = cat.eportfolio_entries.create!(eportfolio: ep, name: "Hwia Entry")
EportfolioEntry.where(id: e3.id).update_all(["content = ?", YAML.dump([{ "section_type" => "rich_text", "content" => "<i>w</i>" }.with_indifferent_access])])
out.merge!(ep: ep.id, e1: e1.id, e2: e2.id, e3: e3.id)

{ c_str: "--- '{\"a\":1}'\n", c_hash: "---\n:a: 1\nb: 2.5\n", c_nil: "--- \n", c_list: "---\n- 1\n- :x\n" }.each do |k, data|
  col = course.collaborations.create!(title: "Collab #{k}", user: User.find(out["sa_utc"]), collaboration_type: "EtherPad")
  Collaboration.where(id: col.id).update_all(["data = ?", data])
  out[k] = col.id
end

# w19 time-c: students in each zone, enrolled in the NY and the UTC course
{ "stu_kol" => "Asia/Kolkata", "stu_ak" => "Pacific/Auckland", "stu_den" => "America/Denver", "stu_mt" => "Mountain Time (US & Canada)",
  "stu_utc" => nil, "stu_odd" => "Asia/Calcutta" }.each do |k, tz|
  u, p = make_user(root, k.tr("_", " "), tz)
  course.enroll_student(u, enrollment_state: "active")
  course_utc.enroll_student(u, enrollment_state: "active")
  out[k] = u.id
  out["#{k}_p"] = p.id
end
# a stored zone Rails doesn't know reads as nil
User.where(id: out["stu_utc"]).update_all(time_zone: "Not/AZone")
[course, course_utc].each_with_index do |c, i|
  # unlocks 2027-01-01 03:30 UTC: Dec 31 in Denver, another year in UTC
  lp = c.wiki_pages.create!(title: "Locked #{i}", body: "b", unlock_at: Time.utc(2027, 1, 1, 3, 30))
  # locked at 03:30 MDT, half an hour after the 2026-03-08 spring-forward
  lp2 = c.wiki_pages.create!(title: "Lockedat #{i}", body: "b", lock_at: Time.utc(2026, 3, 8, 9, 30))
  a = c.assignments.create!(title: "LA #{i}", unlock_at: Time.utc(2027, 1, 1, 3, 30), due_at: Time.utc(2027, 1, 2), workflow_state: "published")
  a2 = c.assignments.create!(title: "LB #{i}", lock_at: Time.utc(2026, 3, 8, 9, 30), workflow_state: "published")
  out["lpage#{i}"] = lp.url
  out["lpage2_#{i}"] = lp2.url
  out["la#{i}"] = a.id
  out["lb#{i}"] = a2.id
end
grp = course.groups.create!(name: "G1")
[out["stu_den"], out["stu_kol"]].each { |uid| grp.add_user(User.find(uid), "accepted") }
gp_page = grp.wiki_pages.create!(title: "GLocked", body: "b", unlock_at: Time.utc(2027, 1, 1, 3, 30))
out.merge!(grp: grp.id, gpage: gp_page.url)
6.times { |i| Auditors::Course.record_updated(course, User.find(out["sa_utc"]), { "name" => ["C#{i}", "C#{i + 1}"] }) }

# broadcasts render each message in its recipient's zone
{ "New Event Created" => "Calendar", "Event Date Changed" => "Calendar", "Appointment Group Published" => "Appointment Availability",
  "Appointment Reserved By User" => "Appointment Signups", "Appointment Reserved For User" => "Appointment Signups" }.each do |name, cat|
  Notification.find_by(name:) || Notification.create!(name:, category: cat)
end
%w[stu_kol stu_ak stu_den stu_mt stu_utc stu_odd sa_den].each do |k|
  User.find(out[k]).communication_channels.create!(path: "#{k}@example.com", path_type: "email") { |c| c.workflow_state = "active" }
end
# an event whose start crosses midnight and New Year differently per zone
ev2 = course_utc.calendar_events.create!(title: "E2", start_at: Time.utc(2027, 1, 1, 3, 30), end_at: Time.utc(2027, 1, 1, 4, 30))
out[:ev2] = ev2.id
# a locked topic and announcements around the 2026-11-01 fall-back
ltopic = course_utc.discussion_topics.create!(title: "LT", message: "m", user: User.find(out["sa_utc"]), unlock_at: Time.utc(2027, 1, 1, 3, 30))
out[:ltopic] = ltopic.id
[Time.utc(2026, 10, 31, 23, 30), Time.utc(2026, 11, 1, 6, 30), Time.utc(2026, 11, 1, 19, 0)].each_with_index do |ts, i|
  a = course_utc.announcements.create!(title: "UA #{i}", message: "m", user: User.find(out["sa_utc"]))
  a.update_columns(posted_at: ts, created_at: ts, delayed_post_at: nil)
end
puts out.to_json

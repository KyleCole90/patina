# Gate 1 seed for w18 session-cookies (rails runner on the slot's DB).
# Prints one JSON line of ids.
require "json"
conn = ActiveRecord::Base.connection
dirty = conn.non_empty_tables
if dirty.any?
  conn.transaction do
    conn.execute("SET LOCAL session_replication_role = replica")
    dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
  end
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
a = Account.default
Account.site_admin

def user(name, login, a)
  u = User.create!(name:)
  u.register!
  p = u.pseudonyms.create!(unique_id: login, password: "password123", password_confirmation: "password123", account: a)
  [u, p]
end

t, tp = user("Teacher T", "sc_t@example.com", a)
s, sp = user("Student S", "sc_s@example.com", a)
s2, s2p = user("Student Two", "sc_s2@example.com", a)
adm, _ = user("Admin A", "sc_a@example.com", a)
a.account_users.create!(user: adm)
token = adm.access_tokens.create!(purpose: "gate").full_token
c1 = a.courses.create!(name: "Cookie Course", workflow_state: "available")
c1.enroll_teacher(t, enrollment_state: "active")
c1.enroll_student(s, enrollment_state: "active")
c1.tab_configuration = [{ "id" => Course::TAB_HOME }, { "id" => Course::TAB_ANNOUNCEMENTS, "hidden" => true }]
c1.save!
c2 = a.courses.create!(name: "Other Course", workflow_state: "available")
c2.enroll_student(s2, enrollment_state: "active")
sec = c1.course_sections.create!(name: "Section A")
gc = c1.group_categories.create!(name: "Groups")
g1 = c1.groups.create!(name: "Group One", group_category: gc)
g1.add_user(s, "accepted")
ep = s.eportfolios.create!(name: "Folio", public: false)
ep.ensure_defaults
empty = ep.eportfolio_categories.create!(name: "Empty")
home = ep.eportfolio_categories.first
# a session token minted at the gate's frozen clock (X-Canvas-Test-Now)
tok = SessionToken.new(sp.id)
tok.created_at = Time.utc(2026, 5, 4, 12)
puts JSON.generate({
  root: a.id, t: t.id, s: s.id, s2: s2.id, c1: c1.id, c2: c2.id, sec: sec.id, g1: g1.id,
  ep: ep.id, ep_uuid: ep.uuid, cat_home: home.id, home_slug: home.slug, empty_slug: empty.slug, cat_empty: empty.id,
  adm: adm.id, session_token: tok.to_s, token:,
})

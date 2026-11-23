# frozen_string_literal: true
# Seeds slot DB with users, eportfolios, categories, entries, tokens, and pseudonyms
# for the eportfolios HTTP parity gate. Outputs one JSON line to stdout.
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

def mk_user(root, name, admin: false, course: nil)
  u = User.create!(name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.reload
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  if admin
    root.account_users.create!(user: u)
  end
  if course
    course.enroll_student(u, enrollment_state: "active")
  end
  token = u.access_tokens.create!(purpose: "http_diff").full_token
  { id: u.id, token: token, pseudonym: p.id }
end

course = Course.create!(name: "Portfolio Course", account: root, root_account: root, workflow_state: "available")
admin = mk_user(root, "Admin User", admin: true)
owner = mk_user(root, "Owner Student", course: course)
other = mk_user(root, "Other User", course: course)

active_ep = Eportfolio.create!(user_id: owner[:id], name: "Fruitcake", public: false)
active_cat = active_ep.ensure_defaults
active_entry1 = active_cat.eportfolio_entries.first
active_entry2 = active_cat.eportfolio_entries.create!(eportfolio: active_ep, name: "Nuts", content: [{ section_type: "html", content: "<strong>hello</strong>" }])

public_ep = Eportfolio.create!(user_id: owner[:id], name: "Public Port", public: true)
public_ep.ensure_defaults

flagged_ep = Eportfolio.create!(user_id: owner[:id], name: "Flagged", spam_status: "flagged_as_possible_spam")
flagged_ep.ensure_defaults

safe_ep = Eportfolio.create!(user_id: owner[:id], name: "Safe", spam_status: "marked_as_safe")
safe_ep.ensure_defaults

spam_ep = Eportfolio.create!(user_id: owner[:id], name: "Spam", spam_status: "marked_as_spam")
spam_ep.ensure_defaults

deleted_ep = Eportfolio.create!(user_id: owner[:id], name: "Deletasaur")
deleted_ep.ensure_defaults
deleted_ep.destroy

# Empty category (for testing cat_show auto-page creation)
empty_cat = active_ep.eportfolio_categories.create!(name: "Empty Section")

puts JSON.generate({
  root_id: root.id,
  admin: admin,
  owner: owner,
  other: other,
  active_ep: active_ep.id,
  active_cat: active_cat.id,
  empty_cat: empty_cat.id,
  active_entry1: active_entry1.id,
  active_entry2: active_entry2.id,
  public_ep: public_ep.id,
  flagged_ep: flagged_ep.id,
  safe_ep: safe_ep.id,
  spam_ep: spam_ep.id,
  deleted_ep: deleted_ep.id,
  owner_id: owner[:id],
  other_id: other[:id],
})

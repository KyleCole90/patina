# frozen_string_literal: true

# Gate 1 seed for group category validations and categories without a context.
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


def make_user(acct, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  [u, p]
end

def upload(user, name, type, data)
  path = File.join(Dir.tmpdir, name)
  File.binwrite(path, data)
  file = ActionDispatch::Http::UploadedFile.new(tempfile: File.open(path), filename: name, type:)
  user.attachments.create!(uploaded_data: file, display_name: name)
end

owner, owner_p = make_user(root, "Owner One")
_other, other_p = make_user(root, "Other One")
png = upload(owner, "pic <1>.png", "image/png", "\x89PNG\r\n\x1a\nfake")
pdf = upload(owner, "notes & *stuff*.pdf", "application/pdf", "%PDF-1.4 fake")
ep = Eportfolio.create!(user: owner, name: "Port", public: true)
cat = ep.eportfolio_categories.create!(name: "Home")
entry = cat.eportfolio_entries.create!(eportfolio: ep, name: "Page One", content: [
  { section_type: "rich_text", content: "<p>intro</p>" },
  { section_type: "attachment", attachment_id: png.id },
  { section_type: "attachment", attachment_id: pdf.id },
])
gone_entry = cat.eportfolio_entries.create!(eportfolio: ep, name: "Page Two", content: [
  { section_type: "attachment", attachment_id: 999_999 },
])
puts({ root: root.id, owner_p: owner_p.id, other_p: other_p.id, ep: ep.id, cat: cat.id,
       entry: entry.id, gone: gone_entry.id, cat_slug: cat.slug, entry_slug: entry.slug, gone_slug: gone_entry.slug }.to_json)

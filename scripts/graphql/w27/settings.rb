# Run after more.rb, with the same fixture path as ARGV[0].
seed = JSON.parse(File.read(ARGV.fetch(0)))
admin = User.create!(name: "GX Site Admin")
Account.site_admin.account_users.create!(user: admin)
seed["admin_pid"] = admin.pseudonyms.create!(unique_id: "gx_settings_#{admin.id}", account: Account.default).id
seed["secret"] = Setting.create!(name: "graphql.private", value: "never returned", secret: true).id
File.write(ARGV.fetch(0), JSON.generate(seed))

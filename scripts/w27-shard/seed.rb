# Run after w25-shell-dashboard/seed.rb with W25_SET=shard.
# The public admin's numeric ID also belongs to a different remote admin.
# Only the public sub-account admin has a shadow and a remote grant.
require "json"
admin = User.find_by!(name: "Admin One")
grantee = User.find_by!(name: "Sub Admin")
shard = Shard.find_by!(name: "canvas_test_shard_1")
shard.activate do
  account = Account.find_by!(name: "Elsewhere")
  [admin.local_id, grantee.global_id].each do |id|
    User.insert_all!([{ id:, name: "Remote #{id}", workflow_state: "registered" }])
    AccountUser.insert_all!([{ account_id: account.id, user_id: id, root_account_id: account.id,
                               role_id: Role.find_by!(root_account_id: account.id, name: "AccountAdmin").id, workflow_state: "active" }])
  end
  child = account.sub_accounts.create!(name: "Remote Sub")
  course = Course.create!(account: child, name: "Remote Course", course_code: "RC", workflow_state: "available")
  puts({ sub: child.id, course: course.id }.to_json)
end

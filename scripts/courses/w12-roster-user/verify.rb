# frozen_string_literal: true
# asset_user_accesses rows for one course, for comparing what each server logged
cid = ARGV[0].to_i
rows = AssetUserAccess.where(context_type: "Course", context_id: cid).order(:id).map do |a|
  { user: a.user_id, code: a.asset_code, group: a.asset_group_code, cat: a.asset_category, name: a.display_name,
    membership: a.membership_type, views: a.view_score.to_i }
end
puts({ rows: }.to_json)

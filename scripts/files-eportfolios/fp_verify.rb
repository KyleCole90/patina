# frozen_string_literal: true
# fp_verify.rb "$(cat setup.json)": students a (Rails) and b (Rust): asset
# accesses and module progressions.
require "json"
s = JSON.parse(ARGV[0])
cols = %w[asset_code asset_group_code context_type asset_category view_score action_level display_name membership_type root_account_id]
r = %w[a b].map { |k| AssetUserAccess.where(user_id: s[k]).order(:asset_code).map { |x| cols.map { |c| x[c] } } }
p = %w[a b].map { |k| ContextModuleProgression.where(user_id: s[k], context_module_id: s["mod"]).map { |x| [x.workflow_state, x.requirements_met, x.lock_version] } }
puts "aua rails=#{r[0].inspect}\naua rust =#{r[1].inspect}\n#{(r[0] == r[1]) ? "SAME" : "DIFF"}"
puts "prog rails=#{p[0].inspect}\nprog rust =#{p[1].inspect}\n#{(p[0] == p[1]) ? "SAME" : "DIFF"}"

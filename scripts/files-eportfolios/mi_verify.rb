# frozen_string_literal: true
require "json"
# mi_verify.rb "$(cat setup.json)": compare the students' asset accesses (a: Rails, b: Rust)
# and show the teacher's (both servers wrote one row).
s = JSON.parse(ARGV[0])
cols = %w[asset_code asset_group_code context_type context_id asset_category view_score participate_score action_level display_name membership_type root_account_id]
rows = %w[a b t].to_h { |k| [k, AssetUserAccess.where(user_id: s[k]).order(:id).map { |r| cols.map { |c| r[c] } }] }
puts "a(rails)=#{rows["a"].inspect}\nb(rust) =#{rows["b"].inspect}\nt(both) =#{rows["t"].inspect}"
puts((rows["a"] == rows["b"]) ? "SAME" : "DIFF")
prog = %w[a b].map do |k|
  ContextModuleProgression.where(user_id: s[k], context_module_id: s["mod"]).map { |p| [p.workflow_state, p.requirements_met, p.lock_version] }
end
puts "progression a(rails)=#{prog[0].inspect}\nprogression b(rust) =#{prog[1].inspect}\n#{(prog[0] == prog[1]) ? "SAME" : "DIFF"}"

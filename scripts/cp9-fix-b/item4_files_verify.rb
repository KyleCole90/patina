# frozen_string_literal: true
# Verifies asset_user_accesses DB parity between Rails (t1, s1) and Rust (t2, s2) after item 4 Gate 1.
require "json"

S = JSON.parse(ARGV[0] == "-" ? $stdin.read : File.read(ARGV[0]))
cid = S["course"]
U = S["users"]

diffs = []
[["teacher", "t1", "t2", "TeacherEnrollment"], ["student", "s1", "s2", "StudentEnrollment"]].each do |role, r_key, u_key, expected_mtype|
  r_row = AssetUserAccess.find_by(context_id: cid, user_id: U[r_key]["id"])
  u_row = AssetUserAccess.find_by(context_id: cid, user_id: U[u_key]["id"])
  if r_row.nil? || u_row.nil?
    diffs << "#{role}: missing row rails=#{r_row.present?} rust=#{u_row.present?}"
    next
  end
  %w[asset_code asset_group_code asset_category membership_type display_name context_type context_id root_account_id view_score].each do |col|
    if r_row[col] != u_row[col]
      diffs << "#{role}.#{col}: rails=#{r_row[col].inspect} rust=#{u_row[col].inspect}"
    end
  end
  if u_row.membership_type != expected_mtype
    diffs << "#{role}.membership_type expected #{expected_mtype.inspect}, got #{u_row.membership_type.inspect}"
  end
end

if diffs.empty?
  puts "DB_PARITY_OK: teacher(TeacherEnrollment) & student(StudentEnrollment) asset_user_accesses match Rails"
else
  puts "DB_PARITY_DIFF:\n  " + diffs.join("\n  ")
  exit 1
end

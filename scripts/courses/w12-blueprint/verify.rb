# frozen_string_literal: true
ARGV[0].split(",").map(&:to_i).each do |cid|
  rows = ActiveRecord::Base.connection.select_all(
    "SELECT full_course, workflow_state, default_restrictions, use_default_restrictions_by_type,
            default_restrictions_by_type, root_account_id = (SELECT root_account_id FROM public.courses WHERE id = #{cid}) AS root_ok
     FROM public.master_courses_master_templates WHERE course_id = #{cid} ORDER BY id"
  ).to_a
  puts({ course: cid, rows: }.to_json)
end

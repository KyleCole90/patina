# Run on a disposable remote server after the w25 and w27 shard seeds.
# Keep the colliding local course, the user shadow, and the real login user.
require "json"
student = User.find_by!(name: "Student One")
remote = Shard.find_by!(database_server_id: "remote7")
remote.activate do
  course = Course.find_by!(name: "Remote Course")
  section = course.default_section
  role = Role.find_by!(root_account_id: course.root_account_id, name: "StudentEnrollment")
  unless User.connection.select_value("SELECT 1 FROM public.users WHERE id = #{student.global_id}")
    User.insert_all!([{ id: student.global_id, name: "Shadow", workflow_state: "registered" }])
  end
  Enrollment.transaction do
    time = Time.utc(2026, 12, 12, 12)
    row = Enrollment.insert_all!([{
      course_id: course.id, user_id: student.id, type: "StudentEnrollment",
      course_section_id: section.id, role_id: role.id, root_account_id: course.root_account_id,
      uuid: "w28-shard", workflow_state: "active", created_at: time, updated_at: time
    }], returning: %w[id]).first
    enrollment = Enrollment.find(row.fetch("id"))
    puts JSON.generate([course.global_id, section.global_id, role.global_id, course.root_account.global_id,
                        student.local_id, enrollment.global_id, enrollment.user_id])
    puts Enrollment.connection.select_value(
      "SELECT (to_jsonb(e) - 'id')::text FROM public.enrollments e WHERE uuid = 'w28-shard'"
    )
    raise ActiveRecord::Rollback
  end
end

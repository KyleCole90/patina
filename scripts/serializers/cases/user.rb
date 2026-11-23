# user_json and enrollment_json as CoursesController#users calls them, plus
# user_display_json. The args name every input, so Rust rebuilds the call:
# user, course (the context), includes, excludes, and the enrollment ids
# passed in (nil when the call passes none).
USER_INCLUDES = [
  %w[sis_user_id email],
  %w[avatar_url enrollments last_name first_name sis_user_id email], # gradebook
  %w[avatar_url enrollments email observed_users can_be_removed custom_links sis_user_id], # roster
  %w[avatar_url bio enrollments sis_user_id email],
  %w[enrollments current_grading_period_scores sis_user_id email],
  %w[enrollments current_points sis_user_id email],
  %w[avatar_url sections pronouns locale terms_of_use sis_user_id email],
  %w[avatar_url title pronunciation enrollments],
  [],
].freeze
EXCLUDES = [[], [], %w[pseudonym personal_info], %w[course_section_id]].freeze

kind("user") do |c|
  sample(Course.order(:id).to_a, 26).each do |course|
    users = course.enrollments.pluck(:user_id).uniq
    next if users.empty?

    sample(viewers_for(course), 9).each do |viewer_id|
      sample(users, 4).each do |user_id|
        includes = USER_INCLUDES[R.rand(USER_INCLUDES.size)]
        excludes = EXCLUDES[R.rand(EXCLUDES.size)]
        scope = course.enrollments.where(user_id:).joins(:course_section).order("course_sections.name", :id)
        scope = [scope.active_or_pending, scope.all_active_or_pending, scope][R.rand(3)]
        enrollment_ids = includes.include?("enrollments") ? scope.pluck(:id) : nil
        args = { user: user_id, course: course.id, includes:, excludes:, enrollments: enrollment_ids }
        c.emit(viewer_id, args) do |host, viewer|
          ctx = Course.find(course.id)
          user = User.find(user_id)
          host.instance_variable_set(:@context, ctx)
          host.send(:user_json_preloads, [user], preload_email: true, profile: true)
          SisPseudonym.preload_enrollment_data(ctx, [user])
          enrollments = enrollment_ids && Enrollment.where(id: enrollment_ids).index_by(&:id).values_at(*enrollment_ids)
          host.send(:user_json, user, viewer, nil, includes, ctx, enrollments, excludes)
        end
      end
    end
  end
end

kind("user_display") do |c|
  users = User.order(:id).pluck(:id)
  courses = Course.order(:id).pluck(:id)
  sample(users, 40).each do |user_id|
    [nil, sample(courses, 1).first].each do |course_id|
      includes = [[], [:avatar_is_fallback], [:email], %i[avatar_is_fallback email]][R.rand(4)]
      viewer_id = sample(users, 1).first
      c.emit(viewer_id, { user: user_id, course: course_id, includes: includes.map(&:to_s) }) do |host, _viewer|
        host.send(:user_display_json, User.find(user_id), course_id && Course.find(course_id), includes)
      end
    end
  end
end

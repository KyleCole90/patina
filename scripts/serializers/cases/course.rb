# course_json as its three main callers call it: CoursesController#show
# (the viewer's current enrollments, plus :hide_final_grades),
# AccountsController#courses_api (no enrollments, prefer_friendly_name:
# false) and UsersController's course lists (the viewer's enrollments).
# The includes are the combinations the check suite sends.
COURSE_INCLUDES = [
  [], %w[templated_accounts], %w[current_grading_period_scores grading_periods total_scores], %w[term],
  %w[syllabus_body], %w[total_students active_teachers subaccount term concluded], %w[term teachers concluded],
  %w[current_grading_period_scores grading_periods observed_users total_scores],
  %w[course_image current_grading_period_scores grading_periods grading_scheme restrict_quantitative_data total_scores],
  %w[account], %w[sections term], %w[concluded term], %w[teachers], %w[total_students],
  %w[account_name], %w[total_scores], %w[current_grading_period_scores restrict_quantitative_data total_scores],
  %w[public_description banner_image], %w[tabs]
].freeze

kind("course") do |c|
  Course.order(:id).each do |course|
    sample(viewers_for(course), 6).each do |viewer_id|
      caller = %i[show account user][R.rand(3)]
      includes = COURSE_INCLUDES[R.rand(COURSE_INCLUDES.size)].dup
      scope = course.enrollments.where(user_id: viewer_id).order(:id)
      enrollment_ids = case caller
                       when :show then course.current_enrollments.where(user_id: viewer_id).order(:id).pluck(:id)
                       when :user then scope.active_or_pending.pluck(:id)
                       end
      if caller == :show && includes.include?("observed_users")
        observer = Enrollment.where(id: enrollment_ids).to_a
        if observer.any?(&:assigned_observer?)
          enrollment_ids += ObserverEnrollment.observed_enrollments_for_courses(course, User.find(viewer_id)).map(&:id)
        end
      end
      includes << "hide_final_grades" if caller == :show
      next if includes.include?("sections") && enrollment_ids.nil?

      prefer_friendly_name = caller != :account
      args = { course: course.id, includes:, enrollments: enrollment_ids, prefer_friendly_name: }
      c.emit(viewer_id, args) do |host, viewer|
        ctx = Course.find(course.id)
        enrollments = enrollment_ids && Enrollment.where(id: enrollment_ids).index_by(&:id).values_at(*enrollment_ids)
        host.send(:course_json, ctx, viewer, nil, includes, enrollments, prefer_friendly_name:)
      end
    end
  end
end

# Every course once with the includes that read per-course columns, and
# once as an account admin handed two students' enrollments, so
# total_scores takes its manage_grades branch.
kind("course_wide", CoursesController) do |c|
  wide = %w[course_image banner_image public_description templated_accounts term account]
  Course.order(:id).each do |course|
    viewer_id = sample(viewers_for(course), 1).first
    args = { course: course.id, includes: wide, enrollments: nil, prefer_friendly_name: true }
    c.emit(viewer_id, args) do |host, viewer|
      host.send(:course_json, Course.find(course.id), viewer, nil, wide, nil)
    end
  end
  Course.order(:id).each do |course|
    admin = AccountUser.where(account_id: course.account.account_chain_ids).order(:id).pick(:user_id)
    ids = course.student_enrollments.order(:id).limit(2).pluck(:id)
    next unless admin && ids.any?

    [%w[total_scores], %w[total_scores current_grading_period_scores]].each do |includes|
      c.emit(admin, { course: course.id, includes:, enrollments: ids, prefer_friendly_name: true }) do |host, viewer|
        host.send(:course_json, Course.find(course.id), viewer, nil, includes, Enrollment.find(ids))
      end
    end
  end
end

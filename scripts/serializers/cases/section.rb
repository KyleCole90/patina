# section_json as SectionsController#index calls it: the course's active
# sections, each with the includes the check suite sends.
SECTION_INCLUDES = [[], [], %w[total_students], %w[user_count], %w[permissions], %w[total_students user_count]].freeze

kind("section", SectionsController) do |c|
  Course.order(:id).each do |course|
    sections = course.active_course_sections.order(:id).pluck(:id)
    sample(viewers_for(course), 8).each do |viewer_id|
      sample(sections, 2).each do |section_id|
        includes = SECTION_INCLUDES[R.rand(SECTION_INCLUDES.size)]
        c.emit(viewer_id, { section: section_id, includes: }) do |host, viewer|
          section = CourseSection.find(section_id)
          host.instance_variable_set(:@context, section.course)
          host.send(:section_json, section, viewer, nil, includes)
        end
      end
    end
  end
end

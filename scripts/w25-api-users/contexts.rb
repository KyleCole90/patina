root.update!(default_locale: "fr")
course.update!(locale: "es", sis_source_id: "sis-course")
section = course.default_section
section.update!(sis_source_id: "sis-section")
user_p.update!(sis_user_id: "sis-user")
ids.merge!(section: section.id)

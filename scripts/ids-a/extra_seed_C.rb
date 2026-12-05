# ids-a group C: the course's default section, for sections#show and user_count.
course = Course.find(seed["course"])
extra = { sec: course.default_section.id }

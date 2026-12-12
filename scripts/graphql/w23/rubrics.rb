# frozen_string_literal: true

# Run with a copy of the discussion fixture. Keep this snapshot separate
# because the course lists all of its rubrics.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
criterion = { id: "criterion", description: "Content", points: 8, ratings: [{ id: "rating", description: "Good", points: 8 }] }
rubric = course.rubrics.create!(title: "Quality", data: [criterion], points_possible: 8)
rubric.associate_with(course, course, purpose: "bookmark").update!(bookmarked: true)
seed["rubric"] = rubric.id
File.write(ARGV.fetch(0), JSON.generate(seed))

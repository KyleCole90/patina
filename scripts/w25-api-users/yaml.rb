rubric = course.rubrics.create!(title: "Stored", user: other, points_possible: 5, data: [
  { id: "c1", description: "Criterion", points: 5, ratings: [{ id: "r1", description: "Full", points: 5 }] }
])
rubric.update_column(:data, [rubric.data.first.merge(when: NOW.in_time_zone("Hawaii"))])
rubric.associate_with(course, course, purpose: "bookmark")
ids[:rubric] = rubric.id

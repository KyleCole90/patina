# frozen_string_literal: true
ARGV[0].split(",").map(&:to_i).each do |cid|
  c = Course.find(cid)
  fakes = c.all_enrollments.where(type: "StudentViewEnrollment").order(:id).map { |e| [e.workflow_state, e.user.workflow_state] }
  puts({ course: cid, fakes: }.to_json)
end

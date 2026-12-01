# frozen_string_literal: true
require_relative "../common_verify"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  qs = Quizzes::Quiz.where(context_type: "Course", context_id: ids["course"]).order(:id).to_a
  names = ids.to_h { |k, v| [v, "<#{k}>"] }
  qs.each_with_index { |q, i| names[q.id] ||= "<quiz#{i}>" }
  Assignment.where(context_id: ids["course"], context_type: "Course").order(:id).each_with_index { |a, i| names[a.id] ||= "<asg#{i}>" }
  AssignmentGroup.where(context_id: ids["course"], context_type: "Course").order(:id).each_with_index { |a, i| names[a.id] ||= "<ag#{i}>" }
  names[ids["course"]] = "<course>"
  names[Account.default.id] = "<root>"
  Quizzes::QuizQuestion.where(quiz_id: qs.map(&:id)).order(:id).each_with_index { |a, i| names[a.id] ||= "<qq#{i}>" }
  AssessmentQuestion.joins(:assessment_question_bank).where(assessment_question_banks: { context_id: ids["course"] }).order(:id).each_with_index { |a, i| names[a.id] ||= "<aq#{i}>" }
  [side, qs.map { |q| [names[q.id], q.versions.reorder(:number).map { |v| [v.number, norm_version(v.yaml.gsub("/courses/#{ids["course"]}/files/#{ids["file"]}/", "/courses/C/files/F/"), names)] }] } +
         Assignment.where(context_id: ids["course"], context_type: "Course").order(:id).map { |a| [names[a.id], a.versions.reorder(:number).map { |v| [v.number, norm_version(v.yaml, names)] }] }]
end
%w[parsed raw].each do |kind|
  pick = ->(s) { s.transform_values { |qs| qs.map { |n, vs| [n, vs.map { |num, h| [num, h[kind.to_sym]] }] } } }
  p1 = pick.call(state)
  puts "#{kind.upcase}_#{p1["rails"] == p1["rust"] ? "SAME" : "DIFF"}"
  next if p1["rails"] == p1["rust"]
  p1["rails"].zip(p1["rust"]).each do |(n, a), (_, b)|
    next if a == b
    puts "-- #{n}: rails #{a.size} versions, rust #{b&.size}"
    a.zip(b || []).each do |(na, ya), vb|
      next if [na, ya] == vb
      puts "   v#{na} rails:\n#{ya}\n   rust:\n#{vb&.last}" if kind == "raw"
    end
  end
end
# Psych writes a loaded record's attributes in the order the save touched
# them, and anchors the shared Time.zone at the first time it meets; the
# blocks sorted by key, with that one anchor's place folded, must match
blocks = ->(raw) { raw.gsub(/ !ruby\/object:ActiveSupport::TimeZone\n\s+name: Etc\/UTC\n/, "\n").lines.slice_before { |l| l =~ /^\S/ }.map(&:join).sort }
ordered = state.transform_values { |qs| qs.map { |n, vs| [n, vs.map { |num, h| [num, blocks.call(h[:raw])] }] } }
puts "RAW_SORTED_#{ordered["rails"] == ordered["rust"] ? "SAME" : "DIFF"}"
pick = ->(s) { s.transform_values { |qs| qs.map { |n, vs| [n, vs.map { |num, h| [num, h[:parsed]] }] } } }
puts(pick.call(state).values.uniq.size == 1 && ordered["rails"] == ordered["rust"] ? "STATE_OK" : "STATE_DIFF")

# grafts: rows for the 406 pages and the ApiRouteSet id cases (spliced into
# pilot-format/seed.rb before its final `puts`)
ep.update!(public: true)
ep_priv = s1.eportfolios.create!(name: "Private Folio")
ep_priv.eportfolio_entries.create!(name: "Hidden", eportfolio_category: ep_priv.eportfolio_categories.create!(name: "C2"))
c_set = course.grading_period_groups.create!(title: "Course Set")
c_gp = c_set.grading_periods.create!(title: "P1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 6, 1), close_date: Time.utc(2026, 6, 1))
a_set = root.grading_period_groups.create!(title: "Acct Set")
a_gp = a_set.grading_periods.create!(title: "A1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 6, 1), close_date: Time.utc(2026, 6, 1))
a_gs = root.grading_standards.create!(title: "Acct Std", data: { "P" => 0.5, "F" => 0.0 })
sub = asg_open.submissions.find_by!(user_id: s1.id)
EXTRA.merge!(ep_priv: ep_priv.id, ep_uuid: ep.uuid, c_set: c_set.id, c_gp: c_gp.id, a_set: a_set.id, a_gp: a_gp.id,
  a_gs: a_gs.id, sub: sub.id)

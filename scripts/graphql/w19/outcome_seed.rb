require "json"
s = JSON.parse(File.read("/out/gx_7.json"))
course = Course.find(s["course"])
root = course.root_outcome_group
g = root.child_outcome_groups.create!(title: "W19 group", context: course)
o = LearningOutcome.create!(title: "W19 outcome", context: course, short_description: "W19 outcome")
g.add_outcome(o)
acct = Account.find(s["root"])
src = acct.root_outcome_group.child_outcome_groups.create!(title: "W19 acct group", context: acct)
ao = LearningOutcome.create!(title: "W19 acct outcome", context: acct, short_description: "W19 acct outcome")
src.add_outcome(ao)
File.write("/out/oc/seed.json", JSON.dump(group: g.id, outcome: o.id, root_group: root.id, acct_group: src.id, acct_outcome: ao.id, acct_root_group: acct.root_outcome_group.id))

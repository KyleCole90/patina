mod = course.context_modules.create!(name: "Module")
item = mod.add_item(type: "assignment", id: assignment.id)
mod.completion_requirements = { item.id => { type: "must_submit" } }
mod.save!
ids.merge!(mod: mod.id, tag: item.id)

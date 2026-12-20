"""Run beside the two_server_w31 harness against its isolated login and remote databases."""
import json
import sys
from pathlib import Path
sys.path.insert(0, str(Path(sys.argv[1]).resolve().parent))
from two_server_w31 import run_scenario

setup = """
Timecop.freeze(Time.utc(2026,12,12,11,59)) do
  admin = User.find(1)
  Account.site_admin.account_users.create!(user: admin)
  destination = Course.find(1)
  destination.assignments.create!(title: "Local decoy", workflow_state: "published")
  source, assignment_key, page_key = Shard.find(2).activate do
    course = Course.find(1)
    assignment = course.assignments.create!(title: "Remote HW", workflow_state: "published")
    page = course.wiki_pages.create!(title: "Remote page", workflow_state: "active")
    [course, CC::CCHelper.create_key(assignment, global: true), CC::CCHelper.create_key(page, global: true)]
  end
  destination.assignments.create!(title: "Copied HW", migration_id: assignment_key, workflow_state: "published")
  destination.wiki_pages.create!(title: "Copied page", migration_id: page_key, workflow_state: "active")
  migration = destination.content_migrations.create!(migration_type: "course_copy_importer", user: admin, source_course: source)
  migration.update_column(:workflow_state, "imported")
end
"""

def check(before, after, results):
    assert [r[0] for r in results] == [401, 403, 200], results
    body = results[-1][2]
    assert body["assignments"]["1"] == "2" and body["pages"]["1"] == "1", body

path = "courses/1/content_migrations/1/asset_id_mapping"
cases = [(actor, path, "GET") for actor in (None, "s1_p", "admin_p")]
seed = json.loads(Path(sys.argv[1]).read_text())
sys.exit(run_scenario("asset_map", seed, *sys.argv[2:], cases, setup_ruby=setup, check_after=check))

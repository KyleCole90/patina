# Course and content jobs, second pass

No additional tags transferred. The prior 30 unconditional tags and conditional QTI tag remain.
Literal `Fallback(` in this pass's Rust files stayed at 0. Write-safety found 0 after writes.

- 35fe0b5ef2d preserves the available source ZIP after download and adds job replays.
- d44d91e4897 builds and parses flat Canvas CC 1.1 manifests, converts course settings,
  groups, wiki pages and assignments, maps selected assets, and converts plain QTI 2 items.
- 89586107ad0 inserts groups, pages and assignments in an empty course with lookups, posting policies and versions.
- 45cdbdc5a5f adds Canvas 1.3 assignment XML, extension settings and HTML variants.
- 86e21faef77 feeds the original archive through conversion and inserts on the Rails fixture state.

On slot 14, ran cartridge.rb with default options and CC_VERSION=1.3. Both exports and direct copies
matched manifest XML, full converted JSON, overview and asset references. Altered page text failed.
Mount each log at /tmp/cartridge.log for import_assets.rb. Rust matched all columns in five
tables and both version YAML strings after mapping generated IDs and UUIDs. The importer rejected a second initial insert.
The QTI 2 oracle matched five choice, short answer and essay examples after checking random IDs.
Maintenance with a linked observer, section-specific discussion deletion, invite and resend with
active channels, and remote ZIP download passed. Local doubles only. S3 coverage compares the key
from AttachmentFu's in-memory bucket with Rust. Actual Rust ZIP storage is still local.
The web library check and route table passed. No HTTP or Selenium gates ran.

ContentExport#export, CC::Importer::CCWorker#perform, ContentMigration#import_content and
Canvas::Migration::Worker::CourseCopyWorker#perform need the remaining resource types, package
and plugin converters, file and link resolution, updates, blueprint/template callbacks and job
lifecycle. The new routines are library functions. QTI 1.x needs the absent migration tool for
a reference run. QTI 2 scoring rules, rich interactions and quiz assembly remain open.

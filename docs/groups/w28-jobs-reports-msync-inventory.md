# Account reports and Microsoft sync jobs

Inventory at db1baeb76ee. The 309-example slot 15 sample in the SIS and
accounts inventory recorded zero of these jobs. Whole-suite counts are
unknown. The previous sample excluded plugin and Microsoft sync specs.

| Producer | Job | Scheduling |
| --- | --- | --- |
| app/controllers/account_reports_controller.rb:352, gems/plugins/account_reports/lib/account_reports.rb:122, app/models/account_report.rb:130 | AccountReport#run_report with synchronous keyword, including connection retries | low, n_strand account_reports by global root ID, mark_as_errored |
| rust/crates/web-accounts/src/routes/accounts/reports_misc.rs:476, rust/crates/console/src/lib.rs:364 | legacy Rust web payload run_report_without_delay, console uses run_report with synchronous keyword | low, same n_strand |
| gems/plugins/account_reports/lib/account_reports/grade_reports.rb:85,156 via report_helper.rb:389 | AccountReports::GradeReports#run_account_report_runner for grade_export_csv and mgp_grade_export_csv | low, n_strand account_report_runner by global root ID, two attempts, fail_with_error |
| app/models/account_report.rb:190 | AccountReport#delete_account_report_rows | lower, already registered |
| app/models/microsoft_sync/group.rb:125,138 and rust/crates/web-users/src/routes/users/fuc_tail.rs:114 | MicrosoftSync::StateMachineJob#run_later, full or partial | overwrite singleton MicrosoftSync::Group:global_id:enqueue_future_sync or enqueue_future_partial_sync, default ten minutes |
| app/controllers/microsoft_sync/groups_controller.rb:150, lib/microsoft_sync/state_machine_job.rb:254,335, rust/crates/web-groups/src/routes/groups_collab/microsoft_sync.rs:406 | MicrosoftSync::StateMachineJob#run, initial, delayed next step, retry, or postponed behind retry | strand MicrosoftSync::StateMachineJob:MicrosoftSync::Group:global_id |

The other 18 registered report types execute inside the parent job.
The scheduled cleanup at config/initializers/periodic_jobs.rb:293 is
already handled by maintenance.

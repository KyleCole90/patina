# w5 graphql-inbox-outcomes (slot 5)

Gemini worker cut off by quota ~2h30m in (all uncommitted); Opus took
over 22:01 UTC 2026-11-24, ended ~00:15 UTC. Leftovers compiled and
passed both modes, so kept whole; the box went to gates, not new ports.

Commit: `c0001769a91` (ops_inbox_outcomes.rs, graphql_inbox_outcomes.rs,
scripts/graphql-inbox-outcomes/). No shared-code commits, no new deps.

## Requests moved (Gate 3 before = cp4 proxied, after = gate 2 run)
| op | cp4 proxied | gate 2 rust / proxy |
|---|---:|---:|
| GetConversationsQuery | 159 | 149 / 1 |
| LearningOutcomesGroupQuery | 135 | 97 / 0 |
| SearchGroupOutcomesQuery | 65 | 83 / 0 |
| CourseRubricsQuery | 53 | 53 / 0 |
| GetAddressBookRecipientsWithCommonCourses | 53 | 51 / 0 |
| UpdateConversationParticipants | 38 | 34 / 3 |
| GetConversationMessagesQuery | 30 | 29 / 0 |
| ReplyConversationQuery / SharedCourseRubricQuery | 19 / 17 | 19 / 17, 0 |
| GetCourseProficiencyRatings / GetTotalRecipients | 11 / 10 | 11 / 8, 1 |
| GetUserInboxLabels / GetInboxAddressBookRecipients | 8 / 2 | 8 / 2, 0 |Total: ~560 moved to Rust, 5 fallbacks left on these ops.
## Gates
1. HTTP parity: 62/62 identical (58 reads, 4 writes, incl. outsider
   refusals), on the slot-5 binary and again on HEAD `19260e6854c`.
2. Check suite: 14 files, 189 examples, 0 failures in both external and
   rust modes (base f37260e + this work); smoke on HEAD (conversations,
   rubrics_index, outcome: 56 examples) 0 failures. account_admin_course
   outcomes, outcome_teacher, rubrics_teacher have no check-suite ids.
3. Served by Rust: above table. Fallbacks: `UpdateConversationParticipants
   subscribed update` 3, `SearchGroupOutcomesQuery missing id` 1,
   `GetTotalRecipients differentiation tag` 1; 156 `unported operation`
   are other ops (UpdateLearningOutcome, GetRubric, CreateConversation...).
4. Negative control: emptied CourseRubricsQuery nodes, rubrics_index
   18/18 failed; restored 0/18 failed.
## Remaining fallbacks (table_tests passes on HEAD)
- subscribed toggle: Rails runs update_cached_data and unread-count
  callbacks; not ported in the box.
- differentiation-tag recipients, missing group id: unmodeled.

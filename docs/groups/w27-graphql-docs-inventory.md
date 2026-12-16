# GraphQL projection inventory at 8b588caee19

The input checksum for the stored introspection response matches the Ruby
sources under `app/graphql`. I walked the ASTs of all 235 documents returned by
`doc::known_docs()` after `warm()`, expanding fragments under their declared
types, unwrapping list and non-null types, and following nested input types.
The 143 operation names include GetEducatorContentQuality, whose root does
not exist in the Rails schema. Built-in introspection types are excluded.

The registry directly selects 1,283 of 2,528 fields and passes 240 of 811
field arguments. A listed field is absent from that registry. Some have
other entry points. For example the new direct reader serves `Query.user`,
`Account.id`, `Account.name`, `Account.workflowState`, `Course.state` and
`LearningOutcomeGroup.id`. Presence in a document does not imply that
arbitrary combinations of fields and arguments work.

The 28 Query fields include 15 absent from these documents. The 100
Mutation fields include 53 absent from them. Since this snapshot,
`763cedb4b10` serves the two internal setting queries, all seven fields
of InternalSetting and its create, update and delete mutations directly.
The lists below preserve the original registry comparison.

## Relay loader coverage

The original loader covered Course, User, Assignment, Discussion and Module.
Commit 90d1b58215d added Account, Enrollment, Group, Section, File, Folder,
Conversation, Submission and LearningOutcomeGroup. The following 44 names
complete the list of 58 in GraphQLNodeLoader. Commit `e4edd8d5a82` handles
all 44, including SIS aliases and the errors Ruby raises when a Relay string
reaches a loader expecting a composite key. Resolving a node identity does
not implement the fields on that object or the corresponding mutations.

`AbstractAssignment`, `AccountBySis`, `AccountNotification`, `AllocationRule`,
`AssignmentBySis`, `AssignmentGroup`, `AssignmentGroupBySis`, `CommentBankItem`,
`CourseBySis`, `CustomGradeStatus`, `DiscussionEntry`, `GradingPeriod`, `GradingPeriodGroup`,
`GroupBySis`, `GroupSet`, `GroupSetBySis`, `InstitutionalTag`, `InstitutionalTagAssociation`,
`InstitutionalTagCategory`, `InternalSetting`, `InternalSettingByName`, `LearningOutcome`,
`MediaObject`, `ModuleItem`, `ModuleProgression`, `MyInboxSettings`,
`OutcomeCalculationMethod`, `OutcomeFriendlyDescriptionType`, `OutcomeProficiency`, `Page`,
`PeerReviewSubAssignment`, `PostPolicy`, `Progress`, `Quiz`, `Rubric`, `ScheduledPost`,
`SectionBySis`, `StandardGradeStatus`, `SubAssignment`,
`SubmissionByAssignmentAndAnonymousId`, `SubmissionByAssignmentAndUser`, `Term`, `TermBySis`,
`UsageRights`

## Input objects absent from the registry

The schema loader can validate all 147 input object definitions. These 67
are outside the argument and variable types used by registered operations.

`AccountUsersFilter`, `AccountUsersSortInput`, `ApplyInstitutionalTagInput`,
`AssignmentModeratedGradingUpdate`, `AssignmentTargetSortOrder`, `AutoGradeSubmissionInput`,
`CourseSectionsFilter`, `CreateAssignmentInput`, `CreateGroupInSetInput`,
`CreateGroupSetInput`, `CreateInstitutionalTagCategoryInput`, `CreateInstitutionalTagInput`,
`CreateInternalSettingInput`, `CreateModuleInput`, `CreateOutcomeCalculationMethodInput`,
`CreateOutcomeProficiencyInput`, `CreateSubmissionDraftInput`, `CreateSubmissionInput`,
`DashboardObserveeFilter`, `DeleteAllocationRuleInput`, `DeleteConversationMessagesInput`,
`DeleteDiscussionTopicInput`, `DeleteInternalSettingInput`,
`DeleteOutcomeCalculationMethodInput`, `DeleteOutcomeProficiencyInput`,
`DeleteSubmissionCommentInput`, `DeleteSubmissionDraftInput`,
`DismissAccountNotificationInput`, `GradesEnrollmentFilter`,
`HideAssignmentGradesForSectionsInput`, `HideAssignmentGradesInput`,
`InstitutionalTagUsersSortInput`, `ModuleFilterInput`, `ModuleItemFilter`,
`OutcomeProficiencyRatingCreate`, `PostAssignmentGradesForSectionsInput`,
`PostDraftSubmissionCommentInput`, `RemoveInstitutionalTagInput`, `SaveRubricAssessmentInput`,
`SelectProvisionalGradeInput`, `SetCoursePostPolicyInput`, `SetModuleItemCompletionInput`,
`SetRubricSelfAssessmentInput`, `SubmissionHistoryOrder`, `SubmissionSearchOrder`,
`SubmitAutoGradeFeedbackInput`, `UpdateAllocationRuleInput`, `UpdateAssignmentInput`,
`UpdateDiscussionThreadReadStateInput`, `UpdateGradebookGroupFilterInput`,
`UpdateInstitutionalTagArchivedStateInput`,
`UpdateInstitutionalTagCategoryArchivedStateInput`, `UpdateInstitutionalTagCategoryInput`,
`UpdateInstitutionalTagInput`, `UpdateInternalSettingInput`,
`UpdateLearningOutcomeGroupInput`, `UpdateMyInboxSettingsInput`,
`UpdateOutcomeCalculationMethodInput`, `UpdateOutcomeProficiencyInput`,
`UpdateRubricAssessmentReadStateInput`, `UpdateSpeedGraderSettingsInput`,
`UpdateSplitScreenViewDeeplyNestedAlertInput`, `UpdateSubmissionStickerInput`,
`UpdateSubmissionStudentEnteredScoreInput`, `UpdateSubmissionsGradeStatusInput`,
`UpsertStandardGradeStatusInput`, `UserGroupMembershipsFilterInput`

## All unreferenced types, including input objects

`AIGradeCriterionResult`, `AIGradeRating`, `AIGradeResult`, `AccountEdge`,
`AccountUsersFilter`, `AccountUsersSortField`, `AccountUsersSortInput`, `ActivityStream`,
`AiFeedbackTypeEnum`, `AllocationRuleEdge`, `AllowProvisionalGradingType`,
`AnonymousStudentIdentity`, `ApplyInstitutionalTagInput`, `ApplyInstitutionalTagPayload`,
`AssetString`, `AssignedDates`, `AssignmentEdge`, `AssignmentModeratedGradingUpdate`,
`AssignmentRubricAssessment`, `AssignmentTargetSortField`, `AssignmentTargetSortOrder`,
`AssignmentTypeEnum`, `AssignmentsConnectionInterface`, `AuditEvent`, `AuditEventConnection`,
`AuditEventEdge`, `AuditEventExternalTool`, `AuditEventQuiz`, `AuditEventRole`,
`AuditEventType`, `AuditEventUser`, `AuditLogs`, `AutoGradeEligibility`, `AutoGradeIssue`,
`AutoGradeSubmissionInput`, `AutoGradeSubmissionPayload`, `AutoLeaderPolicy`,
`AutoLeaderType`, `CommentBankItemEdge`, `ConversationMessageEdge`,
`ConversationParticipantEdge`, `CourseDashboardCard`, `CourseDashboardCardLink`, `CourseEdge`,
`CourseGradeStatus`, `CourseProgression`, `CourseRequirements`, `CourseSectionsFilter`,
`CourseWorkSubmissionsOrderField`, `CourseWorkflowState`, `CreateAssignmentInput`,
`CreateAssignmentPayload`, `CreateGroupInSetInput`, `CreateGroupInSetPayload`,
`CreateGroupSetInput`, `CreateGroupSetPayload`, `CreateInstitutionalTagCategoryInput`,
`CreateInstitutionalTagCategoryPayload`, `CreateInstitutionalTagInput`,
`CreateInstitutionalTagPayload`, `CreateInternalSettingInput`, `CreateInternalSettingPayload`,
`CreateModuleInput`, `CreateModulePayload`, `CreateOutcomeCalculationMethodInput`,
`CreateOutcomeCalculationMethodPayload`, `CreateOutcomeProficiencyInput`,
`CreateOutcomeProficiencyPayload`, `CreateSubmissionDraftInput`,
`CreateSubmissionDraftPayload`, `CreateSubmissionInput`, `CreateSubmissionPayload`,
`CustomGradeStatusEdge`, `DashboardObserveeFilter`, `DeleteAllocationRuleInput`,
`DeleteAllocationRulePayload`, `DeleteConversationMessagesInput`,
`DeleteConversationMessagesPayload`, `DeleteDiscussionTopicInput`,
`DeleteDiscussionTopicPayload`, `DeleteInternalSettingInput`, `DeleteInternalSettingPayload`,
`DeleteOutcomeCalculationMethodInput`, `DeleteOutcomeCalculationMethodPayload`,
`DeleteOutcomeProficiencyInput`, `DeleteOutcomeProficiencyPayload`,
`DeleteSubmissionCommentInput`, `DeleteSubmissionCommentPayload`,
`DeleteSubmissionDraftInput`, `DeleteSubmissionDraftPayload`, `DiscussionEdge`,
`DiscussionEntryEdge`, `DiscussionParticipantEdge`, `DiscussionsConnectionInterface`,
`DismissAccountNotificationInput`, `DismissAccountNotificationPayload`, `EligibilityIssue`,
`EligibilityIssueLevel`, `ExternalToolEdge`, `ExternalToolPlacements`,
`ExternalToolsConnectionInterface`, `FileEdge`, `FilesConnectionInterface`, `FolderEdge`,
`GradeState`, `GraderIdentity`, `GraderIdentityConnection`, `GraderIdentityEdge`,
`GradesEdge`, `GradesEnrollmentFilter`, `GradingPeriodEdge`, `GradingRole`, `GroupEdge`,
`GroupMembershipState`, `GroupSetContextType`, `GroupSetEdge`, `GroupState`,
`HideAssignmentGradesForSectionsInput`, `HideAssignmentGradesForSectionsPayload`,
`HideAssignmentGradesInput`, `HideAssignmentGradesPayload`, `ISO8601Duration`,
`InboxSettings`, `InstitutionalTag`, `InstitutionalTagAssociation`,
`InstitutionalTagCategory`, `InstitutionalTagCategoryConnection`,
`InstitutionalTagCategoryEdge`, `InstitutionalTagConnection`, `InstitutionalTagEdge`,
`InstitutionalTagUsersSortDirection`, `InstitutionalTagUsersSortField`,
`InstitutionalTagUsersSortInput`, `InstitutionalTagWorkflowState`,
`InstructorWithEnrollmentsEdge`, `InternalSetting`, `LearningOutcomeGroupEdge`,
`LegacyIDInterface`, `Lockable`, `LtiAssetProcessorEdge`, `LtiAssetReportEdge`,
`MediaTrackWorkflowState`, `MessagePermissions`, `MessageableContextEdge`,
`MessageableUserEdge`, `ModeratedGrading`, `ModuleCompletionStatus`, `ModuleFilterInput`,
`ModuleItemFilter`, `ModuleProgressionConnection`, `ModuleProgressionEdge`,
`ModuleProgressionStatistics`, `MutationLog`, `MutationLogConnection`, `MutationLogEdge`,
`OnlineSubmissionType`, `OutcomeCalculationMethod`, `OutcomeProficiencyRatingCreate`,
`PageEdge`, `PagesConnectionInterface`, `PeerReviewDates`, `PlacementsInterface`,
`PostAssignmentGradesForSectionsInput`, `PostAssignmentGradesForSectionsPayload`,
`PostDraftSubmissionCommentInput`, `PostDraftSubmissionCommentPayload`,
`PostPolicyConnection`, `PostPolicyEdge`, `ProficiencyRatingEdge`, `ProgressContext`,
`ProvisionalGrade`, `ProvisionalGradeConnection`, `ProvisionalGradeEdge`, `QuizEdge`,
`QuizSubmission`, `QuizSubmissionConnection`, `QuizSubmissionEdge`,
`QuizzesConnectionInterface`, `RemoveInstitutionalTagInput`, `RemoveInstitutionalTagPayload`,
`RubricAssessmentEdge`, `RubricEdge`, `SaveRubricAssessmentInput`,
`SaveRubricAssessmentPayload`, `SectionEdge`, `SelectProvisionalGradeInput`,
`SelectProvisionalGradePayload`, `SelfSignupPolicy`, `SetCoursePostPolicyInput`,
`SetCoursePostPolicyPayload`, `SetModuleItemCompletionInput`,
`SetModuleItemCompletionPayload`, `SetRubricSelfAssessmentInput`,
`SetRubricSelfAssessmentPayload`, `SpeedGraderSettings`, `StandardGradeStatusEdge`, `Sticker`,
`StreamSummaryItem`, `SubmissionCommentEdge`, `SubmissionHistoryEdge`,
`SubmissionHistoryOrder`, `SubmissionHistoryOrderField`, `SubmissionSearchOrder`,
`SubmissionSearchOrderField`, `SubmissionStatusTagType`, `SubmitAutoGradeFeedbackInput`,
`SubmitAutoGradeFeedbackPayload`, `Timestamped`, `TurnitinContext`,
`UpdateAllocationRuleInput`, `UpdateAllocationRulePayload`, `UpdateAssignmentInput`,
`UpdateAssignmentPayload`, `UpdateDiscussionThreadReadStateInput`,
`UpdateDiscussionThreadReadStatePayload`, `UpdateGradebookGroupFilterInput`,
`UpdateGradebookGroupFilterPayload`, `UpdateInstitutionalTagArchivedStateInput`,
`UpdateInstitutionalTagArchivedStatePayload`,
`UpdateInstitutionalTagCategoryArchivedStateInput`,
`UpdateInstitutionalTagCategoryArchivedStatePayload`, `UpdateInstitutionalTagCategoryInput`,
`UpdateInstitutionalTagCategoryPayload`, `UpdateInstitutionalTagInput`,
`UpdateInstitutionalTagPayload`, `UpdateInternalSettingInput`, `UpdateInternalSettingPayload`,
`UpdateLearningOutcomeGroupInput`, `UpdateLearningOutcomeGroupPayload`,
`UpdateMyInboxSettingsInput`, `UpdateMyInboxSettingsPayload`,
`UpdateOutcomeCalculationMethodInput`, `UpdateOutcomeCalculationMethodPayload`,
`UpdateOutcomeProficiencyInput`, `UpdateOutcomeProficiencyPayload`,
`UpdateRubricAssessmentReadStateInput`, `UpdateRubricAssessmentReadStatePayload`,
`UpdateSpeedGraderSettingsInput`, `UpdateSpeedGraderSettingsPayload`,
`UpdateSplitScreenViewDeeplyNestedAlertInput`,
`UpdateSplitScreenViewDeeplyNestedAlertPayload`, `UpdateSubmissionStickerInput`,
`UpdateSubmissionStickerPayload`, `UpdateSubmissionStudentEnteredScoreInput`,
`UpdateSubmissionStudentEnteredScorePayload`, `UpdateSubmissionsGradeStatusInput`,
`UpdateSubmissionsGradeStatusPayload`, `UpsertStandardGradeStatusInput`,
`UpsertStandardGradeStatusPayload`, `UserEdge`, `UserGroupMembershipsFilterInput`,
`VericiteContext`, `VericiteData`

## Unselected fields by parent type

* **AIGradeCriterionResult** `comments`, `description`, `id`, `rating`, `responseId`
* **AIGradeRating** `description`, `id`, `rating`, `reasoning`
* **AIGradeResult** `_id`, `attempt`, `createdAt`, `errorMessage`, `gradeData`, `gradingAttempts`, `updatedAt`
* **Account** `coursesConnection`, `id`, `institutionalTagCategoriesConnection`, `institutionalTagsConnection`, `name`, `outcomeCalculationMethod`, `outcomeProficiency`, `proficiencyRatingsConnection`, `rubricsConnection`, `sisId`, `subAccountsConnection`, `usersConnection`, `workflowState`
* **AccountConnection** `edges`
* **AccountEdge** `cursor`, `node`
* **AccountNotification** `accountId`, `createdAt`, `icon`, `updatedAt`
* **ActivityStream** `summary`
* **AllocationError** `assignmentId`
* **AllocationRule** `assignmentId`, `courseId`, `createdAt`, `id`, `updatedAt`, `workflowState`
* **AllocationRuleConnection** `edges`
* **AllocationRuleEdge** `cursor`, `node`
* **AnonymousStudentIdentity** `anonymousId`, `name`, `position`
* **ApplyInstitutionalTagPayload** `errors`, `institutionalTagAssociation`
* **AssessmentRequest** `submissionComments`
* **AssetString** `assetString`
* **AssignedDates** `assignedToDates`
* **Assignment** `allowGoogleDocsSubmission`, `allowProvisionalGrading`, `anonymousInstructorAnnotations`, `anonymousStudentIdentities`, `assessmentRequestsForUser`, `assignmentTargetConnection`, `assignmentType`, `assignmentVisibility`, `autoGradeAssignmentErrors`, `autoGradeAssignmentIssues`, `autoGradeEligibility`, `canUpdateRubricSelfAssessment`, `dueDateRequired`, `expectsExternalSubmission`, `gradeAsGroup`, `gradeByQuestionEnabled`, `gradedSubmissionsExist`, `graderIdentitiesConnection`, `gradesPublishedAt`, `gradingRole`, `gradingStandardId`, `groupSubmissionsConnection`, `hasMultipleDueDates`, `hasPlagiarismTool`, `hasRubric`, `moderatedGrading`, `moduleItems`, `muted`, `needsGradingCount`, `newQuizzesAnonymousParticipants`, `parentAssignment`, `parentAssignmentId`, `postPolicy`, `provisionalGradingLocked`, `rubricAssessment`, `rubricUpdateUrl`, `submissionsDownloads`, `supportsGradeByQuestion`, `timeZoneEdited`, `totalGradedSubmissions`, `totalSubmissions`, `type`
* **AssignmentConnection** `edges`
* **AssignmentEdge** `cursor`, `node`
* **AssignmentGroup** `assignmentsConnection`, `createdAt`, `updatedAt`
* **AssignmentOverride** `allDay`, `allDayDate`, `assignment`, `assignmentId`, `createdAt`, `updatedAt`
* **AssignmentOverrideConnection** `pageInfo`
* **AssignmentRubricAssessment** `assessmentsCount`
* **AssignmentsConnectionInterface** `assignmentsConnection`
* **AuditEvent** `_id`, `createdAt`, `eventType`, `externalTool`, `payload`, `quiz`, `updatedAt`, `user`
* **AuditEventConnection** `edges`, `nodes`, `pageInfo`
* **AuditEventEdge** `cursor`, `node`
* **AuditEventExternalTool** `_id`, `name`, `role`
* **AuditEventQuiz** `_id`, `name`, `role`
* **AuditEventUser** `_id`, `name`, `role`
* **AuditLogs** `mutationLogs`
* **AutoGradeEligibility** `issues`
* **AutoGradeIssue** `message`
* **AutoGradeSubmissionPayload** `error`, `errors`, `progress`
* **CommentBankItem** `assignmentId`, `courseId`, `createdAt`, `id`, `updatedAt`, `userId`
* **CommentBankItemConnection** `edges`
* **CommentBankItemEdge** `cursor`, `node`
* **CommunicationChannel** `createdAt`, `id`, `updatedAt`
* **ContentTag** `createdAt`, `cursor`, `id`, `updatedAt`
* **ConversationMessage** `attachmentsConnection`, `conversationId`
* **ConversationMessageConnection** `edges`
* **ConversationMessageEdge** `cursor`, `node`
* **ConversationParticipant** `messages`, `subscribed`, `updatedAt`, `userId`
* **ConversationParticipantConnection** `edges`
* **ConversationParticipantEdge** `cursor`, `node`
* **Course** `activityStream`, `assignmentPostPolicies`, `availableModerators`, `availableModeratorsCount`, `careerLearningLibraryOnly`, `createdAt`, `customGradeStatusesConnection`, `dashboardCard`, `gradeStatuses`, `groupsConnection`, `horizonCourse`, `imageUrl`, `moduleProgressionStatistics`, `outcomeCalculationMethod`, `postPolicy`, `state`, `syllabusBody`, `updatedAt`, `usersConnectionCount`
* **CourseConnection** `edges`, `pageInfo`
* **CourseDashboardCard** `assetString`, `canChangeCoursePublishState`, `canManage`, `canReadAnnouncements`, `color`, `courseCode`, `defaultView`, `enrollmentState`, `enrollmentType`, `frontPageTitle`, `href`, `image`, `isFavorited`, `isHomeroom`, `isK5Subject`, `links`, `longName`, `observee`, `originalName`, `pagesUrl`, `position`, `published`, `shortName`, `subtitle`, `term`, `useClassicFont`
* **CourseDashboardCardLink** `cssClass`, `hidden`, `icon`, `label`, `path`
* **CourseEdge** `cursor`, `node`
* **CourseProgression** `incompleteModulesConnection`, `requirements`
* **CourseRequirements** `completed`, `completionPercentage`, `total`
* **CourseSettings** `allowFinalGradeOverride`, `allowStudentAnonymousDiscussionTopics`, `allowStudentDiscussionEditing`, `allowStudentDiscussionReporting`, `allowStudentDiscussionTopics`, `allowStudentForumAttachments`, `allowStudentOrganizedGroups`, `bannerImageId`, `bannerImageUrl`, `conditionalRelease`, `courseColor`, `defaultDueTime`, `filterSpeedGraderByStudentGroup`, `friendlyName`, `gradePassbackSetting`, `gradingStandardEnabled`, `gradingStandardId`, `hideDistributionGraphs`, `hideFinalGrades`, `hideSectionsOnCourseUsersPage`, `homePageAnnouncementLimit`, `homeroomCourse`, `imageId`, `imageUrl`, `lockAllAnnouncements`, `restrictQuantitativeData`, `restrictStudentFutureView`, `restrictStudentPastView`, `showAnnouncementsOnHomePage`, `syllabusCourseSummary`, `usageRightsRequired`
* **CreateAllocationRulePayload** `errors`
* **CreateAssignmentPayload** `assignment`, `errors`
* **CreateGroupInSetPayload** `errors`, `group`
* **CreateGroupSetPayload** `errors`, `groupSet`
* **CreateInstitutionalTagCategoryPayload** `errors`, `institutionalTagCategory`
* **CreateInstitutionalTagPayload** `errors`, `institutionalTag`
* **CreateInternalSettingPayload** `errors`, `internalSetting`
* **CreateModulePayload** `errors`, `module`
* **CreateOutcomeCalculationMethodPayload** `errors`, `outcomeCalculationMethod`
* **CreateOutcomeProficiencyPayload** `errors`, `outcomeProficiency`
* **CreateSubmissionDraftPayload** `errors`, `submissionDraft`
* **CreateSubmissionPayload** `errors`, `submission`
* **CustomGradeStatus** `id`
* **CustomGradeStatusConnection** `edges`, `pageInfo`
* **CustomGradeStatusEdge** `cursor`, `node`
* **DateHash** `peerReviewDates`
* **DeleteAllocationRulePayload** `allocationRuleId`, `errors`
* **DeleteConversationMessagesPayload** `conversationMessageIds`, `errors`
* **DeleteDiscussionTopicPayload** `discussionTopicId`, `errors`
* **DeleteInternalSettingPayload** `errors`, `internalSettingId`
* **DeleteOutcomeCalculationMethodPayload** `errors`, `outcomeCalculationMethodId`
* **DeleteOutcomeProficiencyPayload** `errors`, `outcomeProficiencyId`
* **DeleteSubmissionCommentPayload** `errors`, `submissionComment`
* **DeleteSubmissionDraftPayload** `errors`, `submissionDraftIds`
* **Discussion** `lastReplyAt`, `modules`, `pointsPossible`, `position`, `rootEntriesTotalPages`, `sortByRating`, `type`
* **DiscussionConnection** `edges`
* **DiscussionEdge** `cursor`, `node`
* **DiscussionEntry** `discussionTopic`, `discussionTopicId`, `previewMessage`, `rootEntry`
* **DiscussionEntryConnection** `edges`
* **DiscussionEntryCounts** `deletedCount`
* **DiscussionEntryEdge** `cursor`, `node`
* **DiscussionParticipant** `hasUnreadPinnedEntry`, `showPinnedEntries`, `workflowState`
* **DiscussionParticipantConnection** `edges`
* **DiscussionParticipantEdge** `cursor`, `node`
* **DiscussionsConnectionInterface** `discussionsConnection`
* **DismissAccountNotificationPayload** `errors`
* **EligibilityIssue** `level`, `message`
* **Enrollment** `assetString`, `createdAt`, `endAt`, `enrollmentState`, `invitationSentAt`, `limitPrivilegesToCourseSection`, `sisImportId`, `sisSectionId`, `startAt`, `updatedAt`, `userId`
* **ExternalTool** `canDuplicate`, `canManageAssignTo`, `createdAt`, `isLockedByMasterCourse`, `modules`, `pointsPossible`, `published`, `state`, `title`, `type`, `updatedAt`
* **ExternalToolConnection** `edges`
* **ExternalToolEdge** `cursor`, `node`
* **ExternalToolPlacements** `canvasIconClass`, `iconUrl`, `messageType`, `text`, `url`
* **ExternalToolSettings** `homeworkSubmission`, `selectionHeight`, `selectionWidth`, `text`
* **ExternalToolsConnectionInterface** `externalToolsConnection`
* **ExternalUrl** `_id`, `canDuplicate`, `canManageAssignTo`, `createdAt`, `isLockedByMasterCourse`, `modules`, `pointsPossible`, `published`, `type`, `updatedAt`
* **File** `canManageAssignTo`, `createdAt`, `modules`, `pointsPossible`, `sizeBytes`, `title`, `type`, `updatedAt`, `viewedAt`, `wordCount`
* **FileConnection** `edges`
* **FileEdge** `cursor`, `node`
* **FilesConnectionInterface** `filesConnection`
* **Folder** `contextId`, `contextType`, `createdAt`, `currentlyLocked`, `files`, `filesCount`, `foldersCount`, `hidden`, `lockAt`, `locked`, `parentFolder`, `parentFolderId`, `position`, `rootFolder`, `subFolders`, `unlockAt`, `updatedAt`
* **FolderConnection** `edges`, `pageInfo`
* **FolderEdge** `cursor`, `node`
* **GraderIdentity** `anonymousId`, `name`, `position`
* **GraderIdentityConnection** `edges`, `nodes`, `pageInfo`
* **GraderIdentityEdge** `cursor`, `node`
* **Grades** `assignmentGroup`, `enrollment`, `finalGrade`, `finalScore`, `gradingPeriod`, `htmlUrl`, `state`
* **GradesConnection** `edges`, `pageInfo`
* **GradesEdge** `cursor`, `node`
* **GradingPeriod** `isClosed`
* **GradingPeriodConnection** `edges`, `pageInfo`
* **GradingPeriodEdge** `cursor`, `node`
* **GradingStandard** `contextCode`, `contextId`, `contextType`, `createdAt`, `migrationId`, `rootAccountId`, `updatedAt`, `usageCount`, `userId`, `version`, `workflowState`
* **Group** `activityStream`, `createdAt`, `member`, `membersConnection`, `sisId`, `state`, `updatedAt`
* **GroupConnection** `edges`, `pageInfo`
* **GroupEdge** `cursor`, `node`
* **GroupMembership** `_id`, `createdAt`, `state`, `updatedAt`, `user`
* **GroupMembershipConnection** `nodes`, `pageInfo`
* **GroupMembershipEdge** `cursor`
* **GroupSet** `autoLeader`, `groupsConnection`, `memberLimit`, `nonCollaborative`, `selfSignup`, `sisId`
* **GroupSetConnection** `edges`, `pageInfo`
* **GroupSetEdge** `cursor`, `node`
* **HideAssignmentGradesForSectionsPayload** `assignment`, `errors`, `progress`, `sections`
* **HideAssignmentGradesPayload** `assignment`, `errors`, `progress`, `sections`
* **InboxSettings** `_id`, `createdAt`, `outOfOfficeFirstDate`, `outOfOfficeLastDate`, `outOfOfficeMessage`, `outOfOfficeSubject`, `signature`, `updatedAt`, `useOutOfOffice`, `useSignature`, `userId`
* **InstitutionalTag** `_id`, `associationsCount`, `category`, `createdAt`, `description`, `id`, `name`, `updatedAt`, `usersConnection`, `workflowState`
* **InstitutionalTagAssociation** `_id`, `createdAt`, `id`, `tag`, `updatedAt`, `user`
* **InstitutionalTagCategory** `_id`, `associationsCount`, `createdAt`, `description`, `id`, `name`, `tagsConnection`, `updatedAt`, `workflowState`
* **InstitutionalTagCategoryConnection** `edges`, `nodes`, `pageInfo`
* **InstitutionalTagCategoryEdge** `cursor`, `node`
* **InstitutionalTagConnection** `edges`, `nodes`, `pageInfo`
* **InstitutionalTagEdge** `cursor`, `node`
* **InstructorWithEnrollmentsConnection** `edges`
* **InstructorWithEnrollmentsEdge** `cursor`, `node`
* **InternalSetting** `_id`, `createdAt`, `id`, `name`, `secret`, `updatedAt`, `value`
* **LearningOutcome** `createdAt`, `id`, `updatedAt`, `vendorGuid`
* **LearningOutcomeGroup** `canEdit`, `childGroupsCount`, `id`
* **LearningOutcomeGroupConnection** `edges`
* **LearningOutcomeGroupEdge** `cursor`, `node`
* **LegacyIDInterface** `_id`
* **LockInfo** `canView`, `lockAt`, `lockedObject`, `module`, `unlockAt`
* **LtiAsset** `_id`, `submissionId`
* **LtiAssetProcessorConnection** `edges`, `pageInfo`
* **LtiAssetProcessorEdge** `cursor`, `node`
* **LtiAssetReport** `reportType`
* **LtiAssetReportConnection** `edges`
* **LtiAssetReportEdge** `cursor`, `node`
* **MediaObject** `thumbnailUrl`
* **MediaSource** `fileExt`, `isOriginal`, `size`
* **MediaTrack** `asr`, `mediaObject`, `webvttContent`, `workflowState`
* **MessagePermissions** `sendMessages`, `sendMessagesAll`
* **MessageableContext** `avatarUrl`, `itemCount`, `permissions`
* **MessageableContextConnection** `edges`
* **MessageableContextEdge** `cursor`, `node`
* **MessageableUser** `commonGroupsConnection`
* **MessageableUserConnection** `edges`
* **MessageableUserEdge** `cursor`, `node`
* **ModeratedGrading** `enabled`, `finalGrader`, `finalGraderAnonymousId`, `graderCommentsVisibleToGraders`, `graderCount`, `graderNamesVisibleToFinalGrader`, `gradersAnonymousToGraders`
* **Module** `createdAt`, `estimatedDuration`, `updatedAt`
* **ModuleExternalTool** `_id`, `canDuplicate`, `canManageAssignTo`, `createdAt`, `domain`, `isLockedByMasterCourse`, `modules`, `pointsPossible`, `published`, `type`, `updatedAt`
* **ModuleItem** `createdAt`, `estimatedDuration`, `module`, `next`, `nextItemsConnection`, `previous`, `previousItemsConnection`, `updatedAt`
* **ModuleItemConnection** `nodes`
* **ModuleItemInterface** `canDuplicate`, `canManageAssignTo`, `canUnpublish`, `graded`, `isLockedByMasterCourse`, `modules`, `pointsPossible`, `published`, `title`, `type`
* **ModuleProgression** `contextModule`, `createdAt`, `current`, `evaluatedAt`, `incompleteItemsConnection`, `module`, `updatedAt`, `user`
* **ModuleProgressionConnection** `edges`, `nodes`, `pageInfo`
* **ModuleProgressionEdge** `cursor`, `node`
* **ModuleProgressionStatistics** `completedModulesCount`, `inProgressModulesCount`, `lockedModulesCount`, `totalModulesCount`
* **Mutation** `applyInstitutionalTag`, `autoGradeSubmission`, `createAssignment`, `createGroupInSet`, `createGroupSet`, `createInstitutionalTag`, `createInstitutionalTagCategory`, `createInternalSetting`, `createModule`, `createOutcomeCalculationMethod`, `createOutcomeProficiency`, `createSubmission`, `createSubmissionDraft`, `deleteAllocationRule`, `deleteConversationMessages`, `deleteDiscussionTopic`, `deleteInternalSetting`, `deleteOutcomeCalculationMethod`, `deleteOutcomeProficiency`, `deleteSubmissionComment`, `deleteSubmissionDraft`, `dismissAccountNotification`, `hideAssignmentGrades`, `hideAssignmentGradesForSections`, `postAssignmentGradesForSections`, `postDraftSubmissionComment`, `removeInstitutionalTag`, `saveRubricAssessment`, `selectProvisionalGrade`, `setCoursePostPolicy`, `setModuleItemCompletion`, `setRubricSelfAssessment`, `submitAutoGradeFeedback`, `updateAllocationRule`, `updateAssignment`, `updateDiscussionThreadReadState`, `updateGradebookGroupFilter`, `updateInstitutionalTag`, `updateInstitutionalTagArchivedState`, `updateInstitutionalTagCategory`, `updateInstitutionalTagCategoryArchivedState`, `updateInternalSetting`, `updateLearningOutcomeGroup`, `updateMyInboxSettings`, `updateOutcomeCalculationMethod`, `updateOutcomeProficiency`, `updateRubricAssessmentReadState`, `updateSpeedGraderSettings`, `updateSplitScreenViewDeeplyNestedAlert`, `updateSubmissionGradeStatus`, `updateSubmissionSticker`, `updateSubmissionStudentEnteredScore`, `upsertStandardGradeStatus`
* **MutationLog** `assetString`, `mutationId`, `mutationName`, `params`, `realUser`, `timestamp`, `user`
* **MutationLogConnection** `edges`, `nodes`, `pageInfo`
* **MutationLogEdge** `cursor`, `node`
* **Node** `id`
* **Notification** `createdAt`, `id`, `updatedAt`, `workflowState`
* **NotificationPolicy** `_id`, `createdAt`, `id`, `updatedAt`
* **OutcomeAlignment** `contentId`, `contextId`, `contextType`, `createdAt`, `learningOutcomeId`, `moduleId`, `updatedAt`
* **OutcomeCalculationMethod** `_id`, `calculationInt`, `calculationMethod`, `contextId`, `contextType`, `id`, `locked`
* **OutcomeFriendlyDescriptionType** `contextId`, `contextType`, `createdAt`, `id`, `learningOutcomeId`, `updatedAt`, `workflowState`
* **OutcomeProficiency** `_id`, `contextId`, `contextType`, `id`, `locked`, `masteryPoints`
* **Page** `createdAt`, `modules`, `pointsPossible`, `todoDate`, `type`, `updatedAt`
* **PageConnection** `edges`
* **PageEdge** `cursor`, `node`
* **PagesConnectionInterface** `pagesConnection`
* **PeerReviewDates** `dueAt`, `lockAt`, `unlockAt`
* **PeerReviewSubAssignment** `allocationRules`, `allowGoogleDocsSubmission`, `allowProvisionalGrading`, `allowedExtensions`, `anonymousInstructorAnnotations`, `anonymousStudentIdentities`, `assessmentRequestsForCurrentUser`, `assessmentRequestsForUser`, `assignedStudents`, `assignedToDates`, `assignmentGroup`, `assignmentOverrides`, `assignmentTargetConnection`, `assignmentType`, `assignmentVisibility`, `autoGradeAssignmentErrors`, `autoGradeAssignmentIssues`, `autoGradeEligibility`, `canDuplicate`, `canManageAssignTo`, `canUnpublish`, `canUpdateRubricSelfAssessment`, `checkpoints`, `course`, `createdAt`, `description`, `discussion`, `dueDateRequired`, `expectsExternalSubmission`, `expectsSubmission`, `gradeAsGroup`, `gradeByQuestionEnabled`, `graded`, `gradedSubmissionsExist`, `graderIdentitiesConnection`, `gradesPublishedAt`, `gradingPeriodId`, `gradingRole`, `gradingStandard`, `gradingStandardId`, `groupSet`, `groupSubmissionsConnection`, `hasGroupCategory`, `hasMultipleDueDates`, `hasPlagiarismTool`, `hasRubric`, `hasSubAssignments`, `id`, `importantDates`, `isLockedByMasterCourse`, `isNewQuiz`, `lockInfo`, `ltiAssetProcessorsConnection`, `moderatedGrading`, `moduleItems`, `modules`, `muted`, `mySubAssignmentSubmissionsConnection`, `needsGradingCount`, `newQuizzesAnonymousParticipants`, `nonDigitalSubmission`, `onlyVisibleToOverrides`, `originalityReportVisibility`, `parentAssignment`, `parentAssignmentId`, `peerReviewSubAssignment`, `peerReviews`, `postPolicy`, `postToSis`, `provisionalGradingLocked`, `quiz`, `restrictQuantitativeData`, `rubric`, `rubricAssessment`, `rubricAssociation`, `rubricSelfAssessmentEnabled`, `rubricUpdateUrl`, `scheduledPost`, `scoreStatistic`, `sisId`, `state`, `submissionsConnection`, `submissionsDownloads`, `supportsGradeByQuestion`, `suppressAssignment`, `timeZoneEdited`, `title`, `totalGradedSubmissions`, `totalSubmissions`, `type`, `updatedAt`, `visibleToEveryone`
* **Placements** `editorButton`, `resourceSelection`, `title`, `url`
* **PlacementsInterface** `placements`
* **PostAssignmentGradesForSectionsPayload** `assignment`, `errors`, `progress`, `sections`
* **PostAssignmentGradesPayload** `assignment`, `errors`, `sections`
* **PostDraftSubmissionCommentPayload** `errors`, `submissionComment`
* **PostPolicy** `_id`, `assignment`, `course`, `id`
* **PostPolicyConnection** `edges`, `nodes`, `pageInfo`
* **PostPolicyEdge** `cursor`, `node`
* **ProficiencyRatingConnection** `edges`
* **ProficiencyRatingEdge** `cursor`, `node`
* **Progress** `completion`, `context`, `createdAt`, `id`, `message`, `tag`, `updatedAt`
* **ProvisionalGrade** `_id`, `final`, `grade`, `score`, `scorerAnonymousId`, `selected`
* **ProvisionalGradeConnection** `edges`, `nodes`, `pageInfo`
* **ProvisionalGradeEdge** `cursor`, `node`
* **Query** `assignmentGroup`, `auditLogs`, `folder`, `institutionalTag`, `institutionalTagCategory`, `internalSetting`, `internalSettings`, `learningOutcome`, `moduleItem`, `myInboxSettings`, `outcomeCalculationMethod`, `outcomeProficiency`, `peerReviewSubAssignment`, `term`, `user`
* **Quiz** `anonymousSubmissions`, `createdAt`, `modules`, `type`, `updatedAt`
* **QuizConnection** `edges`
* **QuizEdge** `cursor`, `node`
* **QuizSubmission** `_id`, `attempt`, `createdAt`, `extraAttempts`, `extraTime`, `finishedAt`, `fudgePoints`, `keptScore`, `manuallyScored`, `quizPointsPossible`, `quizVersion`, `score`, `startedAt`, `updatedAt`, `versionNumber`, `workflowState`
* **QuizSubmissionConnection** `edges`, `nodes`, `pageInfo`
* **QuizSubmissionEdge** `cursor`, `node`
* **QuizzesConnectionInterface** `quizzesConnection`
* **RemoveInstitutionalTagPayload** `errors`, `institutionalTagAssociation`
* **Rubric** `id`
* **RubricAssessment** `isCurrentUser`, `updatedAt`, `user`
* **RubricAssessmentConnection** `edges`, `pageInfo`
* **RubricAssessmentEdge** `cursor`, `node`
* **RubricAssessmentRating** `commentsEnabled`
* **RubricAssociation** `savedComments`
* **RubricConnection** `edges`
* **RubricEdge** `cursor`, `node`
* **SaveRubricAssessmentPayload** `errors`, `rubricAssessment`, `rubricAssociation`, `submission`
* **ScheduledPost** `_id`
* **Section** `allStudents`, `gradesPosted`, `gradesPresent`, `sisId`, `students`
* **SectionConnection** `edges`
* **SectionEdge** `cursor`, `node`
* **SelectProvisionalGradePayload** `errors`, `provisionalGrade`
* **SetCoursePostPolicyPayload** `errors`, `postPolicy`
* **SetModuleItemCompletionPayload** `errors`, `moduleItem`
* **SetOverrideScorePayload** `errors`
* **SetOverrideStatusPayload** `grades`
* **SetRubricSelfAssessmentPayload** `errors`
* **SpeedGraderSettings** `gradeByQuestion`
* **StandardGradeStatus** `id`
* **StandardGradeStatusConnection** `edges`, `pageInfo`
* **StandardGradeStatusEdge** `cursor`, `node`
* **StreamSummaryItem** `count`, `notificationCategory`, `type`, `unreadCount`
* **SubAssignmentSubmission** `cachedDueDate`, `customGradeStatusId`, `deductedPoints`, `late`, `latePolicyStatus`, `missing`, `secondsLate`, `statusTag`, `submittedAt`
* **SubHeader** `canDuplicate`, `canManageAssignTo`, `canUnpublish`, `graded`, `isLockedByMasterCourse`, `modules`, `pointsPossible`, `published`, `type`
* **Submission** `aiGradeResult`, `attachment`, `auditEventsConnection`, `autoGradeEligibility`, `autoGradeSubmissionErrors`, `autoGradeSubmissionIssues`, `createdAt`, `customGradeStatusId`, `enrollmentsConnection`, `externalToolUrl`, `extraAttempts`, `feedbackForCurrentAttempt`, `gradeHidden`, `gradedAnonymously`, `groupId`, `hasOriginalityReport`, `hasPostableComments`, `hasProvisionalGradeByCurrentUser`, `hasSubAssignmentSubmissions`, `lastCommentedByUserAt`, `originalityData`, `posted`, `postedAt`, `previewUrl`, `provisionalGradesConnection`, `proxySubmitterId`, `resourceLinkLookupUuid`, `secondsLate`, `status`, `statusTag`, `submissionCommentDownloadUrl`, `submissionDraft`, `submissionQuizHistoriesConnection`, `turnitinData`, `unreadCommentCount`, `vericiteData`, `wordCount`
* **SubmissionComment** `authorVisibleName`, `draft`, `mediaCommentId`, `provisional`, `publishable`
* **SubmissionCommentConnection** `edges`
* **SubmissionCommentEdge** `cursor`, `node`
* **SubmissionDraft** `submissionAttempt`
* **SubmissionEdge** `cursor`
* **SubmissionHistory** `aiGradeResult`, `anonymousId`, `assignedAssessments`, `assignment`, `assignmentId`, `attachment`, `attachments`, `attempt`, `autoGradeResultPresent`, `body`, `cachedDueDate`, `commentsConnection`, `createdAt`, `customGradeStatus`, `customGradeStatusId`, `deductedPoints`, `enteredGrade`, `enteredScore`, `excused`, `externalToolUrl`, `extraAttempts`, `feedbackForCurrentAttempt`, `grade`, `gradeHidden`, `gradeMatchesCurrentSubmission`, `gradedAnonymously`, `gradedAt`, `gradingStatus`, `groupId`, `hasOriginalityReport`, `hasPostableComments`, `hasProvisionalGradeByCurrentUser`, `hasSubAssignmentSubmissions`, `hasUnreadRubricAssessment`, `hideGradeFromStudent`, `lastCommentedByUserAt`, `late`, `latePolicyStatus`, `mediaObject`, `missing`, `originalityData`, `posted`, `postedAt`, `previewUrl`, `proxySubmitter`, `proxySubmitterId`, `redoRequest`, `resourceLinkLookupUuid`, `rootId`, `rubricAssessmentsConnection`, `score`, `secondsLate`, `state`, `status`, `statusTag`, `sticker`, `subAssignmentSubmissions`, `submissionCommentDownloadUrl`, `submissionDraft`, `submissionStatus`, `submissionType`, `submittedAt`, `turnitinData`, `unreadCommentCount`, `updatedAt`, `url`, `user`, `vericiteData`, `wordCount`
* **SubmissionHistoryConnection** `edges`, `pageInfo`
* **SubmissionHistoryEdge** `cursor`, `node`
* **SubmissionInterface** `aiGradeResult`, `anonymousId`, `assignment`, `assignmentId`, `autoGradeResultPresent`, `cachedDueDate`, `commentsConnection`, `customGradeStatusId`, `enteredScore`, `excused`, `externalToolUrl`, `gradeMatchesCurrentSubmission`, `gradedAt`, `groupId`, `hasOriginalityReport`, `hasPostableComments`, `hasProvisionalGradeByCurrentUser`, `hasSubAssignmentSubmissions`, `hasUnreadRubricAssessment`, `lastCommentedByUserAt`, `late`, `missing`, `posted`, `postedAt`, `previewUrl`, `proxySubmitterId`, `redoRequest`, `rubricAssessmentsConnection`, `secondsLate`, `status`, `statusTag`, `subAssignmentSubmissions`, `submissionCommentDownloadUrl`, `user`, `vericiteData`, `wordCount`
* **SubmissionStatistics** `submissionsOverdueCount`, `submittedSubmissionsCount`
* **SubmitAutoGradeFeedbackPayload** `errors`, `responseId`
* **SubscribeToDiscussionTopicPayload** `errors`
* **TardinessBreakdown** `total`
* **Term** `coursesConnection`, `endAt`, `id`, `sisId`, `sisTermId`, `startAt`
* **Timestamped** `createdAt`, `updatedAt`
* **TotalCountPageInfo** `totalNrOfPages`
* **TurnitinData** `assetString`, `target`
* **UpdateAllocationRulePayload** `allocationErrors`, `allocationRules`, `errors`
* **UpdateAssignmentPayload** `assignment`, `errors`
* **UpdateDiscussionEntriesReadStatePayload** `errors`
* **UpdateDiscussionEntryParticipantPayload** `errors`
* **UpdateDiscussionReadStatePayload** `errors`
* **UpdateDiscussionThreadReadStatePayload** `discussionEntry`, `errors`
* **UpdateDiscussionTopicParticipantPayload** `errors`
* **UpdateGradebookGroupFilterPayload** `errors`, `groupName`, `reasonForChange`
* **UpdateInstitutionalTagArchivedStatePayload** `errors`, `institutionalTag`
* **UpdateInstitutionalTagCategoryArchivedStatePayload** `errors`, `institutionalTagCategory`
* **UpdateInstitutionalTagCategoryPayload** `errors`, `institutionalTagCategory`
* **UpdateInstitutionalTagPayload** `errors`, `institutionalTag`
* **UpdateInternalSettingPayload** `errors`, `internalSetting`
* **UpdateLearningOutcomeGroupPayload** `errors`, `learningOutcomeGroup`
* **UpdateMyInboxSettingsPayload** `errors`, `myInboxSettings`
* **UpdateOutcomeCalculationMethodPayload** `errors`, `outcomeCalculationMethod`
* **UpdateOutcomeProficiencyPayload** `errors`, `outcomeProficiency`
* **UpdateRubricAssessmentReadStatePayload** `errors`, `submissions`
* **UpdateSpeedGraderSettingsPayload** `errors`, `speedGraderSettings`
* **UpdateSplitScreenViewDeeplyNestedAlertPayload** `errors`, `user`
* **UpdateSubmissionStickerPayload** `errors`, `submission`
* **UpdateSubmissionStudentEnteredScorePayload** `errors`, `submission`
* **UpdateSubmissionsGradeStatusPayload** `errors`, `submission`
* **UpdateUserDiscussionsSplitscreenViewPayload** `errors`
* **UpsertStandardGradeStatusPayload** `errors`, `standardGradeStatus`
* **User** `activityStream`, `courseProgression`, `createdAt`, `enrollmentsConnection`, `firstName`, `groupMemberships`, `institutionalTagsConnection`, `integrationId`, `lastName`, `notificationPreferencesEnabled`, `updatedAt`, `uuid`, `widgetDashboardConfig`
* **UserConnection** `edges`, `pageInfo`
* **UserEdge** `cursor`, `node`
* **VericiteData** `assetString`, `reportUrl`, `score`, `state`, `status`, `target`

## Unused field arguments by parent type

* **Account** `coursesConnection.after`, `coursesConnection.before`, `coursesConnection.careerLearningLibraryOnly`, `coursesConnection.first`, `coursesConnection.last`, `customGradeStatusesConnection.after`, `customGradeStatusesConnection.before`, `customGradeStatusesConnection.last`, `institutionalTagCategoriesConnection.after`, `institutionalTagCategoriesConnection.before`, `institutionalTagCategoriesConnection.first`, `institutionalTagCategoriesConnection.hasTagsInState`, `institutionalTagCategoriesConnection.last`, `institutionalTagCategoriesConnection.searchTerm`, `institutionalTagCategoriesConnection.workflowState`, `institutionalTagsConnection.after`, `institutionalTagsConnection.before`, `institutionalTagsConnection.categoryId`, `institutionalTagsConnection.first`, `institutionalTagsConnection.last`, `institutionalTagsConnection.searchTerm`, `institutionalTagsConnection.workflowState`, `parentAccountsConnection.before`, `parentAccountsConnection.first`, `parentAccountsConnection.last`, `proficiencyRatingsConnection.after`, `proficiencyRatingsConnection.before`, `proficiencyRatingsConnection.first`, `proficiencyRatingsConnection.last`, `rubricsConnection.after`, `rubricsConnection.before`, `rubricsConnection.first`, `rubricsConnection.id`, `rubricsConnection.last`, `standardGradeStatusesConnection.after`, `standardGradeStatusesConnection.before`, `standardGradeStatusesConnection.last`, `subAccountsConnection.after`, `subAccountsConnection.before`, `subAccountsConnection.first`, `subAccountsConnection.last`, `usersConnection.after`, `usersConnection.before`, `usersConnection.filter`, `usersConnection.first`, `usersConnection.last`, `usersConnection.sort`
* **Assignment** `assessmentRequestsForUser.userId`, `assignedStudents.after`, `assignedStudents.before`, `assignedStudents.first`, `assignedStudents.last`, `assignmentOverrides.after`, `assignmentOverrides.before`, `assignmentOverrides.last`, `assignmentTargetConnection.after`, `assignmentTargetConnection.before`, `assignmentTargetConnection.first`, `assignmentTargetConnection.last`, `assignmentTargetConnection.orderBy`, `graderIdentitiesConnection.after`, `graderIdentitiesConnection.before`, `graderIdentitiesConnection.first`, `graderIdentitiesConnection.last`, `groupSubmissionsConnection.after`, `groupSubmissionsConnection.before`, `groupSubmissionsConnection.filter`, `groupSubmissionsConnection.first`, `groupSubmissionsConnection.last`, `groupSubmissionsConnection.orderBy`, `ltiAssetProcessorsConnection.after`, `ltiAssetProcessorsConnection.before`, `ltiAssetProcessorsConnection.last`, `mySubAssignmentSubmissionsConnection.after`, `mySubAssignmentSubmissionsConnection.before`, `mySubAssignmentSubmissionsConnection.first`, `mySubAssignmentSubmissionsConnection.last`, `submissionsConnection.after`, `submissionsConnection.before`, `submissionsConnection.first`, `submissionsConnection.last`, `submissionsConnection.orderBy`
* **AssignmentAllocationRules** `rulesConnection.before`, `rulesConnection.last`
* **AssignmentGroup** `assignmentsConnection.after`, `assignmentsConnection.before`, `assignmentsConnection.filter`, `assignmentsConnection.first`, `assignmentsConnection.last`, `gradesConnection.after`, `gradesConnection.before`, `gradesConnection.filter`, `gradesConnection.first`, `gradesConnection.last`
* **AssignmentsConnectionInterface** `assignmentsConnection.after`, `assignmentsConnection.before`, `assignmentsConnection.filter`, `assignmentsConnection.first`, `assignmentsConnection.last`
* **AuditLogs** `mutationLogs.after`, `mutationLogs.assetString`, `mutationLogs.before`, `mutationLogs.endTime`, `mutationLogs.first`, `mutationLogs.last`, `mutationLogs.startTime`
* **Checkpoint** `assignmentOverrides.after`, `assignmentOverrides.before`, `assignmentOverrides.first`, `assignmentOverrides.last`
* **CommunicationChannel** `notificationPolicies.contextType`, `notificationPolicyOverrides.courseId`
* **Conversation** `conversationMessagesConnection.before`, `conversationMessagesConnection.last`, `conversationParticipantsConnection.after`, `conversationParticipantsConnection.before`, `conversationParticipantsConnection.last`
* **ConversationMessage** `attachmentsConnection.after`, `attachmentsConnection.before`, `attachmentsConnection.first`, `attachmentsConnection.last`
* **ConversationParticipant** `messages.after`, `messages.before`, `messages.first`, `messages.last`
* **Course** `assignmentGroupsConnection.before`, `assignmentGroupsConnection.last`, `assignmentPostPolicies.after`, `assignmentPostPolicies.before`, `assignmentPostPolicies.first`, `assignmentPostPolicies.last`, `assignmentsConnection.before`, `assignmentsConnection.last`, `availableModerators.after`, `availableModerators.before`, `availableModerators.first`, `availableModerators.last`, `customGradeStatusesConnection.after`, `customGradeStatusesConnection.before`, `customGradeStatusesConnection.first`, `customGradeStatusesConnection.last`, `discussionsConnection.before`, `discussionsConnection.last`, `enrollmentsConnection.before`, `enrollmentsConnection.last`, `externalToolsConnection.before`, `externalToolsConnection.last`, `filesConnection.before`, `filesConnection.last`, `foldersConnection.after`, `foldersConnection.before`, `foldersConnection.first`, `foldersConnection.last`, `gradingPeriodsConnection.after`, `gradingPeriodsConnection.before`, `gradingPeriodsConnection.first`, `gradingPeriodsConnection.last`, `groupSets.includeNonCollaborative`, `groupSetsConnection.after`, `groupSetsConnection.before`, `groupSetsConnection.first`, `groupSetsConnection.includeNonCollaborative`, `groupSetsConnection.last`, `groupsConnection.after`, `groupsConnection.before`, `groupsConnection.first`, `groupsConnection.includeNonCollaborative`, `groupsConnection.last`, `modulesConnection.before`, `modulesConnection.filter`, `modulesConnection.last`, `pagesConnection.before`, `pagesConnection.last`, `quizzesConnection.before`, `quizzesConnection.last`, `rubricsConnection.before`, `rubricsConnection.last`, `sectionsConnection.before`, `sectionsConnection.filter`, `sectionsConnection.last`, `submissionsConnection.before`, `submissionsConnection.last`, `usersConnection.after`, `usersConnection.before`, `usersConnection.last`, `usersConnection.userIds`, `usersConnectionCount.filter`, `usersConnectionCount.sort`, `usersConnectionCount.userIds`
* **CourseProgression** `incompleteModulesConnection.after`, `incompleteModulesConnection.before`, `incompleteModulesConnection.first`, `incompleteModulesConnection.last`
* **Discussion** `author.builtInOnly`, `author.courseId`, `author.roleTypes`, `discussionEntriesConnection.before`, `discussionEntriesConnection.last`, `editor.builtInOnly`, `editor.courseId`, `editor.roleTypes`, `entriesTotalPages.sortOrder`, `mentionableUsersConnection.before`, `mentionableUsersConnection.last`, `rootEntriesTotalPages.filter`, `rootEntriesTotalPages.perPage`, `rootEntriesTotalPages.searchTerm`, `rootEntriesTotalPages.sortOrder`, `sortOrder.sort`, `submissionsConnection.after`, `submissionsConnection.before`, `submissionsConnection.first`, `submissionsConnection.last`, `submissionsConnection.orderBy`, `ungradedDiscussionOverrides.after`, `ungradedDiscussionOverrides.before`, `ungradedDiscussionOverrides.first`, `ungradedDiscussionOverrides.last`
* **DiscussionEntry** `author.builtInOnly`, `author.courseId`, `author.roleTypes`, `discussionSubentriesConnection.sortOrder`, `editor.builtInOnly`, `editor.courseId`, `editor.roleTypes`
* **DiscussionsConnectionInterface** `discussionsConnection.after`, `discussionsConnection.before`, `discussionsConnection.filter`, `discussionsConnection.first`, `discussionsConnection.last`
* **Enrollment** `grades.gradingPeriodId`
* **ExternalToolsConnectionInterface** `externalToolsConnection.after`, `externalToolsConnection.before`, `externalToolsConnection.filter`, `externalToolsConnection.first`, `externalToolsConnection.last`
* **FilesConnectionInterface** `filesConnection.after`, `filesConnection.before`, `filesConnection.filter`, `filesConnection.first`, `filesConnection.last`
* **GradingPeriodGroup** `gradingPeriodsConnection.after`, `gradingPeriodsConnection.before`, `gradingPeriodsConnection.first`, `gradingPeriodsConnection.last`
* **Group** `member.userId`, `membersConnection.after`, `membersConnection.before`, `membersConnection.first`, `membersConnection.last`
* **GroupSet** `groupsConnection.after`, `groupsConnection.before`, `groupsConnection.first`, `groupsConnection.last`
* **InstitutionalTag** `usersConnection.after`, `usersConnection.before`, `usersConnection.filter`, `usersConnection.first`, `usersConnection.last`, `usersConnection.sort`
* **InstitutionalTagCategory** `tagsConnection.after`, `tagsConnection.before`, `tagsConnection.first`, `tagsConnection.last`, `tagsConnection.workflowState`
* **LearningOutcomeGroup** `childGroups.before`, `childGroups.first`, `childGroups.last`, `outcomes.before`, `outcomes.last`
* **MessageableUser** `commonCoursesConnection.after`, `commonCoursesConnection.before`, `commonCoursesConnection.first`, `commonCoursesConnection.last`, `commonGroupsConnection.after`, `commonGroupsConnection.before`, `commonGroupsConnection.first`, `commonGroupsConnection.last`, `observerEnrollmentsConnection.after`, `observerEnrollmentsConnection.before`, `observerEnrollmentsConnection.first`, `observerEnrollmentsConnection.last`
* **Module** `moduleItemsConnection.before`, `moduleItemsConnection.filter`, `moduleItemsConnection.last`
* **ModuleItem** `nextItemsConnection.after`, `nextItemsConnection.before`, `nextItemsConnection.first`, `nextItemsConnection.last`, `previousItemsConnection.after`, `previousItemsConnection.before`, `previousItemsConnection.first`, `previousItemsConnection.last`
* **ModuleProgression** `incompleteItemsConnection.after`, `incompleteItemsConnection.before`, `incompleteItemsConnection.first`, `incompleteItemsConnection.last`
* **Mutation** `applyInstitutionalTag.input`, `autoGradeSubmission.input`, `createAssignment.input`, `createGroupInSet.input`, `createGroupSet.input`, `createInstitutionalTag.input`, `createInstitutionalTagCategory.input`, `createInternalSetting.input`, `createModule.input`, `createOutcomeCalculationMethod.input`, `createOutcomeProficiency.input`, `createSubmission.input`, `createSubmissionDraft.input`, `deleteAllocationRule.input`, `deleteConversationMessages.input`, `deleteDiscussionTopic.input`, `deleteInternalSetting.input`, `deleteOutcomeCalculationMethod.input`, `deleteOutcomeProficiency.input`, `deleteSubmissionComment.input`, `deleteSubmissionDraft.input`, `dismissAccountNotification.input`, `hideAssignmentGrades.input`, `hideAssignmentGradesForSections.input`, `postAssignmentGradesForSections.input`, `postDraftSubmissionComment.input`, `removeInstitutionalTag.input`, `saveRubricAssessment.input`, `selectProvisionalGrade.input`, `setCoursePostPolicy.input`, `setModuleItemCompletion.input`, `setRubricSelfAssessment.input`, `submitAutoGradeFeedback.input`, `updateAllocationRule.input`, `updateAssignment.input`, `updateDiscussionThreadReadState.input`, `updateGradebookGroupFilter.input`, `updateInstitutionalTag.input`, `updateInstitutionalTagArchivedState.input`, `updateInstitutionalTagCategory.input`, `updateInstitutionalTagCategoryArchivedState.input`, `updateInternalSetting.input`, `updateLearningOutcomeGroup.input`, `updateMyInboxSettings.input`, `updateOutcomeCalculationMethod.input`, `updateOutcomeProficiency.input`, `updateRubricAssessmentReadState.input`, `updateSpeedGraderSettings.input`, `updateSplitScreenViewDeeplyNestedAlert.input`, `updateSubmissionGradeStatus.input`, `updateSubmissionSticker.input`, `updateSubmissionStudentEnteredScore.input`, `upsertStandardGradeStatus.input`
* **NotificationPreferences** `sendScoresInEmails.courseId`
* **OutcomeProficiency** `proficiencyRatingsConnection.before`, `proficiencyRatingsConnection.first`, `proficiencyRatingsConnection.last`
* **PagesConnectionInterface** `pagesConnection.after`, `pagesConnection.before`, `pagesConnection.filter`, `pagesConnection.first`, `pagesConnection.last`
* **PeerReviewSubAssignment** `assessmentRequestsForUser.userId`, `assignedStudents.after`, `assignedStudents.before`, `assignedStudents.filter`, `assignedStudents.first`, `assignedStudents.last`, `assignmentOverrides.after`, `assignmentOverrides.before`, `assignmentOverrides.first`, `assignmentOverrides.last`, `assignmentTargetConnection.after`, `assignmentTargetConnection.before`, `assignmentTargetConnection.first`, `assignmentTargetConnection.last`, `assignmentTargetConnection.orderBy`, `dueAt.applyOverrides`, `graderIdentitiesConnection.after`, `graderIdentitiesConnection.before`, `graderIdentitiesConnection.first`, `graderIdentitiesConnection.last`, `groupSubmissionsConnection.after`, `groupSubmissionsConnection.before`, `groupSubmissionsConnection.filter`, `groupSubmissionsConnection.first`, `groupSubmissionsConnection.last`, `groupSubmissionsConnection.orderBy`, `lockAt.applyOverrides`, `ltiAssetProcessorsConnection.after`, `ltiAssetProcessorsConnection.before`, `ltiAssetProcessorsConnection.first`, `ltiAssetProcessorsConnection.last`, `mySubAssignmentSubmissionsConnection.after`, `mySubAssignmentSubmissionsConnection.before`, `mySubAssignmentSubmissionsConnection.first`, `mySubAssignmentSubmissionsConnection.last`, `restrictQuantitativeData.checkExtraPermissions`, `submissionsConnection.after`, `submissionsConnection.before`, `submissionsConnection.filter`, `submissionsConnection.first`, `submissionsConnection.last`, `submissionsConnection.orderBy`, `unlockAt.applyOverrides`
* **Query** `account.sisId`, `accountNotifications.accountId`, `assignment.includeTypes`, `assignment.sisId`, `assignmentGroup.id`, `assignmentGroup.sisId`, `course.sisId`, `courseInstructorsConnection.before`, `courseInstructorsConnection.last`, `courses.sisIds`, `enrollmentInvitations.includeEnrollmentUuid`, `folder.id`, `institutionalTag.id`, `institutionalTagCategory.id`, `internalSetting.id`, `internalSetting.name`, `learningOutcome.id`, `moduleItem.id`, `outcomeCalculationMethod.id`, `outcomeProficiency.id`, `peerReviewSubAssignment.id`, `term.id`, `term.sisId`, `user.id`
* **Quiz** `submissionsConnection.after`, `submissionsConnection.before`, `submissionsConnection.first`, `submissionsConnection.last`, `submissionsConnection.orderBy`
* **QuizzesConnectionInterface** `quizzesConnection.after`, `quizzesConnection.before`, `quizzesConnection.filter`, `quizzesConnection.first`, `quizzesConnection.last`
* **Recipients** `contextsConnection.before`, `contextsConnection.last`, `usersConnection.before`, `usersConnection.last`
* **RubricAssociation** `hidePoints.checkExtraPermissions`
* **Section** `allStudents.after`, `allStudents.before`, `allStudents.first`, `allStudents.last`, `gradesPosted.assignmentId`, `gradesPresent.assignmentId`, `students.after`, `students.before`, `students.first`, `students.last`
* **Submission** `auditEventsConnection.after`, `auditEventsConnection.before`, `auditEventsConnection.first`, `auditEventsConnection.last`, `commentsConnection.includeDraftComments`, `commentsConnection.includeDraftsFromOthers`, `commentsConnection.includeProvisionalComments`, `enrollmentsConnection.after`, `enrollmentsConnection.before`, `enrollmentsConnection.first`, `enrollmentsConnection.last`, `ltiAssetReportsConnection.after`, `ltiAssetReportsConnection.before`, `ltiAssetReportsConnection.last`, `provisionalGradesConnection.after`, `provisionalGradesConnection.before`, `provisionalGradesConnection.first`, `provisionalGradesConnection.last`, `rubricAssessmentsConnection.after`, `rubricAssessmentsConnection.before`, `rubricAssessmentsConnection.last`, `submissionHistoriesConnection.after`, `submissionHistoriesConnection.before`, `submissionHistoriesConnection.last`, `submissionHistoriesConnection.orderBy`, `submissionQuizHistoriesConnection.after`, `submissionQuizHistoriesConnection.before`, `submissionQuizHistoriesConnection.first`, `submissionQuizHistoriesConnection.last`
* **SubmissionHistory** `commentsConnection.after`, `commentsConnection.before`, `commentsConnection.filter`, `commentsConnection.first`, `commentsConnection.includeDraftComments`, `commentsConnection.includeDraftsFromOthers`, `commentsConnection.includeProvisionalComments`, `commentsConnection.last`, `commentsConnection.sortOrder`, `rubricAssessmentsConnection.after`, `rubricAssessmentsConnection.before`, `rubricAssessmentsConnection.filter`, `rubricAssessmentsConnection.first`, `rubricAssessmentsConnection.last`
* **SubmissionInterface** `commentsConnection.after`, `commentsConnection.before`, `commentsConnection.filter`, `commentsConnection.first`, `commentsConnection.includeDraftComments`, `commentsConnection.includeDraftsFromOthers`, `commentsConnection.includeProvisionalComments`, `commentsConnection.last`, `commentsConnection.sortOrder`, `rubricAssessmentsConnection.after`, `rubricAssessmentsConnection.before`, `rubricAssessmentsConnection.filter`, `rubricAssessmentsConnection.first`, `rubricAssessmentsConnection.last`
* **SubmissionStatistics** `missingSubmissionsCount.onlyCurrentGradingPeriod`, `submissionsOverdueCount.endDate`, `submissionsOverdueCount.startDate`, `submissionsSubmittedCount.endDate`, `submissionsSubmittedCount.startDate`
* **Term** `coursesConnection.after`, `coursesConnection.before`, `coursesConnection.first`, `coursesConnection.last`
* **User** `activityStream.onlyActiveCourses`, `commentBankItemsConnection.assignmentId`, `commentBankItemsConnection.before`, `commentBankItemsConnection.courseId`, `commentBankItemsConnection.last`, `conversationsConnection.before`, `conversationsConnection.last`, `courseRoles.builtInOnly`, `courseRoles.courseId`, `courseRoles.roleTypes`, `courseWorkSubmissionsConnection.onlyCurrentGradingPeriod`, `courseWorkSubmissionsConnection.orderBy`, `differentiationTagsConnection.after`, `differentiationTagsConnection.before`, `differentiationTagsConnection.first`, `differentiationTagsConnection.last`, `discussionParticipantsConnection.before`, `discussionParticipantsConnection.last`, `enrollments.careerLearningLibraryOnly`, `enrollmentsConnection.after`, `enrollmentsConnection.before`, `enrollmentsConnection.courseId`, `enrollmentsConnection.courseIds`, `enrollmentsConnection.currentOnly`, `enrollmentsConnection.enrollmentTypes`, `enrollmentsConnection.excludeConcluded`, `enrollmentsConnection.first`, `enrollmentsConnection.horizonCourses`, `enrollmentsConnection.last`, `enrollmentsConnection.orderBy`, `enrollmentsConnection.sort`, `favoriteCoursesConnection.after`, `favoriteCoursesConnection.before`, `favoriteCoursesConnection.dashboardFilter`, `favoriteCoursesConnection.first`, `favoriteCoursesConnection.last`, `favoriteGroupsConnection.after`, `favoriteGroupsConnection.before`, `favoriteGroupsConnection.first`, `favoriteGroupsConnection.includeNonCollaborative`, `favoriteGroupsConnection.last`, `groupMemberships.filter`, `institutionalTagsConnection.accountId`, `institutionalTagsConnection.after`, `institutionalTagsConnection.before`, `institutionalTagsConnection.first`, `institutionalTagsConnection.last`, `notificationPreferencesEnabled.accountId`, `notificationPreferencesEnabled.contextType`, `notificationPreferencesEnabled.courseId`, `recipientsObservers.before`, `recipientsObservers.last`, `viewableSubmissionsConnection.before`, `viewableSubmissionsConnection.last`

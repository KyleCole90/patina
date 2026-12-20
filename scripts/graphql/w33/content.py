"""Populated content nodes, aliases, pagination and policy checks on seed C."""
__file__ = __file__.replace("w33/content.py", "w32/public.py")
exec(open(__file__).read())
CASES = []
SEED = CONTENT + FILES + f"""
INSERT INTO folders (id, context_id, context_type, name, full_name, workflow_state, created_at, updated_at, root_account_id)
VALUES (900, {C}, 'Course', 'course files', 'course files', 'visible', now(), now(), 1);
INSERT INTO folders (id, context_id, context_type, name, full_name, parent_folder_id, workflow_state, created_at, updated_at, root_account_id)
VALUES (901, {C}, 'Course', 'child', 'course files/child', 900, 'visible', now(), now(), 1);
UPDATE attachments SET folder_id=901, word_count=12 WHERE id=901;
INSERT INTO context_external_tools (id, context_type, context_id, name, description, url, domain, shared_secret,
 consumer_key, workflow_state, created_at, updated_at, root_account_id)
VALUES (900, 'Course', {C}, 'Example', 'A tool', 'https://example.invalid/launch', 'example.invalid',
 'fake', 'test', 'active', now(), now(), 1);
INSERT INTO media_objects (media_id, media_type, context_id, context_type, title, workflow_state,
 user_id, root_account_id, created_at, updated_at)
VALUES ('m-w33', 'video', {C}, 'Course', 'Lecture', 'active', {S['teacher_id']}, 1, now(), now());
"""
# The two servers restore independently. Fix the timestamps selected below.
SEED = SEED.replace("now()", "'2026-12-12 12:00:00'")
for label, field in [
    ("pages", "pagesConnection { nodes { id _id title type published canDuplicate canUnpublish graded createdAt updatedAt todoDate modules { name } } }"),
    ("files", "filesConnection { edges { cursor node { id _id title displayName fileState contentType mimeClass type locked published size sizeBytes wordCount viewedAt createdAt updatedAt lockAt unlockAt folder { _id name } } } }"),
    ("folders", "foldersConnection { nodes { _id name parentFolder { _id name } } }"),
    ("tools", "externalToolsConnection { nodes { _id name description domain title url type published state createdAt updatedAt } }"),
    ("topics", "discussionsConnection { nodes { id _id title type contextId contextType allowRating isAnnouncement published graded pointsPossible createdAt updatedAt lastReplyAt } }"),
    ("modules", """modulesConnection { nodes { _id name moduleItemsTotalCount
        moduleItems { _id title position } moduleItemsConnection(first: 2) {
          edges { cursor node { _id position label: title module { _id name } } }
          pageInfo { hasNextPage endCursor } } } }"""),
]:
    for role in ("teacher", "student", "outsider"):
        CASES.append((f"{label}-{role}", f'{{ course(id:"{C}") {{ {field} }} }}', {}, S[role+"_pid"], "w", SEED))
for name, ident, fields in [
    ("File", 901, "_id displayName submissionPreviewUrl contentType sizeBytes size mimeClass folder { name }"),
    ("Folder", 901, "_id name parentFolder { name } files { displayName }"),
    ("MediaObject", "m-w33", "_id id title mediaType canAddCaptions mediaTracks { _id } mediaDownloadUrl"),
    ("DiscussionEntry", S["entry1"], "id discussionTopicId discussionTopic { _id } depth message editedAt createdAt deleted"),
    ("ModuleItem", S["module_items"][1], "title previousItemsConnection { nodes { title } } nextItemsConnection { nodes { position title } }"),
]:
    doc = f'{{ node(id:"{rel(name, ident)}") {{ ... on {name} {{ {fields} }} }} }}'
    CASES.append((name, doc, {}, T, "w", SEED))
CASES.append(("tool-fields", f"""{{ course(id:"{C}") {{ externalToolsConnection {{
  nodes {{ _id name description domain url type published createdAt updatedAt
           labelFor(placement:homework_submission) settings {{ __typename text }}
           placements {{ __typename }} }} }} }} }}""", {}, T, "w", SEED))
CASES.append(("tool-state", f"""{{ c: course(id:"{C}") {{ tools: externalToolsConnection {{
  edges {{ node {{ status: state }} }} }} }} }}""", {}, T, "w", SEED))

"""Gate 1 cases for Area A: files, folders, media_objects, media_tracks blueprint fallbacks."""

DB_QUERIES = [
    "SELECT id, workflow_state FROM public.folders ORDER BY id",
    "SELECT id, file_state, workflow_state FROM public.attachments ORDER BY id",
    "SELECT id, media_object_id, attachment_id, locale, kind, workflow_state FROM public.media_tracks ORDER BY id",
    "SELECT content_type, content_id, downstream_changes FROM public.master_courses_child_content_tags ORDER BY content_type, content_id",
]


def mask(v):
    if isinstance(v, str) and "file_preview_container" in v:
        return v.removesuffix("\n</html>").removesuffix("</html>").rstrip()
    return v


def cases(s):
    cid = s["child_id"]
    mid = s["master_id"]
    return [
        # 1. folders_and_files on master & child course (both folder /all and course /folders_and_files)
        ("teacher", "GET", f"/api/v1/folders/{s['m_root_id']}/all", None),
        ("teacher", "GET", f"/api/v1/folders/{s['c_root_id']}/all", None),
        ("teacher", "GET", f"/api/v1/courses/{mid}/folders_and_files", None),
        ("teacher", "GET", f"/api/v1/courses/{cid}/folders_and_files", None),
        ("student", "GET", f"/api/v1/courses/{cid}/folders_and_files", None),
        ("outsider", "GET", f"/api/v1/courses/{cid}/folders_and_files", None),
        (None, "GET", f"/api/v1/courses/{cid}/folders_and_files", None),

        # 2. folder destroy on child course: locked parent, locked sub, empty, unlocked with force=true, unauthorized, logged-out
        ("teacher", "DELETE", f"/api/v1/folders/{s['f_locked_parent_id']}?force=true", None),
        ("teacher", "DELETE", f"/api/v1/folders/{s['f_locked_sub_id']}?force=true", None),
        ("teacher", "DELETE", f"/api/v1/folders/{s['f_empty_id']}", None),
        ("teacher", "DELETE", f"/api/v1/folders/{s['f_del_unlocked_id']}?force=true", None),
        ("student", "DELETE", f"/api/v1/folders/{s['f_unlocked_id']}", None),
        ("outsider", "DELETE", f"/api/v1/folders/{s['f_unlocked_id']}", None),
        (None, "DELETE", f"/api/v1/folders/{s['f_unlocked_id']}", None),

        # 3. file destroy on child course: locked -> 401, unlocked -> 200 + downstream_changes, unauthorized, logged-out
        ("teacher", "DELETE", f"/api/v1/files/{s['c_att_locked_id']}", None),
        ("teacher", "DELETE", f"/api/v1/files/{s['c_att_del_id']}", None),
        ("student", "DELETE", f"/api/v1/files/{s['c_att_unlocked_id']}", None),
        ("outsider", "DELETE", f"/api/v1/files/{s['c_att_unlocked_id']}", None),
        (None, "DELETE", f"/api/v1/files/{s['c_att_unlocked_id']}", None),

        # 4. file_preview on child course video: locked vs unlocked
        ("teacher_session", "GET", f"/courses/{cid}/files/{s['c_vid_locked_id']}/file_preview", None),
        ("teacher_session", "GET", f"/courses/{cid}/files/{s['c_vid_unlocked_id']}/file_preview", None),

        # 5. media_attachments update (media_objects.rs:223) + media_tracks create, destroy & update
        ("teacher", "PUT", f"/api/v1/media_attachments/{s['c_vid_locked_id']}", {"title": "New Locked"}),
        ("teacher", "PUT", f"/api/v1/media_attachments/{s['c_vid_unlocked_id']}", {"title": "New Unlocked"}),
        ("outsider", "PUT", f"/api/v1/media_attachments/{s['c_vid_unlocked_id']}", {"title": "Hacked"}),
        (None, "PUT", f"/api/v1/media_attachments/{s['c_vid_unlocked_id']}", {"title": "Anon"}),

        # media_tracks create on locked vs unlocked attachment (web route -> session + Accept: application/json)
        ("teacher_session", "POST", f"/media_attachments/{s['c_vid_locked_id']}/media_tracks",
         {"locale": "de", "kind": "subtitles", "content": "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHallo"},
         {"Accept": "application/json"}),
        ("teacher_session", "POST", f"/media_attachments/{s['c_vid_unlocked_id']}/media_tracks",
         {"locale": "de", "kind": "subtitles", "content": "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nHallo"},
         {"Accept": "application/json"}),

        # media_tracks destroy on locked vs unlocked attachment
        ("teacher_session", "DELETE", f"/media_attachments/{s['c_vid_locked_id']}/media_tracks/{s['mt_locked_en_id']}", None, {"Accept": "application/json"}),
        ("teacher_session", "DELETE", f"/media_attachments/{s['c_vid_unlocked_id']}/media_tracks/{s['mt_unlocked_en_id']}", None, {"Accept": "application/json"}),
        ("outsider_session", "DELETE", f"/media_attachments/{s['c_vid_unlocked_id']}/media_tracks/{s['mt_unlocked_es_id']}", None, {"Accept": "application/json"}),
        (None, "DELETE", f"/media_attachments/{s['c_vid_unlocked_id']}/media_tracks/{s['mt_unlocked_es_id']}", None, {"Accept": "application/json"}),

        # media_tracks bulk update on locked vs unlocked attachment
        ("teacher", "PUT", f"/api/v1/media_attachments/{s['c_vid_locked_id']}/media_tracks",
         [{"locale": "en"}], {"Content-Type": "application/json"}),
        ("teacher", "PUT", f"/api/v1/media_attachments/{s['c_vid_unlocked_id']}/media_tracks",
         [{"locale": "fr", "content": "WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nBonjour"}],
         {"Content-Type": "application/json"}),
        ("outsider", "PUT", f"/api/v1/media_attachments/{s['c_vid_unlocked_id']}/media_tracks",
         [{"locale": "fr"}], {"Content-Type": "application/json"}),
        (None, "PUT", f"/api/v1/media_attachments/{s['c_vid_unlocked_id']}/media_tracks",
         [{"locale": "fr"}], {"Content-Type": "application/json"}),
    ]

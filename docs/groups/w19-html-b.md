# w19 html-b: HTML content leftovers (slot 9)

Work list: "Left" in w18-html-content.md.

## Changed

- ab3a2c46786 a11y: the fragment parser and serializer now match
  `Nokogiri::HTML5.fragment(...).to_html` on MathML, SVG, `<template>`,
  script, style and noscript (Gumbo scripting off, foreign namespaces,
  prefixed attributes, raw text and void only in HTML). A 4,052-case
  Rails corpus (`a11y/tests/fragment_corpus.rs`, generator
  `scripts/html-b/fragment_corpus.rb`) passes; 103 cases are refused
  (`<select>`, too deep). Course links lose a trailing slash like
  HtmlRewriter's `home_link`. `attribute_values` serves the mention parser.
- f5d364fb42a user-content: `rewrite_mode` no longer refuses math, svg,
  script, style, `$CANVAS_`, `user_content`, `data-mathml`. GraphQL topic
  messages always rewrite. The calendar Ruby-rewrite check now also covers
  `>   \r \0` and `/courses/`.
- bd9d01da367 quizzes: quiz API, show, take and read_only descriptions
  (and take's question and answer HTML) go through the rewrite.
- ac2ed240f23 discussions: the 64KB/NUL guard is replaced by Rails' own
  validation, character count after process_incoming (topic 511,999, entry
  65,535). Over the limit still goes to Rails (error page parity).
- 517d4c164f6 graphql: CreateDiscussionEntry reads `data-mention` ids in
  document order and casts them like ActiveModel. `~` shard ids fall back.
- 5b79e7fe64e gate 1 harness (`scripts/html-b/run.sh rewrite|messages|mentions`).

`Fallback(`: 6,903 -> 6,892 (-14 +3 lines). No cp18 spec traffic hit these
sites, so proxied counts don't change; gate 2 served 2,116 rust, 3 proxied
(none mine).

## Gates

- Gate 1: 81/114 identical. All API, GraphQL, calendar, message and mention
  cases identical with rows (row diffs only the known w18 classes). The 33
  DIFFs are quiz show/read_only/take HTML pages: description and question
  HTML match; the diffs are in renderers this work did not touch (absolute
  breadcrumb hrefs, whitespace, CSS order, take's missing hidden question
  markup and SECTION_LIST).
- Gate 2: 14 spec files (user_content, calendar events, discussion topics,
  quizzes and quiz questions API, wiki pages, discussion and quiz selenium,
  user_content post-processing): 0 rust failures. One external-only failure
  in discussion_topic_show_spec.
- Gate 4: `strip_home_link_slash` disabled -> 9 home cases SAME -> DIFF.

## Left, and why

- Quiz HTML pages: the show/take/read_only renderers differ from Rails
  outside the description (see gate 1); the edit page, read_only question
  HTML, history_page and question_banks need a raw-versus-shown split in
  edit_page's shared renderers.
- Mentions read side and REST entry create: need a libxml2 HTML4
  (Nokogiri::HTML) serializer port.
- `<select>`: html5ever 0.40 parses it unlike Gumbo; an older html5ever
  (<=0.27) for select input would be a new dependency.
- minijinja-render: whether a template error should become a 500 is a
  policy call for Kyle. page-template-i18n and asset-manifest-lookup: Rails
  falls back to the unfingerprinted path; environment dependent.
- Calendar: 3 unprerendered-description sites.
- GraphQL peer review and GetUserAnnouncements need resolver and lock logic.

//! Generated metadata from `Accessibility::Rule.registry` for syllabus scans.

pub enum Text {
    One(&'static str),
    Many(&'static [&'static str]),
}

pub struct Rule {
    pub id: &'static str,
    pub display_name: Option<&'static str>,
    pub message: Option<&'static str>,
    pub why: Option<Text>,
    pub link: Option<&'static str>,
}

pub static RULES: &[Rule] = &[
    Rule {
        id: "adjacent-links",
        display_name: Some("Duplicate links found"),
        message: Some("These are two links that go to the same place. Turn them into one link to avoid repetition."),
        why: Some(Text::One("When two or more links are next to each other and lead to the same destination, screen readers interpret them as two separate links, even though the intent is usually displaying a single link. This creates unnecessary repetition and is confusing.")),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/H2.html"),
    },
    Rule {
        id: "headings-sequence",
        display_name: Some("Skipped heading level"),
        message: Some("This heading is more than one level below the previous heading.Heading levels should follow a logical order, for example Heading 2, then H3, then H4."),
        why: Some(Text::Many(&["Sighted users scan web pages quickly by looking for large or bolded headings. Similarly, screen reader users rely on properly structured headings to scan the content and jump directly to key sections. Using correct heading levels in a logical order (like H2, H3, etc.) ensures your course is clear, organized, and accessible to everyone.", "Tip: Each page already has a main title (H1), so start your content with an H2 to keep the structure clear."])),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/G141.html"),
    },
    Rule {
        id: "headings-start-at-h2",
        display_name: Some("Heading levels should start at level 2"),
        message: Some("This text is styled as a Heading 1, but there should only be one H1 on a web page \u{2014} the page title. Use Heading 2 or lower (H2, H3, etc.) for your content headings instead."),
        why: Some(Text::Many(&["Sighted users scan web pages quickly by looking for large or bolded headings. Similarly, screen reader users rely on properly structured headings to scan the content and jump directly to key sections. Using correct heading levels in a logical order (like H2, H3, etc.) ensures your course is clear, organized, and accessible to everyone.", "Each page on Canvas already has a main title (H1), so your content should start with an H2 to keep the structure clear."])),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/G141.html"),
    },
    Rule {
        id: "img-alt-filename",
        display_name: Some("Alt text is filename"),
        message: Some("Alt text is just the filename. Replace it with a description that tells users who can't see or load the image what it's meant to convey."),
        why: Some(Text::One("Alt text is a description of an image only visible to screen readers.\n        Screen readers are software to help people who are blind or have low vision interact with websites and computers.\n        The filename is not an adequate description of an image.")),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/F30.html"),
    },
    Rule {
        id: "img-alt-length",
        display_name: Some("Alt text is too long"),
        message: Some("Recommended alt text length is under 200 characters. Concise descriptions help screen reader users scan pages efficiently. If this image conveys complex information, consider placing it in the image caption or the following paragraph."),
        why: Some(Text::One("This description is over 200 characters. Long alt text can cause \"audio fatigue\" because screen readers cannot pause or navigate through it. Recommendation: Consider summarising the image here. If the image needs a detailed description (like a chart), place that text in the document body or a caption instead.")),
        link: None,
    },
    Rule {
        id: "img-alt",
        display_name: Some("Alt text is missing"),
        message: Some("Describe what this image conveys within this resource for people who can't see or load it."),
        why: Some(Text::One("Alt text is a description of an image only visible to screen readers.\n          Screen readers are software to help people who are blind or have low vision interact with websites\n          and computers.")),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/H37.html"),
    },
    Rule {
        id: "large-text-contrast",
        display_name: Some("Low contrast"),
        message: Some("This text doesn\u{2019}t stand out enough from the background. Use a color that provides more contrast so it's easier to read."),
        why: Some(Text::Many(&["Text is difficult to read without sufficient contrast between the text and the background, especially for those with low vision.", "Note that we can only accurately detect color contrast issues in content created in Canvas using the Rich Content Editor (using in-line CSS and Hex code values for colors.) If colors in this content are defined by internal or external CSS, or color values other than Hex code, results may be inaccurate."])),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/G17.html"),
    },
    Rule {
        id: "list-structure",
        display_name: Some("Misformatted list"),
        message: Some("This looks like a list but isn't formatted as one."),
        why: Some(Text::One("Using correct list formatting helps learners using screen readers understand the content.")),
        link: Some("https://www.w3.org/TR/2016/NOTE-WCAG20-TECHS-20161007/H48"),
    },
    Rule {
        id: "paragraphs-for-headings",
        display_name: Some("Heading is too long"),
        message: Some("This heading is very long. Is it meant to be a paragraph?"),
        why: Some(Text::Many(&["Sighted users scan web pages by identifying headings. Similarly, screen reader users rely on headingsto quickly understand and navigate your content. If a heading is too long, it can be confusing to scan,harder to read aloud by assistive technology, and less effective for outlining your page.", "Keep headings short, specific, and meaningful, not full sentences or paragraphs."])),
        link: None,
    },
    Rule {
        id: "small-text-contrast",
        display_name: Some("Low contrast"),
        message: Some("This text doesn\u{2019}t stand out enough from the background. Use a color that provides more contrast so it's easier to read."),
        why: Some(Text::Many(&["Text is difficult to read without sufficient contrast between the text and the background, especially for those with low vision.", "Note that we can only accurately detect color contrast issues in content created in Canvas using the Rich Content Editor (using in-line CSS and Hex code values for colors.) If colors in this content are defined by internal or external CSS, or color values other than Hex code, results may be inaccurate."])),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/G17.html"),
    },
    Rule {
        id: "table-caption",
        display_name: Some("Missing table caption"),
        message: Some("Tables should include a caption describing the contents of the table."),
        why: Some(Text::One("Tables should have a table caption, a title for the table to help learners understand what the table is about.")),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/H39.html"),
    },
    Rule {
        id: "table-header",
        display_name: Some("Table headers aren\u{2019}t set up"),
        message: Some("This table headers isn't set up correctly for screen readers to know which cells it applies to."),
        why: Some(Text::One("Screen readers use table headers to help students understand what each cell means. Without headers, the data can be confusing or meaningless to someone who can\u{2019}t see the full layout. Setting row and column headers makes your table clear and accessible for all learners.")),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/H43.html"),
    },
    Rule {
        id: "table-header-scope",
        display_name: Some("Table header set up incorrectly"),
        message: Some("This table headers isn't set up correctly for screen readers to know which cells it applies to."),
        why: Some(Text::One("This table header doesn't have scope set up. Scope tells screen readers which part of the table a heading applies to.")),
        link: Some("https://www.w3.org/TR/WCAG20-TECHS/H63.html"),
    },
];

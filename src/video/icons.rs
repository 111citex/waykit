//! The video controls' icons, drawn for waykit. They're filled with the text color.

macro_rules! icon {
    ($name:ident, $body:literal) => {
        pub(crate) const $name: &[u8] = concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="#000" stroke="#000" stroke-width="0" stroke-linecap="round" stroke-linejoin="round">"##,
            $body,
            "</svg>"
        )
        .as_bytes();
    };
}

icon!(
    PLAY,
    r#"<path d="M7.5 5.2v13.6a1.2 1.2 0 0 0 1.8 1l11-6.8a1.2 1.2 0 0 0 0-2l-11-6.8a1.2 1.2 0 0 0-1.8 1z"/>"#
);

icon!(
    PAUSE,
    r#"<rect x="6" y="4.5" width="4.2" height="15" rx="1.3"/><rect x="13.8" y="4.5" width="4.2" height="15" rx="1.3"/>"#
);

icon!(
    BACK,
    r#"<path d="M11 6.6v10.8a1 1 0 0 1-1.6.8L2.6 12.8a1 1 0 0 1 0-1.6l6.8-5.4a1 1 0 0 1 1.6.8z"/><path d="M21 6.6v10.8a1 1 0 0 1-1.6.8l-6.8-5.4a1 1 0 0 1 0-1.6l6.8-5.4a1 1 0 0 1 1.6.8z"/>"#
);

icon!(
    FORWARD,
    r#"<path d="M3 6.6v10.8a1 1 0 0 0 1.6.8l6.8-5.4a1 1 0 0 0 0-1.6L4.6 5.8a1 1 0 0 0-1.6.8z"/><path d="M13 6.6v10.8a1 1 0 0 0 1.6.8l6.8-5.4a1 1 0 0 0 0-1.6l-6.8-5.4a1 1 0 0 0-1.6.8z"/>"#
);

icon!(
    SOUND,
    r#"<path d="M3.5 9h3.2l4.6-4a.8.8 0 0 1 1.3.6v12.8a.8.8 0 0 1-1.3.6L6.7 15H3.5a1 1 0 0 1-1-1v-4a1 1 0 0 1 1-1z"/><path d="M15.8 9a4.2 4.2 0 0 1 0 6M18.6 6.2a8.2 8.2 0 0 1 0 11.6" fill="none" stroke-width="1.9"/>"#
);

icon!(
    QUIET,
    r#"<path d="M3.5 9h3.2l4.6-4a.8.8 0 0 1 1.3.6v12.8a.8.8 0 0 1-1.3.6L6.7 15H3.5a1 1 0 0 1-1-1v-4a1 1 0 0 1 1-1z"/><path d="M15.8 9a4.2 4.2 0 0 1 0 6" fill="none" stroke-width="1.9"/>"#
);

icon!(
    MUTED,
    r#"<path d="M3.5 9h3.2l4.6-4a.8.8 0 0 1 1.3.6v12.8a.8.8 0 0 1-1.3.6L6.7 15H3.5a1 1 0 0 1-1-1v-4a1 1 0 0 1 1-1z"/><path d="M16 9.5l5 5M21 9.5l-5 5" fill="none" stroke-width="1.9"/>"#
);

icon!(
    FULLSCREEN,
    r#"<path d="M4 9.5V6a2 2 0 0 1 2-2h3.5M14.5 4H18a2 2 0 0 1 2 2v3.5M20 14.5V18a2 2 0 0 1-2 2h-3.5M9.5 20H6a2 2 0 0 1-2-2v-3.5" fill="none" stroke-width="2"/>"#
);

icon!(
    LEAVE_FULLSCREEN,
    r#"<path d="M9.5 4v3.5a2 2 0 0 1-2 2H4M20 9.5h-3.5a2 2 0 0 1-2-2V4M14.5 20v-3.5a2 2 0 0 1 2-2H20M4 14.5h3.5a2 2 0 0 1 2 2V20" fill="none" stroke-width="2"/>"#
);

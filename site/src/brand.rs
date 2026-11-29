//! The identity of FERRO, drawn in Rust: the mark, the wordmark, the icons of the
//! interface, and the images made from them (favicon, app icons, social image).

use paquets::prelude::*;

pub const INK: &str = "#0a0908";
pub const DARK: &str = "#140a05";

/// The gradient of molten iron, as SVG stops.
const STOPS: &str = r##"<stop offset="0" stop-color="#ffc35a"/><stop offset=".5" stop-color="#ff6a1f"/><stop offset="1" stop-color="#d92b12"/>"##;

/// The letter F and its ember, on the 64 × 64 grid of the mark.
const GLYPH: &str =
    r#"<path d="M20 14h27v9H30v6.5h13V38H30v12H20z"/><circle cx="45.5" cy="45.5" r="4.2"/>"#;

/// The mark as a standalone SVG file: a tile of molten iron stamped with an F.
/// `radius` rounds the tile (0 for icons the system masks itself), `scale` shrinks the
/// letter inside it (the safe zone of maskable icons).
pub fn mark_svg(size: u32, radius: f32, scale: f32) -> String {
    let offset = 32.0 * (1.0 - scale);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">{STOPS}</linearGradient></defs><rect width="64" height="64" rx="{radius}" fill="url(#g)"/><g fill="{DARK}" transform="translate({offset} {offset}) scale({scale})">{GLYPH}</g></svg>"##
    )
}

/// The mark inside a page. `id` names its gradient: unique per page.
pub fn mark(id: &str) -> Element {
    svg()
        .class("mark")
        .attr("viewBox", "0 0 64 64")
        .attr("aria-hidden", "true")
        .html(format!(
            r##"<defs><linearGradient id="{id}" x1="0" y1="0" x2="1" y2="1">{STOPS}</linearGradient></defs><rect width="64" height="64" rx="15" fill="url(#{id})"/><g fill="{DARK}">{GLYPH}</g>"##
        ))
}

/// The five letters of the wordmark, as strokes on a 256 × 56 grid.
const LETTERS: [&str; 5] = [
    "M0 56V0h38M0 27h28",
    "M92 0H54v56h38M54 27h28",
    "M108 56V0h22a14 14 0 0 1 0 28h-22M128 28l18 28",
    "M162 56V0h22a14 14 0 0 1 0 28h-22M182 28l18 28",
    "M236 0a20 28 0 1 0 0 56 20 28 0 1 0 0-56z",
];

/// The wordmark FERRO, each letter a stroke that CSS can draw (`pathLength` is 1).
pub fn wordmark(id: &str) -> Element {
    let letters: String = LETTERS
        .iter()
        .enumerate()
        .map(|(i, d)| format!(r#"<path class="wm__l" style="--i:{i}" pathLength="1" d="{d}"/>"#))
        .collect();
    svg()
        .class("wm")
        .attr("viewBox", "-6 -6 268 68")
        .attr("aria-hidden", "true")
        .html(format!(
            r##"<defs><linearGradient id="{id}" x1="0" y1="0" x2="1" y2="1" gradientUnits="userSpaceOnUse" gradientTransform="scale(256 56)">{STOPS}</linearGradient></defs><g fill="none" stroke="url(#{id})" stroke-width="10">{letters}</g>"##
        ))
}

/// The image shared on social networks (1200 × 630): the mark and the wordmark on the
/// dark forge.
pub fn social_svg() -> String {
    let letters: String = LETTERS
        .iter()
        .map(|d| format!(r#"<path d="{d}"/>"#))
        .collect();
    let mut embers = String::new();
    // A fixed scatter of embers (a small linear congruential generator).
    let mut seed: u32 = 26;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / 16_777_216.0
    };
    for _ in 0..70 {
        let (x, y, r, o) = (
            next() * 1200.0,
            next() * 630.0,
            1.0 + next() * 3.2,
            0.15 + next() * 0.6,
        );
        embers.push_str(&format!(
            r##"<circle cx="{x:.0}" cy="{y:.0}" r="{r:.1}" fill="#ffb23f" opacity="{o:.2}"/>"##
        ));
    }
    let mut grid = String::new();
    for x in (0..=1200).step_by(60) {
        grid.push_str(&format!(r#"<path d="M{x} 0V630"/>"#));
    }
    for y in (0..=630).step_by(60) {
        grid.push_str(&format!(r#"<path d="M0 {y}H1200"/>"#));
    }
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="630" viewBox="0 0 1200 630"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">{STOPS}</linearGradient><linearGradient id="w" x1="0" y1="0" x2="256" y2="56" gradientUnits="userSpaceOnUse">{STOPS}</linearGradient><radialGradient id="glow" cx="600" cy="700" r="640" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="#ff6a1f" stop-opacity=".55"/><stop offset=".55" stop-color="#d92b12" stop-opacity=".12"/><stop offset="1" stop-color="#0a0908" stop-opacity="0"/></radialGradient></defs><rect width="1200" height="630" fill="{INK}"/><g stroke="#ffe8d0" stroke-opacity=".05" stroke-width="1">{grid}</g><rect width="1200" height="630" fill="url(#glow)"/>{embers}<g transform="translate(528 96) scale(2.25)"><rect width="64" height="64" rx="15" fill="url(#g)"/><g fill="{DARK}">{GLYPH}</g></g><g transform="translate(248 316) scale(2.75)" fill="none" stroke="url(#w)" stroke-width="10">{letters}</g><rect x="520" y="540" width="160" height="6" rx="3" fill="url(#g)"/></svg>"##
    )
}

/// The path of an icon of the interface, on a 24 × 24 grid.
fn icon_path(name: &str) -> &'static str {
    match name {
        "arrow" => "M5 12h14M13 6l6 6-6 6",
        "play" => "M7 4.5v15l12-7.5z",
        "up" => "M12 19V5M6 11l6-6 6 6",
        "check" => "M5 12.5l4.5 4.5L19 7.5",
        "copy" => "M9 9h10v10H9zM5 15V5h10",
        "zap" => "M13 2L4 14h7l-1 8 9-12h-7l1-8z",
        "sure" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM8 12.5l3 3 5-6",
        "lock" => "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
        "cpu" => {
            "M7 7h10v10H7zM10 10h4v4h-4zM9 3v4M15 3v4M9 17v4M15 17v4M3 9h4M3 15h4M17 9h4M17 15h4"
        }
        "download" => "M12 4v11M7 11l5 5 5-5M5 20h14",
        "upload" => "M12 15V4M7 8l5-5 5 5M5 14v6h14v-6",
        "graph" => {
            "M6 4a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM18 4a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM12 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM7 7.8l4 8.4M17 7.8l-4 8.4M8 6h8"
        }
        "refresh" => "M20 11a8 8 0 0 0-14.5-4M4 4v4h4M4 13a8 8 0 0 0 14.5 4M20 20v-4h-4",
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM16.5 16.5L21 21",
        "tag" => "M4 4h8l8 8-8 8-8-8zM8.5 8.5h.01",
        "code" => "M8 5L3 12l5 7M16 5l5 7-5 7M13.5 4l-3 16",
        "server" => "M4 5h16v6H4zM4 13h16v6H4zM7.5 8h.01M7.5 16h.01",
        "database" => {
            "M5 6c0-1.7 3.1-3 7-3s7 1.3 7 3-3.1 3-7 3-7-1.3-7-3zM5 6v6c0 1.7 3.1 3 7 3s7-1.3 7-3V6M5 12v6c0 1.7 3.1 3 7 3s7-1.3 7-3v-6"
        }
        "alert" => "M12 3L2.5 20h19zM12 10v5M12 17.5h.01",
        "trash" => "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6",
        "globe" => {
            "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18"
        }
        "shield" => "M12 3l8 3v6c0 4.5-3.2 7.8-8 9-4.8-1.2-8-4.5-8-9V6zM8.5 12l2.5 2.5 4.5-5",
        "package" => "M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9",
        "hammer" => "M14 4l6 6-2.5 2.5-6-6zM12.5 8.5L4 17l3 3 8.5-8.5",
        "archive" => "M3 5h18v4H3zM5 9v10h14V9M10 13h4",
        "git" => {
            "M6 3v12M6 15a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM18 3a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM18 9c0 5-12 3-12 6"
        }
        "laptop" => "M5 5h14v10H5zM2 19h20",
        "terminal" => "M4 5h16v14H4zM7.5 9.5l3 2.5-3 2.5M12.5 15h4",
        "window" => "M3 5h18v14H3zM3 9h18M6.5 7h.01M9.5 7h.01",
        "external" => "M14 4h6v6M20 4l-9 9M18 14v6H4V6h6",
        "layers" => "M12 3l9 5-9 5-9-5zM3 12.5l9 5 9-5M3 17l9 5 9-5",
        "book" => "M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3zM5 17a3 3 0 0 1 3-3h11M9 8h6",
        "gauge" => "M4 18a9 9 0 1 1 16 0M12 13l4-5",
        "clock" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3.5 2",
        "key" => "M15 4a5 5 0 1 0 0 10 5 5 0 0 0 0-10zM11.5 12.5L3 21M6 18l2.5 2.5",
        "spark" => {
            "M12 3v4M12 17v4M3 12h4M17 12h4M6 6l2.5 2.5M15.5 15.5L18 18M18 6l-2.5 2.5M8.5 15.5L6 18"
        }
        _ => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z",
    }
}

/// A line icon of the interface.
pub fn icon(name: &str) -> Element {
    svg()
        .class("icon")
        .attr("viewBox", "0 0 24 24")
        .attr("aria-hidden", "true")
        .html(format!(r#"<path pathLength="1" d="{}"/>"#, icon_path(name)))
}

/// The GitHub mark.
pub fn github() -> Element {
    svg()
        .class("icon icon--fill")
        .attr("viewBox", "0 0 24 24")
        .attr("aria-hidden", "true")
        .html(r#"<path d="M12 .5C5.65.5.5 5.65.5 12c0 5.08 3.29 9.39 7.86 10.91.58.1.79-.25.79-.56v-2.1c-3.2.7-3.88-1.36-3.88-1.36-.52-1.33-1.28-1.69-1.28-1.69-1.05-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.76 2.7 1.25 3.36.96.1-.75.4-1.25.73-1.54-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.29 1.19-3.09-.12-.29-.52-1.46.11-3.05 0 0 .97-.31 3.18 1.18a11 11 0 0 1 5.79 0c2.2-1.49 3.17-1.18 3.17-1.18.63 1.59.23 2.76.11 3.05.74.8 1.19 1.83 1.19 3.09 0 4.42-2.69 5.39-5.25 5.68.41.36.78 1.06.78 2.14v3.17c0 .31.21.67.8.56A11.5 11.5 0 0 0 23.5 12C23.5 5.65 18.35.5 12 .5z"/>"#)
}

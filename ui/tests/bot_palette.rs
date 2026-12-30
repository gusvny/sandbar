use gpui::{Hsla, Rgba};
use sandbar_ui::botlook;
use sandbar_ui::ui::theme::Theme;

const READABLE: f64 = 4.5;
const SELECTED: f32 = 0.12;
const PINNED: f32 = 0.10;

fn luminance(c: Rgba) -> f64 {
    let channel = |v: f32| {
        let v = f64::from(v);
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

fn in_light(fg: Rgba, alpha: f32, background: f64) -> f64 {
    f64::from(alpha) * luminance(fg) + (1.0 - f64::from(alpha)) * background
}

fn blended(fg: Rgba, alpha: f32, bg: Rgba) -> Rgba {
    Rgba { r: alpha * fg.r + (1.0 - alpha) * bg.r, g: alpha * fg.g + (1.0 - alpha) * bg.g, b: alpha * fg.b + (1.0 - alpha) * bg.b, a: 1.0 }
}

fn contrast(ink: f64, background: f64) -> f64 {
    (ink.max(background) + 0.05) / (ink.min(background) + 0.05)
}

fn hex_of(c: Hsla) -> String {
    let r = c.to_rgb();
    format!("#{:02x}{:02x}{:02x}", (r.r * 255.0).round() as u8, (r.g * 255.0).round() as u8, (r.b * 255.0).round() as u8)
}

fn row_backgrounds(t: &Theme) -> Vec<(&'static str, f64)> {
    let (bg, panel, accent, violet) = (t.bg.to_rgb(), t.panel.to_rgb(), t.accent.to_rgb(), t.violet.to_rgb());
    let selected = blended(accent, SELECTED, bg);
    let pinned = blended(violet, PINNED, bg);
    let both = blended(accent, SELECTED, pinned);
    let selected_light = in_light(accent, SELECTED, luminance(bg));
    let pinned_light = in_light(violet, PINNED, luminance(bg));
    vec![
        ("a row", luminance(bg)),
        ("a row under the pointer", luminance(panel)),
        ("a selected row", luminance(selected)),
        ("a selected row, blended in linear light", selected_light),
        ("a row of the waiting group", luminance(pinned)),
        ("a row of the waiting group, blended in linear light", pinned_light),
        ("a selected row of the waiting group", luminance(both)),
        ("a selected row of the waiting group, blended in linear light", in_light(accent, SELECTED, pinned_light)),
    ]
}

fn themes() -> [(&'static str, Theme); 2] {
    [("light", Theme::light()), ("dark", Theme::dark())]
}

#[test]
fn every_bot_colour_reads_on_every_row_background_in_both_themes() {
    for (mode, theme) in themes() {
        let rows = row_backgrounds(&theme);
        assert_eq!(theme.bot_colours.len(), botlook::COLOURS, "{mode}: the palette holds one colour for every place the rule names");
        for (place, colour) in theme.bot_colours.iter().enumerate() {
            assert_eq!(theme.bot_colour(place), *colour, "{mode}: place {place} is that colour");
            let ink = luminance(colour.to_rgb());
            for (where_, background) in &rows {
                assert!(contrast(ink, *background) >= READABLE, "{mode}: bot colour {place} {} has a contrast of {:.2} on {where_}, under {READABLE}", hex_of(*colour), contrast(ink, *background));
            }
        }
    }
}

#[test]
fn a_palette_holds_a_colour_each_and_every_place_is_level_in_lightness() {
    for (mode, theme) in themes() {
        let mut sorted = theme.bot_colours;
        sorted.sort_by(|a, b| hex_of(*a).cmp(&hex_of(*b)));
        sorted.windows(2).for_each(|pair| assert_ne!(pair[0], pair[1], "{mode}: no two places hold one colour"));
        let levels: Vec<f64> = theme.bot_colours.iter().map(|c| luminance(c.to_rgb())).collect();
        let low = levels.iter().cloned().fold(f64::INFINITY, f64::min);
        let high = levels.iter().cloned().fold(0.0, f64::max);
        assert!(high / low <= 1.3, "{mode}: every colour is as dark as the others, so no bot reads heavier and in greyscale the mark tells two apart: {levels:?}");
        assert!(theme.bot_colours.iter().all(|c| c.a == 1.0), "{mode}: a bot's colour is opaque: it must not fade with the row behind it");
    }
}

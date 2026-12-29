//! The colors and the sizes: those of the site in the dark, and their counterparts in the light.

use eframe::egui::{
    Color32, CornerRadius, FontDefinitions, FontFamily, FontId, Margin, Stroke, TextStyle, Theme,
    Ui, Vec2, style::Visuals,
};

#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub ground: Color32,
    pub side: Color32,
    pub card: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub fire: Color32,
    /// What is written on [`Colors::fire`].
    pub on_fire: Color32,
    pub warning: Color32,
    pub good: Color32,
}

const DARK: Colors = Colors {
    ground: Color32::from_rgb(10, 9, 8),
    side: Color32::from_rgb(15, 13, 11),
    card: Color32::from_rgb(21, 18, 15),
    raised: Color32::from_rgb(38, 32, 26),
    line: Color32::from_rgb(52, 45, 38),
    text: Color32::from_rgb(247, 242, 236),
    muted: Color32::from_rgb(181, 170, 157),
    fire: Color32::from_rgb(255, 106, 31),
    on_fire: Color32::from_rgb(26, 12, 4),
    warning: Color32::from_rgb(255, 178, 63),
    good: Color32::from_rgb(95, 227, 155),
};

const LIGHT: Colors = Colors {
    ground: Color32::from_rgb(250, 247, 243),
    side: Color32::from_rgb(242, 236, 229),
    card: Color32::from_rgb(255, 255, 255),
    raised: Color32::from_rgb(238, 230, 221),
    line: Color32::from_rgb(222, 211, 199),
    text: Color32::from_rgb(33, 26, 20),
    muted: Color32::from_rgb(104, 91, 78),
    fire: Color32::from_rgb(184, 66, 6),
    on_fire: Color32::from_rgb(255, 250, 245),
    warning: Color32::from_rgb(140, 84, 0),
    good: Color32::from_rgb(18, 112, 62),
};

pub fn colors(ui: &Ui) -> Colors {
    of(ui.theme())
}

fn of(theme: Theme) -> Colors {
    match theme {
        Theme::Dark => DARK,
        Theme::Light => LIGHT,
    }
}

pub const ROUND: CornerRadius = CornerRadius::same(10);

fn paint(visuals: &mut Visuals, colors: Colors) {
    visuals.panel_fill = colors.ground;
    visuals.window_fill = colors.card;
    visuals.window_stroke = Stroke::new(1.0, colors.line);
    visuals.window_corner_radius = CornerRadius::same(16);
    visuals.extreme_bg_color = colors.side;
    visuals.faint_bg_color = colors.card;
    visuals.override_text_color = Some(colors.text);
    visuals.weak_text_color = Some(colors.muted);
    visuals.warn_fg_color = colors.warning;
    visuals.hyperlink_color = colors.fire;
    // The edge of the field that is being typed in, and the text that is selected there.
    visuals.selection.bg_fill = colors.fire.gamma_multiply(0.45);
    visuals.selection.stroke = Stroke::new(1.5, colors.fire);
    let widgets = &mut visuals.widgets;
    let all = [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ];
    for widget in all {
        widget.corner_radius = ROUND;
        widget.fg_stroke = Stroke::new(1.0, colors.text);
        widget.bg_stroke = Stroke::new(1.0, colors.line);
        widget.expansion = 0.0;
    }
    widgets.inactive.weak_bg_fill = colors.raised;
    widgets.inactive.bg_fill = colors.raised;
    // The one that is pointed at, or that the keyboard is on, is seen by its edge.
    for widget in [&mut widgets.hovered, &mut widgets.active] {
        widget.weak_bg_fill = colors.raised;
        widget.bg_fill = colors.raised;
        widget.bg_stroke = Stroke::new(1.5, colors.fire);
    }
}

pub fn dress(ctx: &eframe::egui::Context) {
    // Arrows and signs are in the font of the commands only.
    let mut fonts = FontDefinitions::default();
    let own = fonts.families.get(&FontFamily::Monospace).cloned();
    if let (Some(all), Some(own)) = (fonts.families.get_mut(&FontFamily::Proportional), own) {
        all.extend(own);
    }
    ctx.set_fonts(fonts);
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |style| {
            paint(&mut style.visuals, of(theme));
            style.spacing.item_spacing = Vec2::new(8.0, 8.0);
            style.spacing.button_padding = Vec2::new(12.0, 6.0);
            style.spacing.interact_size.y = 30.0;
            style.spacing.window_margin = Margin::same(22);
            style.text_styles = [
                (TextStyle::Heading, FontId::proportional(24.0)),
                (TextStyle::Body, FontId::proportional(15.0)),
                (TextStyle::Button, FontId::proportional(15.0)),
                (TextStyle::Small, FontId::proportional(13.0)),
                (TextStyle::Monospace, FontId::monospace(14.0)),
            ]
            .into();
        });
    }
}

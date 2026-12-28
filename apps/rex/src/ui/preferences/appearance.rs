//! Window-local appearance. A temporary header lies over the pane so
//! moving the pointer never changes the terminal's row count.

use super::*;

#[derive(Default)]
pub(in crate::ui) struct Headers {
    pub(in crate::ui) hovered: Option<BlockKey>,
    pub(in crate::ui) revealed: Option<BlockKey>,
    ticket: u64,
}

impl Headers {
    pub(in crate::ui) fn hover(&mut self, pane: &BlockKey, over: bool) -> bool {
        match (over, self.hovered.as_ref() == Some(pane)) {
            (true, false) => self.hovered = Some(pane.clone()),
            (false, true) => self.hovered = None,
            _ => return false,
        }
        true
    }

    pub(super) fn reveal(window: &mut RexWindow, cx: &mut olo_kit::Cx<RexWindow>) -> ProviderRun {
        let Some(key) = window.focused_block_key().filter(|_| window.shows_terminals(f32::from(cx.viewport_size().width))) else {
            return ProviderRun::refused("Select a terminal pane first.");
        };
        let state = cx.window_state::<Headers>();
        state.revealed = Some(key);
        state.ticket = state.ticket.wrapping_add(1);
        let ticket = state.ticket;
        window.redraw_panes(cx);
        cx.after_do(Duration::from_secs(3), move |window, cx| {
            let state = cx.window_state::<Headers>();
            if state.ticket == ticket {
                state.revealed = None;
                window.redraw_panes(cx);
            }
        });
        ProviderRun::done(Value::Null)
    }
}

pub(in crate::ui) fn border(model: &SettingsModel, theme: &TerminalTheme) -> Option<olo_kit::Hsla> {
    let opacity = model.number("client.setting.interface.active_panes.active_border_opacity");
    if !model.flag("client.setting.interface.active_panes.active_border") || opacity == 0.0 {
        return None;
    }
    let index = match model.text("client.setting.interface.active_panes.active_border_color") {
        "red" => 1,
        "green" => 2,
        "yellow" => 3,
        "blue" => 4,
        "magenta" => 5,
        "cyan" => 6,
        "text" => return Some(hsla(theme.foreground).opacity(opacity)),
        _ => return Some(style::c(theme::palette().keyboard_navigation).opacity(opacity)),
    };
    Some(hsla(theme.palette.get(index).copied().unwrap_or(theme.foreground)).opacity(opacity))
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct TabIcons<'a> {
    pub(in crate::ui) limit: usize,
    color: &'a str,
    tint: Option<olo_kit::Hsla>,
}

impl<'a> TabIcons<'a> {
    pub(in crate::ui) fn new(model: &'a SettingsModel, theme: &TerminalTheme) -> Self {
        let tint = match model.text("client.setting.interface.tabs.shell_icon_theme") {
            "theme" => Some(hsla(theme.foreground)),
            "theme_accent" => Some(style::c(theme::palette().keyboard_navigation)),
            _ => None,
        };
        Self { limit: model.number("client.setting.interface.tabs.count") as usize, color: model.text("client.setting.interface.tabs.color"), tint }
    }

    fn colored(self, active: bool, focused: bool) -> bool {
        match self.color {
            "always" => true,
            "active_tabs" => active,
            "active_panes" => active && focused,
            _ => false,
        }
    }

    pub(in crate::ui) fn icon(self, active: bool, focused: bool, agent: bool, activity: AgentActivity, help: crate::agent::Help) -> widgets::strip::PaintFn {
        let colored = self.colored(active, focused);
        let tint = self.tint;
        Rc::new(move |g, bounds| {
            // Activity and approval marks keep their own colors.
            if activity != AgentActivity::Idle || help.keep_going || help.auto_approve {
                paint_activity_icon_of(g, bounds, activity, &help, agent);
            } else if !colored {
                icons::paint_grey(g, bounds, if agent { AGENT_ICON } else { "terminal" });
            } else if !agent && let Some(color) = tint {
                icons::paint_tinted(g, bounds, "terminal", color);
            } else {
                paint_activity_icon_of(g, bounds, activity, &help, agent);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_hover_exit_does_not_hide_another_panes_header() {
        let root = BlockKey { host_key: "one".into(), session_id: "s".into(), block_id: "a".into() };
        let next = BlockKey { host_key: "two".into(), ..root.clone() };
        let mut headers = Headers::default();
        assert!(headers.hover(&root, true));
        assert!(headers.hover(&next, true));
        assert!(!headers.hover(&root, false));
        assert_eq!(headers.hovered, Some(next.clone()));
        assert!(headers.hover(&next, false));
        assert!(headers.hovered.is_none());
    }

    #[test]
    fn tab_color_distinguishes_the_active_tab_from_its_focused_pane() {
        for (color, expected) in [("never", [false, false, false]), ("active_panes", [false, false, true]), ("active_tabs", [false, true, true]), ("always", [true, true, true])] {
            let icons = TabIcons { limit: 1, color, tint: None };
            assert_eq!([icons.colored(false, true), icons.colored(true, false), icons.colored(true, true)], expected);
        }
    }
}

#[derive(Default, Clone, Copy, Hash)]
pub(in crate::ui) struct Bars {
    tint: bool,
    gloss: bool,
}

impl Bars {
    pub(in crate::ui) fn new(model: &SettingsModel) -> Self {
        Self { tint: model.flag("client.setting.interface.appearance.tint"), gloss: model.text("client.setting.interface.appearance.style") == "glass" }
    }

    pub(in crate::ui) fn ground(self, p: &olo_theme::Palette) -> olo_theme::Rgba {
        if self.tint { olo_theme::mix(p.panel_background, p.keyboard_navigation, 0.10) } else { p.panel_background }
    }

    pub(in crate::ui) fn paint(self, g: &mut Painter, b: Bounds<Pixels>, p: &olo_theme::Palette) {
        let base = style::c(self.ground(p));
        style::fill_rect(g, b, base);
        if self.gloss && p.gloss[3] > 0 {
            let shine = style::c(p.gloss);
            style::vgradient(g, b, shine, shine.opacity(0.0));
        }
    }
}

#[derive(Default)]
struct Focus {
    pane: Option<BlockKey>,
    since: Option<Instant>,
}

/// Start once on focus transfer. A terminal repaint never restarts it.
pub(in crate::ui) fn outline(model: &SettingsModel, key: &BlockKey, color: olo_kit::Hsla, cx: &mut olo_kit::Cx<PanesView>) -> Element {
    let focus = cx.window_state::<Focus>();
    if focus.pane.as_ref() != Some(key) {
        focus.since = focus.pane.replace(key.clone()).map(|_| Instant::now());
    }
    let style = model.text("client.setting.interface.active_panes.active_border_animation");
    let move_line = style == "move";
    let timing = focus.since.zip(model.animation_time()).filter(|_| style != "off");
    canvas(move |g, b| {
        let progress = timing.map_or(1.0, |(at, duration)| (at.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0));
        if progress >= 1.0 {
            style::frame_rect(g, b, color);
            return;
        }
        if move_line {
            let part = 0.25 + 0.75 * progress;
            let x = b.size.width * part;
            let y = b.size.height * part;
            style::hline(g, b.left(), b.left() + x, b.top(), color);
            style::vline_left_of(g, b.right(), b.top(), b.top() + y, color);
            style::hline_above(g, b.right() - x, b.right(), b.bottom(), color);
            style::vline(g, b.left(), b.bottom() - y, b.bottom(), color);
        } else {
            style::frame_rect(g, b, color.opacity(0.4 + 0.6 * progress));
        }
        g.paint_again_within(0.0);
    })
    .absolute()
    .inset_0()
}

pub(in crate::ui) fn notice(model: &SettingsModel, text: &olo_kit::SharedString, serial: u64, available: f32, cx: &mut olo_kit::Cx<RexWindow>) -> Element {
    let position = model.text("client.setting.notifications.overview.position");
    let mut row = div().absolute().left(px(m::SPACING)).right(px(m::SPACING)).flex().flex_row();
    row = if position.starts_with("top_") { row.top(px(m::SPACING)) } else { row.bottom(px(m::SPACING)) };
    if position.ends_with("_right") {
        row = row.justify_end();
    } else if position.ends_with("_center") {
        row = row.justify_center();
    }
    let width = f32::from(style::text_width(text.to_string(), style::PLAIN_SIZE, style::ui_font(FontWeight::NORMAL))) + m::CONTROL_HEIGHT + 3.0 * m::TIGHT;
    let width = width.min(available - 2.0 * m::SPACING).max(m::CONTROL_HEIGHT);
    let dismiss = GlyphButton::new("Dismiss Notice", Glyph::Close).on_click(cx.listener(move |window: &mut RexWindow, _, cx| {
        if window.notice.serial == serial {
            window.dismiss_notice(cx);
        }
    }));
    row.child(
        div()
            .id(("rex-notice", serial))
            .on_hover(cx.listener(move |window: &mut RexWindow, over: &bool, cx| {
                if window.notice.hover(serial, *over) {
                    cx.invalidate();
                }
            }))
            .relative()
            .w(px(width))
            .occlude()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(m::TIGHT))
            .p(px(m::TIGHT))
            .child(
                canvas(|g, b| {
                    let p = theme::palette();
                    style::fill_rect(g, b, style::c(p.panel_background));
                    style::frame_rect(g, b, style::c(p.keyboard_navigation));
                })
                .absolute()
                .inset_0(),
            )
            .child(div().min_w_0().flex_1().child(StringView::new(text.clone()).wrap(true).lines(2)))
            .child(dismiss),
    )
}

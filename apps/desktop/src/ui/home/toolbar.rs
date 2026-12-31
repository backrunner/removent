use super::*;

// Keep AppKit's traffic lights centered in the same row as the GPUI controls.
pub const HOME_TOOLBAR_HEIGHT: f32 = if cfg!(target_os = "macos") { 52. } else { 34. };

fn toolbar_button(id: &'static str, glyph: &'static str, label: String) -> Button {
    Button::new(id)
        .debug_selector(move || id.into())
        .accessibility_label(label.clone())
        .tooltip(label)
        .ghost()
        .small()
        .size(px(30.))
        .rounded_full()
        .icon(icon(glyph).size(px(18.)))
}

impl HomeView {
    pub(super) fn sidebar_width(&self, window: &Window) -> f32 {
        if self.settings_open {
            200.
        } else if window.viewport_size().width < px(1000.) {
            228.
        } else {
            256.
        }
    }

    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_hidden = !self.sidebar_hidden;
        self.sharing_open = false;
        // Don't leave keyboard focus on a hidden search field or navigation row.
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn render_title_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = cx.theme().colors;
        let sidebar = !self.sidebar_hidden;
        let leading = if cfg!(target_os = "macos") && !window.is_fullscreen() {
            88.
        } else {
            10.
        };
        let toggle_label = t!(if sidebar {
            "action.hide_sidebar"
        } else {
            "action.show_sidebar"
        });
        let navigation = div()
            .debug_selector(|| "sidebar-toolbar".into())
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_end()
            .pl(px(leading))
            .pr(px(10.))
            .when(sidebar, |el| {
                el.w(px(self.sidebar_width(window)))
                    .bg(colors.sidebar)
                    .border_r_1()
                    .border_color(colors.border)
            })
            .child(
                toolbar_button("toggle-sidebar", "sidebar", toggle_label.to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            );
        let heading =
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_3()
                .px_4()
                .when(self.settings_open, |el| {
                    el.child(
                        toolbar_button(
                            "settings-back",
                            "chevron-left",
                            t!("settings.back_to_devices").to_string(),
                        )
                        .surface()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_settings_open(false, window, cx)
                        })),
                    )
                })
                .child(
                    div()
                        .debug_selector(|| "toolbar-heading".into())
                        .text_size(px(16.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .min_w_0()
                        .truncate()
                        .child(if self.settings_open {
                            self.section_title()
                        } else {
                            "Removent".to_string()
                        }),
                );

        // The local page has its own prominent Add button. In Settings the
        // leading Back button replaces the gear rather than changing its meaning.
        let add = self.settings_open || self.selected.is_some();
        let actions = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(1.))
            .bg(colors.group_box)
            .border_1()
            .border_color(colors.border)
            .rounded_full()
            .when(add, |row| {
                row.child(
                    toolbar_button(
                        "title-add-connection",
                        "plus",
                        t!("connection.add").to_string(),
                    )
                    .disabled(self.connecting.is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_connection_dialog(None, window, cx)
                    })),
                )
            })
            .when(!self.settings_open, |row| {
                row.child(
                    toolbar_button(
                        "title-settings",
                        "settings",
                        t!("settings.title").to_string(),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                )
            });

        TitleBar::new()
            .h(px(HOME_TOOLBAR_HEIGHT))
            .pl_0()
            .border_b_0()
            .bg(colors.background)
            .child(navigation)
            .child(heading)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .pr_4()
                    .child(self.render_sharing_indicator(cx))
                    .child(actions),
            )
    }
}

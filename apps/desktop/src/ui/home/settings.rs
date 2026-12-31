use super::*;

mod appearance;
mod otp;
#[cfg(any(target_os = "macos", windows))]
mod power;
mod security;
mod startup;

// Keep the navigation order independent of the section indices.
const SECTIONS: &[(usize, &str, &str, u32)] = &[
    (0, "settings", "settings.general", 0x66758C),
    (1, "sun", "settings.appearance", 0xB86912),
    (2, "shield-check", "settings.security", 0x158365),
    (3, "wifi", "settings.sharing", 0x366BD6),
    (5, "search", "settings.discovery", 0x7360CA),
    (6, "cloud", "sync.title", 0x147FB3),
    (4, "info", "settings.system", 0x526178),
];

impl HomeView {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_hidden = false;
        self.sharing_open = false;
        if self.settings_open {
            // Repeated Settings commands must preserve any pending editor.
            cx.notify();
        } else {
            self.set_settings_open(true, window, cx);
        }
    }

    pub(super) fn set_settings_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_authentication_form(window, cx);
        self.sharing_open = false;
        self.settings_open = open;
        #[cfg(target_os = "macos")]
        {
            self.startup_details_open = false;
            if open && self.settings_section == 0 {
                self.engine.refresh_startup_settings();
            }
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn select_settings_section(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_section != index {
            self.reset_authentication_form(window, cx);
            #[cfg(target_os = "macos")]
            {
                self.startup_details_open = false;
            }
        }
        self.settings_section = index;
        #[cfg(target_os = "macos")]
        if index == 0 {
            self.engine.refresh_startup_settings();
        }
        cx.notify();
    }

    pub(super) fn render_settings_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let mut navigation = div()
            .id("settings-navigation")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(2.))
            .px_2()
            .pb_2();
        for &(index, name, key, color) in SECTIONS {
            if index == 6 && !cfg!(target_os = "macos") {
                continue;
            }
            let item = Button::new(("settings-tab", index))
                .accessibility_label(t!(key).to_string())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .size(px(22.))
                                .rounded(px(6.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(gpui::rgb(color))
                                .child(icon(name).size(px(15.)).text_color(gpui::white())),
                        )
                        .child(div().text_size(px(13.)).child(t!(key).to_string())),
                )
                .w_full()
                .justify_start()
                .px(px(7.))
                .h(px(34.))
                .rounded(px(8.))
                .sidebar(self.settings_section == index)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_settings_section(index, window, cx);
                }));
            #[cfg(test)]
            let item = div()
                .debug_selector(move || format!("settings-nav-{index}"))
                .child(item);
            navigation = navigation.child(item);
        }
        div()
            .debug_selector(|| "settings-sidebar".into())
            .w(px(self.sidebar_width(window)))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(colors.sidebar)
            .border_r_1()
            .border_color(colors.border)
            .child(navigation)
    }

    pub(super) fn section_title(&self) -> String {
        let key = SECTIONS
            .iter()
            .find(|s| s.0 == self.settings_section)
            .map_or("settings.system", |s| s.2);
        t!(key).to_string()
    }

    pub(super) fn render_settings(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let content = div().flex().flex_col().gap_5().w_full().min_w_0();
        let content = match self.settings_section {
            0 => content
                .children(self.render_startup_settings(cx))
                .child(self.render_general_settings(cx)),
            1 => content.child(self.render_appearance_settings(cx)),
            2 => content.child(self.render_security_settings(cx)),
            3 => content.child(self.render_sharing_settings(cx)),
            5 => content.child(self.render_discovery_settings(cx)),
            6 => content.child(self.render_cloud_sync(cx)),
            _ => {
                let system = content.child(self.render_update_section(window, cx));
                #[cfg(any(target_os = "macos", windows))]
                let system = system.child(self.render_power_settings(cx));
                system.child(self.render_folders(cx))
            }
        };
        div()
            .id(("settings-content", self.settings_section))
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(760.))
                    .mx_auto()
                    .px_6()
                    .pt_2()
                    .pb_6()
                    .child(content),
            )
    }

    fn render_general_settings(&self, cx: &mut Context<Self>) -> Div {
        let settings = self.engine.settings();
        let name = self.device_name_input.read(cx).value();
        let language = {
            let view = cx.entity();
            segmented(
                "language",
                &[
                    t!("settings.language.system").to_string(),
                    "English".into(),
                    "中文".into(),
                ],
                match settings.language {
                    Language::System => 0,
                    Language::En => 1,
                    Language::ZhCn => 2,
                },
                Rc::new(move |i, _, window, app| {
                    view.update(app, |this, cx| {
                        this.set_language(
                            match i {
                                1 => Language::En,
                                2 => Language::ZhCn,
                                _ => Language::System,
                            },
                            window,
                            cx,
                        )
                    });
                }),
                cx,
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group_title(t!("settings.local").to_string(), cx))
            .child(
                form_group(cx)
                    .child(
                        settings_row()
                            .debug_selector(|| "device-name-row".into())
                            .child(setting_title(t!("settings.device_name").to_string()).flex_1())
                            .child(
                                div()
                                    .w(px(320.))
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(compact_input(&self.device_name_input)),
                                    )
                                    .when(name.trim() != settings.device_name, |row| {
                                        row.child(
                                            Button::new("save-device-name")
                                                .debug_selector(|| "save-device-name".into())
                                                .label(t!("action.save").to_string())
                                                .primary()
                                                .h(px(30.))
                                                .small()
                                                .flex_shrink_0()
                                                .disabled(name.trim().is_empty())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.save_device_name(cx)
                                                })),
                                        )
                                    }),
                            ),
                    )
                    .child(settings_divider(cx))
                    .child(
                        settings_row()
                            .debug_selector(|| "language-row".into())
                            .child(setting_title(t!("settings.language").to_string()).flex_1())
                            .child(language),
                    ),
            )
    }

    fn render_appearance_settings(&self, cx: &mut Context<Self>) -> Div {
        let settings = self.engine.settings();
        let selector = {
            let view = cx.entity();
            segmented(
                "theme",
                &[
                    t!("settings.theme.system").to_string(),
                    t!("settings.theme.dark").to_string(),
                    t!("settings.theme.light").to_string(),
                ],
                match settings.theme {
                    ThemePref::System => 0,
                    ThemePref::Dark => 1,
                    ThemePref::Light => 2,
                },
                Rc::new(move |i, _, window, app| {
                    view.update(app, |this, cx| {
                        this.set_theme(
                            match i {
                                1 => ThemePref::Dark,
                                2 => ThemePref::Light,
                                _ => ThemePref::System,
                            },
                            window,
                            cx,
                        )
                    });
                }),
                cx,
            )
        };
        form_group(cx).child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .items_start()
                .gap_5()
                .p_5()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_3()
                        .child(setting_title(t!("settings.color_mode").to_string()))
                        .child(selector),
                )
                .child(appearance::theme_preview(cx)),
        )
    }

    fn render_sharing_settings(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let settings = self.engine.settings();
        let group =
            form_group(cx)
                .child(
                    settings_row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(setting_title(t!("settings.vnc_enabled").to_string()))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            sidebar_tag("VNC".into(), false, cx)
                                                .h(px(22.))
                                                .px_2()
                                                .text_size(px(11.)),
                                        )
                                        .child(
                                            sidebar_tag("Apple Remote Desktop".into(), false, cx)
                                                .h(px(22.))
                                                .px_2()
                                                .text_size(px(11.)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .ml_1()
                                                .text_size(px(11.))
                                                .text_color(colors.muted_foreground)
                                                .child(t!("settings.tcp_port").to_string())
                                                .child(
                                                    div()
                                                        .font_family(
                                                            cx.theme().mono_font_family.clone(),
                                                        )
                                                        .child(settings.vnc_port.to_string()),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            Switch::new("vnc-enabled")
                                .accessibility_label(t!("settings.vnc_enabled").to_string())
                                .checked(settings.vnc_enabled)
                                .on_click(cx.listener(|this, checked, _, cx| {
                                    if this.persist_settings(|s| s.vnc_enabled = *checked) {
                                        this.set_status(
                                            t!("status.vnc_updated").to_string(),
                                            StatusTone::Ok,
                                        );
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .when(settings.vnc_enabled, |el| {
                    let changed =
                        self.vnc_password_input.read(cx).value().as_str() != settings.vnc_password;
                    el.child(settings_divider(cx)).child(
                        settings_row()
                            .child(setting_title(t!("settings.vnc_password").to_string()).flex_1())
                            .child(
                                div()
                                    .w(px(320.))
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().flex_1().min_w_0().child(
                                        compact_input(&self.vnc_password_input).mask_toggle(),
                                    ))
                                    .when(changed, |row| {
                                        row.child(
                                            Button::new("save-vnc")
                                                .label(t!("action.save").to_string())
                                                .primary()
                                                .h(px(30.))
                                                .small()
                                                .flex_shrink_0()
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| this.save_vnc(cx)),
                                                ),
                                        )
                                    }),
                            ),
                    )
                });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group)
            .child(setting_note(
                t!("settings.sharing_scope_hint").to_string(),
                cx,
            ))
    }

    fn render_discovery_settings(&self, cx: &mut Context<Self>) -> Div {
        let settings = self.engine.settings();
        let mut group = form_group(cx);
        for (index, protocol) in ConnectionProtocol::ALL.into_iter().enumerate() {
            if index > 0 {
                group = group.child(settings_divider(cx));
            }
            let toggle = Switch::new(("discovery-enabled", index))
                .accessibility_label(protocol.label())
                .checked(crate::discovery::enabled(settings.discovery, protocol))
                .on_click(cx.listener(move |this, checked, _, cx| {
                    let saved = this.persist_settings(|s| match protocol {
                        ConnectionProtocol::Removent => s.discovery.removent = *checked,
                        ConnectionProtocol::Vnc => s.discovery.vnc = *checked,
                        ConnectionProtocol::Rdp => s.discovery.rdp = *checked,
                    });
                    if saved && !*checked {
                        this.devices.retain(|_, row| row.protocol != protocol);
                        if matches!(&this.selected, Some(Selection::Device(id)) if !this.devices.contains_key(id)) {
                            this.selected = None;
                        }
                    }
                    cx.notify();
                }));
            group = group.child(
                settings_row()
                    .child(saved_glyph(protocol, 32., &cx.theme().colors))
                    .child(setting_title(protocol.label()).flex_1())
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .debug_selector(move || format!("discovery-enabled-{index}"))
                            .child(toggle),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(group)
            .child(setting_note(t!("settings.discovery_hint").to_string(), cx))
    }

    fn render_folders(&self, cx: &mut Context<Self>) -> Div {
        let mut group = form_group(cx);
        for (id, key, logs) in [
            ("open-data-dir", "settings.data_dir", false),
            ("open-logs-dir", "settings.logs", true),
        ] {
            let mut path = self.engine.data_dir();
            if logs {
                group = group.child(settings_divider(cx));
                path.push("logs");
            }
            let location = path.display().to_string();
            group = group.child(
                settings_row()
                    .child(setting_title(t!(key).to_string()).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(location.clone()),
                    )
                    .child(
                        Button::new(id)
                            .icon(icon_16("folder"))
                            .label(t!("action.open").to_string())
                            .tooltip(location)
                            .outline()
                            .h(px(30.))
                            .flex_shrink_0()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if logs && let Err(error) = std::fs::create_dir_all(&path) {
                                    this.set_status(
                                        t!("settings.open_logs_failed", err = error.to_string()),
                                        StatusTone::Err,
                                    );
                                    cx.notify();
                                    return;
                                }
                                cx.open_with_system(&path);
                            })),
                    ),
            );
        }
        group
    }
}

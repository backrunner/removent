use super::*;
use gpui_component::menu::{DropdownMenu, PopupMenuItem};

fn meta_row(label: String, value: String, cx: &App) -> Div {
    let colors = cx.theme().colors;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_4()
        .py_3()
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(12.))
                .text_color(colors.muted_foreground)
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .font_family(cx.theme().mono_font_family.clone())
                .child(value),
        )
}

/// Connection entry point and local sharing controls share one quiet content surface.
impl HomeView {
    pub(super) fn render_empty_detail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let connecting = self.connecting.is_some();
        div()
            .id("quick-start-scroll")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .child(
                // my_auto centers the guide vertically when it fits; the margins
                // collapse to zero once content overflows, so scrolling still works.
                div()
                    .max_w(px(760.))
                    .w_full()
                    .mx_auto()
                    .my_auto()
                    .flex_shrink_0()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(icon_tile("remote", 52., colors.accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(px(20.))
                                            .line_height(px(26.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(t!("connection.welcome").to_string()),
                                    )
                                    .child(setting_note(
                                        t!("connection.welcome_hint").to_string(),
                                        cx,
                                    )),
                            )
                            .child(
                                Button::new("open-connection-form")
                                    .debug_selector(|| "open-connection-form".into())
                                    .h(px(36.))
                                    .flex_shrink_0()
                                    .icon(icon_16(if connecting { "x" } else { "plus" }))
                                    .label(
                                        t!(if connecting {
                                            "action.cancel"
                                        } else {
                                            "connection.add"
                                        })
                                        .to_string(),
                                    )
                                    .when(!connecting, |b| b.primary())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.connecting.is_some() {
                                            this.cancel_connection(cx);
                                        } else {
                                            this.open_connection_dialog(None, window, cx);
                                        }
                                    })),
                            ),
                    )
                    .child(form_group(cx).child(self.render_sharing_controls(cx))),
            )
    }

    pub(super) fn render_sharing_controls(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let permissions = |kind: PermissionKind| {
            let granted = self
                .daemon_perms
                .map(|(screen_recording, accessibility)| match kind {
                    PermissionKind::ScreenCapture => screen_recording,
                    PermissionKind::Accessibility => accessibility,
                });
            div()
                .debug_selector(move || format!("permission-{}", kind.slug()))
                .flex()
                .items_center()
                .gap_3()
                .min_h(px(40.))
                .child(
                    icon_16(match kind {
                        PermissionKind::ScreenCapture => "monitor",
                        PermissionKind::Accessibility => "remote",
                    })
                    .text_color(colors.muted_foreground),
                )
                .child(div().flex_1().text_size(px(13.)).child(kind.title()))
                .when(granted == Some(true), |el| {
                    el.child(
                        status_tag(t!("permissions.granted").to_string(), colors.success)
                            .debug_selector(move || format!("permission-granted-{}", kind.slug())),
                    )
                })
                .when(granted == Some(false) && cfg!(target_os = "macos"), |el| {
                    el.child(
                        div()
                            .debug_selector(move || format!("permission-settings-{}", kind.slug()))
                            .child(
                                Button::new(ElementId::Name(
                                    format!("perm-{}", kind.slug()).into(),
                                ))
                                .label(t!("permissions.open_settings").to_string())
                                .disabled(!self.daemon_online)
                                .tooltip(kind.purpose())
                                .outline()
                                .small()
                                .h(px(28.))
                                .rounded(px(6.))
                                .on_click(cx.listener(
                                    move |this, _, _, _| {
                                        this.engine.request_host_permission(kind.host_permission());
                                    },
                                )),
                            ),
                    )
                })
                .when(granted == Some(false) && !cfg!(target_os = "macos"), |el| {
                    el.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.warning)
                            .child(t!("permissions.unavailable").to_string()),
                    )
                })
                .when(granted.is_none(), |el| {
                    el.child(
                        div()
                            .debug_selector(move || format!("permission-unknown-{}", kind.slug()))
                            .text_size(px(12.))
                            .text_color(colors.muted_foreground)
                            .child(if self.daemon_online {
                                t!("permissions.checking").to_string()
                            } else {
                                t!("permissions.daemon_unavailable").to_string()
                            }),
                    )
                })
        };
        let daemon_needs_permissions =
            self.daemon_online && self.daemon_perms.is_some_and(|(sr, ax)| !sr || !ax);
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .px_5()
            .py_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(t!("sharing.title").to_string()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.muted_foreground)
                                    .child(t!("sharing.description").to_string()),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "sharing-switch".into())
                            .flex_shrink_0()
                            .child(
                                Switch::new("host-switch")
                                    .accessibility_label(t!("sharing.title").to_string())
                                    .checked(self.host_on)
                                    .on_click(cx.listener(|this, _, _w, cx| this.toggle_host(cx))),
                            ),
                    ),
            )
            .child(Divider::horizontal())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(permissions(PermissionKind::ScreenCapture))
                    .child(permissions(PermissionKind::Accessibility)),
            )
            .when(daemon_needs_permissions, |el| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.warning)
                        .child(crate::permissions::setup_hint(self.daemon_perms)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_t_1()
                    .border_color(colors.border)
                    .pt_3()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(colors.muted_foreground)
                            .child(t!("device.fingerprint").to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(colors.muted_foreground)
                            .truncate()
                            .child(self.my_fp_short.clone()),
                    )
                    .child(
                        Button::new("copy-fp")
                            .icon(icon_16("copy"))
                            .ghost()
                            .small()
                            .tooltip(t!("device.copy_fingerprint").to_string())
                            .on_click(cx.listener(|this, _, _w, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    this.my_fp_short.clone(),
                                ));
                            })),
                    ),
            )
    }

    pub(super) fn render_device_detail(
        &self,
        fp: &str,
        row: &DeviceRow,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = cx.theme().colors;
        let connecting = self.connecting.is_some();
        let fp_c = fp.to_string();
        let fp_short: String = fp.chars().take(8).collect();
        let native = row.protocol == ConnectionProtocol::Removent;
        let trusted = self.trusted.contains(fp);

        div()
            .flex()
            .flex_col()
            .gap_6()
            .id("device-detail")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .max_w(px(760.))
            .mx_auto()
            .child(
                // Device header
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(saved_glyph(row.protocol, 48., &colors))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(row.name.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(status_tag(
                                        row.protocol.short_label().to_string(),
                                        colors.accent,
                                    ))
                                    .child(status_tag(
                                        t!("device.online").to_string(),
                                        colors.success,
                                    )),
                            ),
                    )
                    .child(
                        div().flex().items_center().flex_shrink_0().gap_2().child(
                            // Cancel immediately releases the form and invalidates queued events.
                            Button::new("connect-device")
                                .h(px(32.))
                                .icon(icon_16(if connecting { "x" } else { "monitor" }))
                                .label(if connecting {
                                    t!("action.cancel").to_string()
                                } else {
                                    t!("action.connect").to_string()
                                })
                                .when(!connecting, |b| b.primary())
                                .when(connecting, |b| b.outline())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if this.connecting.is_some() {
                                        this.cancel_connection(cx);
                                    } else {
                                        this.connect_device(&fp_c, window, cx);
                                    }
                                })),
                        ),
                    ),
            )
            .child(
                // Device metadata shares the grouped surfaces used by settings.
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(group_title(t!("device.info").to_string(), cx))
                    .child(
                        form_group(cx)
                            .child(meta_row(
                                t!("device.address").to_string(),
                                row.addr.to_string(),
                                cx,
                            ))
                            .when(native, |el| {
                                el.child(settings_divider(cx))
                                    .child(meta_row(
                                        t!("device.fingerprint").to_string(),
                                        fp_short,
                                        cx,
                                    ))
                                    .child(settings_divider(cx))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px_4()
                                            .py_3()
                                            .child(setting_note(t!("device.trust").to_string(), cx))
                                            .child(status_tag(
                                                t!(if trusted {
                                                    "device.paired"
                                                } else {
                                                    "device.unpaired"
                                                })
                                                .to_string(),
                                                if trusted {
                                                    colors.success
                                                } else {
                                                    colors.muted_foreground
                                                },
                                            )),
                                    )
                            }),
                    ),
            )
    }

    pub(super) fn render_saved_detail(
        &self,
        entry: &SavedConnection,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = cx.theme().colors;
        let connecting = self.connecting.is_some();
        let id_connect = entry.id.clone();
        let id_edit = entry.id.clone();
        let id_remove = entry.id.clone();
        let wake_target = entry.clone();
        let home = cx.entity().downgrade();

        div()
            .flex()
            .flex_col()
            .gap_6()
            .id("saved-detail")
            .size_full()
            .overflow_y_scroll()
            .p_6()
            .max_w(px(760.))
            .mx_auto()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(saved_glyph(entry.protocol, 48., &colors))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(24.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(entry.display_name()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(status_tag(
                                        entry.protocol.short_label().to_string(),
                                        colors.accent,
                                    ))
                                    .child(status_tag(
                                        t!("saved.subtitle").to_string(),
                                        colors.muted_foreground,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap_2()
                            .child(
                                Button::new("connect-saved")
                                    .h(px(32.))
                                    .icon(icon_16(if connecting { "x" } else { "monitor" }))
                                    .label(if connecting {
                                        t!("action.cancel").to_string()
                                    } else {
                                        t!("action.connect").to_string()
                                    })
                                    .when(!connecting, |b| b.primary())
                                    .when(connecting, |b| b.outline())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.connecting.is_some() {
                                            this.cancel_connection(cx);
                                        } else {
                                            this.connect_saved(&id_connect, window, cx);
                                        }
                                    })),
                            )
                            .when(!connecting, |el| {
                                el.child(
                                    Button::new("edit-saved")
                                        .h(px(32.))
                                        .label(t!("action.edit").to_string())
                                        .outline()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if let Some(entry) =
                                                this.saved.iter().find(|s| s.id == id_edit).cloned()
                                            {
                                                this.open_connection_dialog(
                                                    Some(&entry),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("saved-more")
                                        .size(px(32.))
                                        .icon(icon_16("ellipsis"))
                                        .ghost()
                                        .tooltip(t!("action.more").to_string())
                                        .dropdown_menu_with_anchor(
                                            gpui::Anchor::TopRight,
                                            move |menu, _, _| {
                                                let home = home.clone();
                                                let id_remove = id_remove.clone();
                                                HomeView::wake_menu(
                                                    menu,
                                                    wake_target.clone(),
                                                    home.clone(),
                                                )
                                                .separator()
                                                .item(
                                                    PopupMenuItem::new(
                                                        t!("saved.remove").to_string(),
                                                    )
                                                    .icon(icon_16("trash-2"))
                                                    .on_click(move |_, _, cx| {
                                                        let _ = home.update(cx, |this, cx| {
                                                            if this.connecting.is_none() {
                                                                this.remove_saved(&id_remove, cx);
                                                            }
                                                        });
                                                    }),
                                                )
                                            },
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(group_title(t!("device.info").to_string(), cx))
                    .child(
                        form_group(cx)
                            .child(meta_row(
                                t!("device.address").to_string(),
                                entry.address().to_string(),
                                cx,
                            ))
                            .when(entry.protocol == ConnectionProtocol::Removent, |el| {
                                el.child(settings_divider(cx)).child(meta_row(
                                    t!("connection.video_quality").to_string(),
                                    crate::ui::connection::quality_label(entry.video_quality),
                                    cx,
                                ))
                            })
                            .when(!entry.username.is_empty(), |el| {
                                el.child(settings_divider(cx)).child(meta_row(
                                    t!("connection.username").to_string(),
                                    entry.username.clone(),
                                    cx,
                                ))
                            }),
                    ),
            )
    }
}

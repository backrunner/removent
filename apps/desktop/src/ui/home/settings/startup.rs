use super::*;

impl HomeView {
    pub(super) fn render_startup_settings(&self, cx: &mut Context<Self>) -> Option<Div> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = cx;
            None
        }
        #[cfg(target_os = "macos")]
        {
            let state = self.engine.startup_settings();
            let colors = cx.theme().colors;
            let external = self.engine.startup_is_managed_externally();
            let disabled = state.busy || external;
            let installed = state.system.as_ref().filter(|system| system.installed);
            let title = t!("settings.system_startup").to_string();
            let hint = if external {
                Some("settings.startup_external")
            } else if installed.is_none() && state.error.is_none() && !state.busy {
                Some("settings.system_pending")
            } else {
                None
            };
            let first = settings_row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(setting_title(title.clone()))
                                .when(state.busy, |row| {
                                    row.child(
                                        setting_note(
                                            t!("settings.startup_working").to_string(),
                                            cx,
                                        )
                                        .debug_selector(|| "startup-in-progress".into()),
                                    )
                                }),
                        )
                        .when_some(hint, |el, key| {
                            el.child(setting_note(t!(key).to_string(), cx))
                        }),
                )
                .child(if let Some(system) = installed {
                    Switch::new("system-startup")
                        .accessibility_label(title)
                        .checked(system.enabled)
                        .disabled(disabled)
                        .on_click(cx.listener(|this, on, _, _| this.engine.set_system_startup(*on)))
                        .into_any_element()
                } else {
                    Button::new("install-system-startup")
                        .debug_selector(|| "install-system-startup".into())
                        .label(t!("settings.system_install").to_string())
                        .primary()
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, _| this.engine.set_system_startup(true)))
                        .into_any_element()
                });
            let mut group = form_group(cx).child(first);
            if let Some(system) = installed {
                let needs_update = system.version != env!("CARGO_PKG_VERSION");
                let empty = system.approved_devices.is_empty();
                // The first pairing and a revocation both need a real update,
                // even when one side of the comparison is empty.
                let pending = state.approval_outdated;
                let recheck_only = empty && !pending && !needs_update;
                let expanded = self.startup_details_open;
                let status = if empty {
                    t!("settings.system_no_devices").to_string()
                } else {
                    t!(
                        "settings.system_devices",
                        count = system.approved_devices.len()
                    )
                    .to_string()
                };
                let summary = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Button::new("system-approval-details")
                            .debug_selector(|| "system-approval-details".into())
                            .icon(icon_16(if expanded {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            }))
                            .label(status)
                            .tooltip(t!("settings.system_approval_hint").to_string())
                            .ghost()
                            .small()
                            .h(px(28.))
                            .px_1()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.startup_details_open = !this.startup_details_open;
                                cx.notify();
                            })),
                    )
                    .when(pending, |row| {
                        row.child(status_tag(
                            t!("settings.system_approval_outdated").to_string(),
                            colors.warning,
                        ))
                    })
                    .when(needs_update, |row| {
                        row.child(status_tag(
                            t!("settings.system_update_required").to_string(),
                            colors.warning,
                        ))
                    });
                let action = Button::new("refresh-system-approval")
                    .debug_selector(move || {
                        if recheck_only {
                            "recheck-system-approval".into()
                        } else {
                            "refresh-system-approval".into()
                        }
                    })
                    .label(
                        t!(if recheck_only {
                            "settings.startup_recheck"
                        } else if needs_update {
                            "settings.system_upgrade"
                        } else {
                            "settings.system_refresh"
                        })
                        .to_string(),
                    )
                    .outline()
                    .small()
                    .h(px(28.))
                    .flex_shrink_0()
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, _| {
                        if recheck_only {
                            this.engine.refresh_startup_settings()
                        } else {
                            this.engine.update_system_startup()
                        }
                    }));
                let mut approval = div().flex().flex_col().gap_2().pl_3().pr_4().pb_3().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(summary)
                        .when(recheck_only && state.error.is_none(), |row| {
                            row.child(
                                Button::new("open-security-for-pairing")
                                    .debug_selector(|| "open-security-for-pairing".into())
                                    .label(t!("settings.pair_device").to_string())
                                    .tooltip(t!("settings.system_pair_hint").to_string())
                                    .outline()
                                    .small()
                                    .h(px(28.))
                                    .disabled(disabled)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.select_settings_section(2, window, cx);
                                    })),
                            )
                        })
                        .when(!recheck_only || state.error.is_none(), |row| {
                            row.child(action)
                        }),
                );
                if expanded {
                    let mut details = div()
                        .debug_selector(|| "system-approval-list".into())
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_3()
                        .rounded(px(8.))
                        .bg(colors.background);
                    for peer in &system.approved_devices {
                        details = details.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .text_size(px(12.))
                                .child(icon_16("monitor").text_color(colors.muted_foreground))
                                .child(div().flex_1().min_w_0().truncate().child(peer.name.clone()))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(colors.muted_foreground)
                                        .child(
                                            peer.fingerprint.chars().take(16).collect::<String>(),
                                        ),
                                ),
                        );
                    }
                    if empty && !pending {
                        details = details.child(setting_note(
                            t!("settings.system_pair_hint").to_string(),
                            cx,
                        ));
                    }
                    approval = approval.child(details.child(setting_note(
                        t!("settings.system_approval_hint").to_string(),
                        cx,
                    )));
                }
                group = group.child(approval);
            }
            let login_toggle = Switch::new("launch-at-login")
                .accessibility_label(t!("settings.launch_at_login").to_string())
                .tooltip(t!("settings.launch_at_login_hint").to_string())
                .checked(state.launch_at_login.unwrap_or(false))
                .disabled(disabled || state.launch_at_login.is_none())
                .on_click(cx.listener(|this, on, _, _| this.engine.set_launch_at_login(*on)));
            group = group.child(settings_divider(cx)).child(
                settings_row()
                    .child(setting_title(t!("settings.launch_at_login").to_string()).flex_1())
                    .child(
                        div()
                            .debug_selector(|| "launch-at-login-toggle".into())
                            .child(login_toggle),
                    ),
            );
            let mut content = div()
                .flex()
                .flex_col()
                .gap_2()
                .child(group_title(
                    t!("settings.background_services").to_string(),
                    cx,
                ))
                .child(group);
            if let Some(error) = state.error {
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(setting_note(error, cx).flex_1().text_color(colors.danger))
                        .child(
                            Button::new("recheck-startup")
                                .label(t!("settings.startup_recheck").to_string())
                                .outline()
                                .disabled(disabled)
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.engine.refresh_startup_settings()
                                })),
                        ),
                );
            }
            Some(content)
        }
    }
}

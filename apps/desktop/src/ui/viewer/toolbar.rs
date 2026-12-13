use super::*;

impl ViewerView {
    pub(super) fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        div()
            .absolute()
            .top(px(42.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .when(self.info_visible, |el| el.justify_end().pr_4())
            .child(
                overlay_chip(cx)
                    .debug_selector(|| "viewer-toolbar-chip".into())
                    .child(
                        Button::new("toggle-info")
                            .icon(icon_16("gauge"))
                            .segment(self.info_visible)
                            .compact()
                            .tooltip(t!("viewer.info_tooltip").to_string())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_info(window, cx);
                            })),
                    )
                    .child(
                        Button::new("toggle-fullscreen")
                            .icon(icon_16("maximize"))
                            .ghost()
                            .compact()
                            .tooltip(t!("viewer.fullscreen_tooltip").to_string())
                            .on_click(cx.listener(|_this, _, window, cx| {
                                window.toggle_fullscreen();
                                cx.notify();
                            })),
                    )
                    .when(
                        self.engine.client_is_mobile_host() && !self.observing,
                        |el| {
                            use removent_proto::SystemAction;
                            let actions = [
                                (
                                    "mobile-back",
                                    t!("viewer.mobile_back").to_string(),
                                    Some(t!("viewer.mobile_back_tooltip").to_string()),
                                    SystemAction::Back,
                                ),
                                (
                                    "mobile-home",
                                    t!("viewer.mobile_home").to_string(),
                                    None,
                                    SystemAction::Home,
                                ),
                                (
                                    "mobile-recents",
                                    t!("viewer.mobile_recents").to_string(),
                                    None,
                                    SystemAction::Recents,
                                ),
                                (
                                    "mobile-notifications",
                                    t!("viewer.mobile_notifications").to_string(),
                                    None,
                                    SystemAction::Notifications,
                                ),
                                (
                                    "mobile-lock",
                                    t!("viewer.mobile_lock").to_string(),
                                    None,
                                    SystemAction::LockScreen,
                                ),
                            ];
                            el.child(div().w(px(1.)).h(px(16.)).mx_1().bg(colors.border))
                                .children(actions.into_iter().map(|(id, label, tip, action)| {
                                    let btn =
                                        Button::new(id).label(label).ghost().compact().on_click(
                                            cx.listener(move |this, _, _, _cx| {
                                                this.engine.send_input_system_action(action);
                                            }),
                                        );
                                    if let Some(tip) = tip {
                                        btn.tooltip(tip)
                                    } else {
                                        btn
                                    }
                                }))
                        },
                    )
                    .child(div().w(px(1.)).h(px(16.)).mx_1().bg(colors.border))
                    .child(
                        Button::new("disconnect")
                            .icon(icon_16("power"))
                            .destructive()
                            .compact()
                            .tooltip(
                                t!(if self.observing {
                                    "viewer.stop_observing"
                                } else {
                                    "viewer.disconnect_tooltip"
                                })
                                .to_string(),
                            )
                            .on_click(cx.listener(|this, _, window, _cx| {
                                this.disconnect(window);
                            })),
                    ),
            )
            // Entry transition: fade in while settling 8px down into place.
            .with_animation(
                ElementId::NamedInteger("viewer-toolbar".into(), self.toolbar_seq),
                motion::toolbar_enter(),
                |this, delta| this.top(px(34.) + delta * px(8.)).opacity(delta),
            )
    }

    pub(super) fn render_info(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let muted = gpui::white().opacity(0.65);
        let mut rows = vec![
            (t!("viewer.info_peer").to_string(), self.peer_name.clone()),
            (
                t!("viewer.info_protocol").to_string(),
                self.diagnostics.codec.clone(),
            ),
            (
                t!("viewer.info_duration").to_string(),
                format_duration(self.started.elapsed()),
            ),
            (
                t!("viewer.info_resolution").to_string(),
                if self.width > 0 {
                    format!("{} × {}", self.width, self.height)
                } else {
                    "—".into()
                },
            ),
            (
                t!("viewer.info_display_fps").to_string(),
                format!("{:.1} fps", self.fps_shown),
            ),
            (
                t!("viewer.info_frame_age").to_string(),
                self.last_frame
                    .map(|last| format!("{:.1} s", last.elapsed().as_secs_f64()))
                    .unwrap_or_else(|| "—".into()),
            ),
        ];
        if let Some(video) = self.diagnostics.video {
            if let Some(dxva) = video.dxva {
                rows.push((
                    t!("viewer.info_decoder").to_string(),
                    if dxva {
                        "DXVA (D3D11)".to_string()
                    } else {
                        t!("viewer.info_software").to_string()
                    },
                ));
            }
            rows.extend([
                (
                    t!("viewer.info_rtt").to_string(),
                    if video.rtt_ms > 0. {
                        format!("{:.1} ms", video.rtt_ms)
                    } else {
                        "—".into()
                    },
                ),
                (
                    t!("viewer.info_video_rate").to_string(),
                    format!("{:.2} Mbps", f64::from(video.recv_kbps) / 1000.),
                ),
                (
                    t!("viewer.info_decode_peak").to_string(),
                    video
                        .decode_peak_ms
                        .map(|ms| format!("{ms:.1} ms"))
                        .unwrap_or_else(|| "—".into()),
                ),
            ]);
        }
        if let Some(stats) = self.diagnostics.vnc {
            rows.extend([
                (
                    t!("viewer.info_receive_fps").to_string(),
                    format!("{:.1} fps", self.receive_fps),
                ),
                (
                    t!("viewer.info_receive_rate").to_string(),
                    format!("{:.2} MB/s", self.receive_rate / 1_000_000.),
                ),
                (
                    t!("viewer.info_received").to_string(),
                    format!("{:.1} MB", stats.received_bytes as f64 / 1_000_000.),
                ),
                (
                    t!("viewer.info_decode").to_string(),
                    if stats.received_frames > 0 {
                        format!("{:.1} ms", stats.decode_us as f64 / 1000.)
                    } else {
                        "—".into()
                    },
                ),
                (
                    t!("viewer.info_update").to_string(),
                    if stats.received_frames > 0 {
                        format!("{:.1} ms", stats.update_us as f64 / 1000.)
                    } else {
                        "—".into()
                    },
                ),
            ]);
        }
        if let Some(input) = self.diagnostics.input {
            rows.extend([
                (
                    t!("viewer.info_input_pending").to_string(),
                    input.pending.to_string(),
                ),
                (
                    t!("viewer.info_input_age").to_string(),
                    format_ms(input.oldest_pending),
                ),
                (
                    t!("viewer.info_input_delay").to_string(),
                    format_ms(input.dispatch_delay),
                ),
                (
                    t!("viewer.info_input_sent").to_string(),
                    input.sent.to_string(),
                ),
                (
                    t!("viewer.info_coalesced").to_string(),
                    input.coalesced.to_string(),
                ),
            ]);
        }
        let max_height =
            (f32::from(window.viewport_size().height - TITLE_BAR_HEIGHT) - 32.).max(100.);
        div()
            .id("viewer-info")
            .debug_selector(|| "viewer-info".into())
            .absolute()
            .top(px(16.))
            .left(px(16.))
            .w(px(280.))
            .max_h(px(max_height))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(gpui::rgba(0x101418D1))
            .border_1()
            .border_color(gpui::white().opacity(0.14))
            .text_color(gpui::white().opacity(0.92))
            // Panel interaction is local. Mouse-up still bubbles so a remote
            // drag ending on the panel releases its held button.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                |_, _, cx| cx.stop_propagation(),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Forward),
                |_, _, cx| cx.stop_propagation(),
            )
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if this.buttons == 0 {
                    cx.stop_propagation();
                }
            }))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_pinch(|_, _, cx| cx.stop_propagation())
            .child({
                let info_bounds = self.info_bounds.clone();
                let hit_target = self.hit_target.clone();
                gpui::canvas(
                    move |bounds, _, _| {
                        info_bounds.set(Some(bounds));
                        let mut target = hit_target.get();
                        target.info_bounds = Some(bounds);
                        hit_target.set(target);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .flex_shrink_0()
                    .child(icon_16("gauge").text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .child(t!("viewer.info_title").to_string()),
                    )
                    .child(
                        div()
                            .id("close-viewer-info")
                            .debug_selector(|| "close-viewer-info".into())
                            .cursor_pointer()
                            .p_1()
                            .rounded(px(4.))
                            .hover(|el| el.bg(gpui::white().opacity(0.12)))
                            .child(icon_16("x").text_color(muted))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_info(window, cx);
                                cx.stop_propagation();
                            })),
                    ),
            )
            .child(
                div()
                    .id("viewer-info-rows")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.info_scroll)
                    .px_3()
                    .pb_3()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(muted)
                            .mb_2()
                            .child(t!("viewer.info_idle_hint").to_string()),
                    )
                    .children(rows.into_iter().map(|(label, value)| {
                        div()
                            .flex()
                            .items_start()
                            .gap_3()
                            .py_1()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_right()
                                    .text_size(px(11.))
                                    .font_family(mono.clone())
                                    .child(value),
                            )
                    }))
                    .when(self.diagnostics.input.is_some(), |el| {
                        el.child(
                            div()
                                .text_size(px(11.))
                                .text_color(muted)
                                .mt_2()
                                .child(t!("viewer.info_input_hint").to_string()),
                        )
                    }),
            )
    }

    pub(super) fn render_network_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let offline = self.recovery.state() == removent_client::recovery::State::Offline;
        div()
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.7))
            .debug_selector(|| "viewer-network-overlay".into())
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .max_w(px(360.))
                    .p_5()
                    .text_color(gpui::white())
                    .child(icon_16(if offline { "wifi-off" } else { "loader-circle" }))
                    .child(
                        t!(if offline {
                            "viewer.network_offline"
                        } else {
                            "viewer.network_reconnecting"
                        })
                        .to_string(),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(gpui::white().opacity(0.7))
                            .child(t!("viewer.network_retry_hint").to_string()),
                    )
                    .child(
                        Button::new("disconnect-offline")
                            .label(t!("viewer.close_window").to_string())
                            .on_click(cx.listener(|this, _, window, _| this.disconnect(window))),
                    ),
            )
    }

    pub(super) fn render_ended_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        div()
            .absolute()
            .inset_0()
            .bg(crate::theme::scrim(cx.theme().is_dark()))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(320.))
                    .p_5()
                    .rounded(px(18.))
                    .bg(colors.popover)
                    .border_1()
                    .border_color(colors.border)
                    .shadow(crate::theme::popup_shadow(cx.theme().is_dark()))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(t!("viewer.ended_title").to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.muted_foreground)
                            .child(match self.recovery.state() {
                                removent_client::recovery::State::Failed(error) => error,
                                _ => t!("viewer.ended_desc").to_string(),
                            }),
                    )
                    .child(
                        Button::new("close-viewer")
                            .label(t!("viewer.close_window").to_string())
                            .primary()
                            .on_click(cx.listener(|_this, _, window, _cx| {
                                window.remove_window();
                            })),
                    ),
            )
            // Entry transition: the whole overlay fades in.
            .with_animation(
                "viewer-ended-fade",
                motion::overlay_fade(),
                |this, delta| this.opacity(delta),
            )
    }
}

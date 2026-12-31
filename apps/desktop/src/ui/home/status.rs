use super::*;
use gpui_component::popover::Popover;

pub(super) struct Notice {
    pub(super) text: String,
    pub(super) tone: StatusTone,
    // Replacing a notice cancels its timer, even when the new text is identical.
    timer: Option<gpui::Task<()>>,
}

impl HomeView {
    pub(super) fn render_sharing_indicator(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let count = self.engine.host_session_count();
        let (label, glyph, color) = if !self.daemon_online {
            (t!("sharing.unavailable"), "wifi-off", colors.warning)
        } else if count > 0 {
            (t!("sharing.active", count = count), "remote", colors.accent)
        } else if !self.host_on {
            (t!("sharing.disabled"), "monitor", colors.muted_foreground)
        } else if self.daemon_perms.is_some_and(|(sr, ax)| !sr || !ax) {
            (
                t!("sharing.permissions_required"),
                "alert-triangle",
                colors.warning,
            )
        } else {
            (t!("sharing.enabled"), "broadcast", colors.success)
        };
        let trigger = Button::new("sharing-indicator")
            .debug_selector(|| "sharing-indicator".into())
            .indicator(color)
            .small()
            .h(px(32.))
            .px(px(10.))
            .rounded_full()
            .accessibility_label(label.to_string())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if count > 0 && self.daemon_online {
                        color
                    } else {
                        colors.foreground
                    })
                    .child(icon(glyph).size(px(16.)).text_color(color))
                    .child(label.to_string())
                    .child(
                        icon("chevron-down")
                            .size(px(12.))
                            .text_color(colors.muted_foreground),
                    ),
            );

        Popover::new("sharing-popover")
            .anchor(gpui::Anchor::TopRight)
            .offset(px(11.))
            .p_0()
            .rounded(px(12.))
            .border_1()
            .border_color(colors.border)
            .w(px(350.))
            .shadow(theme::popup_shadow(cx.theme().is_dark()))
            .trigger(trigger)
            .open(self.sharing_open)
            .on_open_change(cx.listener(|this, open, _, cx| {
                this.sharing_open = *open;
                if *open {
                    this.engine.refresh_host_status();
                }
                cx.notify();
            }))
            .when(self.sharing_open, |el| {
                el.child(
                    self.render_sharing_controls(cx)
                        .debug_selector(|| "sharing-panel".into()),
                )
            })
    }

    pub(super) fn set_status(&mut self, text: impl Into<String>, tone: StatusTone) {
        self.status = Some(Notice {
            text: text.into(),
            tone,
            timer: None,
        });
    }

    pub(super) fn finish_host_transition(&mut self) {
        if matches!(
            self.status.as_ref().map(|n| n.tone),
            Some(StatusTone::HostTransition)
        ) {
            self.status = None;
        }
    }

    pub(super) fn render_notices(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let mut status = self.status.as_mut();
        #[cfg(target_os = "macos")]
        if self.settings_open && self.settings_section == 0 {
            // The startup form already displays this error next to the control.
            status = status.filter(|n| self.startup_error.as_ref() != Some(&n.text));
        }
        if status.is_none() && self.save_warning.is_none() {
            return None;
        }
        if let Some(n) = status.as_mut()
            && matches!(
                n.tone,
                StatusTone::Ok | StatusTone::Info | StatusTone::HostTransition
            )
            && n.timer.is_none()
        {
            n.timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = this.update(cx, |this, cx| {
                    this.status = None;
                    cx.notify();
                });
            }));
        }
        let colors = cx.theme().colors;
        let notice = |id: &'static str, text: &str, tone: StatusTone, close: fn(&mut Self)| {
            let (glyph, color) = match tone {
                StatusTone::Err => ("alert-triangle", colors.danger),
                StatusTone::Warn => ("alert-triangle", colors.warning),
                StatusTone::Ok => ("check", colors.success),
                StatusTone::Info | StatusTone::HostTransition => ("info", colors.accent),
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .occlude()
                .flex()
                .items_center()
                .gap_2()
                .max_w(px(500.))
                .min_w_0()
                .pl_3()
                .pr_2()
                .py_2()
                .rounded(px(10.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .shadow(theme::popup_shadow(cx.theme().is_dark()))
                .child(icon_16(glyph).text_color(color))
                .child(
                    div()
                        .id("notice-text")
                        .min_w_0()
                        .max_h(px(108.))
                        .overflow_y_scroll()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .child(text.to_string()),
                )
                .child(
                    Button::new("dismiss")
                        .debug_selector(move || format!("dismiss-{id}"))
                        .ghost()
                        .small()
                        .size(px(22.))
                        .icon(icon("x").size(px(14.)))
                        .accessibility_label(t!("action.close").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            close(this);
                            cx.notify();
                        })),
                )
        };
        Some(
            div()
                .absolute()
                .left_4()
                .right_4()
                .bottom_4()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .when_some(self.save_warning.as_deref(), |el, warning| {
                    el.child(notice("save-warning", warning, StatusTone::Warn, |this| {
                        this.save_warning = None
                    }))
                })
                .when_some(status, |el, n| {
                    el.child(notice("status-notice", &n.text, n.tone, |this| {
                        this.status = None
                    }))
                }),
        )
    }
}

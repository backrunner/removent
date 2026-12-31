use super::*;

impl HomeView {
    pub(super) fn render_power_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.daemon_power.as_ref().map_or(
            self.engine.settings().prevent_idle_sleep,
            |(enabled, _, _)| *enabled,
        );
        let active = self
            .daemon_power
            .as_ref()
            .is_some_and(|(on, active, _)| *on && *active);
        let failed = self
            .daemon_power
            .as_ref()
            .is_some_and(|(_, _, error)| error.is_some());
        let switch = Switch::new("prevent-idle-sleep")
            .accessibility_label(t!("settings.prevent_idle_sleep").to_string())
            .tooltip(t!("settings.prevent_idle_sleep_hint").to_string())
            .checked(enabled)
            .on_click(cx.listener(|this, checked, _, cx| {
                if this.persist_settings(|s| s.prevent_idle_sleep = *checked) {
                    this.daemon_power = None;
                    this.engine.refresh_host_status();
                }
                cx.notify();
            }));
        #[cfg(test)]
        let switch = div()
            .debug_selector(|| "prevent-idle-sleep-toggle".into())
            .child(switch);
        form_group(cx).child(
            settings_row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(setting_title(t!("settings.prevent_idle_sleep").to_string()))
                        .when(enabled && (!active || failed), |el| {
                            el.child(
                                setting_note(
                                    t!(if failed {
                                        "settings.power_failed"
                                    } else {
                                        "settings.power_pending"
                                    })
                                    .to_string(),
                                    cx,
                                )
                                .when(failed, |note| note.text_color(cx.theme().danger)),
                            )
                        }),
                )
                .child(switch),
        )
    }
}

use super::*;

impl HomeView {
    pub fn new(engine: Engine, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let events = engine.events_rx.lock().unwrap().take();
        let settings = engine.settings();
        let device_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("home.name_placeholder").to_string())
        });
        device_name_input.update(cx, |s, cx| {
            s.set_value(settings.device_name.clone(), window, cx);
        });
        let vnc_password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(t!("settings.vnc_password_placeholder").to_string())
        });
        vnc_password_input.update(cx, |s, cx| {
            s.set_value(settings.vnc_password.clone(), window, cx);
        });
        let auth_password_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(t!("auth.password_placeholder").to_string())
        });
        auth_password_input.update(cx, |s, cx| {
            s.set_value(settings.authentication.password.clone(), window, cx)
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        // std::mpsc → async bridge: only wakes the UI when an engine event arrives.
        // Previously this was per-frame polling + full re-render, which kept consuming frames
        // during resize/idle — both laggy and power-hungry.
        let (tx_async, mut rx_async) = futures::channel::mpsc::unbounded::<UiEvent>();
        let bridge_alive = Arc::new(AtomicBool::new(true));
        if let Some(rx) = events {
            let alive = bridge_alive.clone();
            std::thread::Builder::new()
                .name("ui-event-bridge".into())
                .spawn(move || {
                    // recv_timeout instead of recv: when the home window closes while the
                    // engine is still alive (a viewer session is running), a blocking recv
                    // would park this thread forever. The timeout lets it notice the
                    // liveness flag being cleared on HomeView drop and exit.
                    loop {
                        match rx.recv_timeout(Duration::from_secs(1)) {
                            Ok(ev) => {
                                if tx_async.unbounded_send(ev).is_err() {
                                    break;
                                }
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                if !alive.load(Ordering::Relaxed) {
                                    break;
                                }
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                })
                .expect("spawn ui-event bridge");
        }
        // spawn_in + update_in: obtain the Window handle and refresh the window explicitly
        // after handling an event (child-entity notify does not bubble up to the window root
        // Root automatically; window.refresh() is required).
        cx.spawn_in(window, async move |this: gpui::WeakEntity<HomeView>, cx| {
            use futures::StreamExt;
            while let Some(ev) = rx_async.next().await {
                let r = this.update_in(&mut *cx, |this, window, cx| {
                    this.handle_event(ev, window, cx);
                    window.refresh();
                });
                if let Err(e) = r {
                    tracing::debug!(%e, "home window closed before event update");
                    break;
                }
            }
        })
        .detach();

        // Ask the hosting process for fresh grants after returning from System Settings.
        let sub_activation = cx.observe_window_activation(window, |this, window, cx| {
            #[cfg(target_os = "macos")]
            {
                this.inactive_since = (!window.is_window_active()).then(std::time::Instant::now);
            }
            if window.is_window_active() {
                this.engine.refresh_host_status();
                #[cfg(target_os = "macos")]
                this.engine.refresh_startup_settings();
                cx.notify();
            }
        });
        // Follow system appearance: when the theme setting is System, switch with the OS
        // light/dark mode.
        let sub_appearance = cx.observe_window_appearance(window, |this, window, cx| {
            if this.engine.settings().theme == ThemePref::System {
                apply_theme_pref(ThemePref::System, window, cx);
            }
            cx.notify();
        });

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("home.search_placeholder").to_string())
        });
        let pin_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("home.pin_placeholder").to_string())
        });
        let auth_username_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("auth.system_username").to_string())
        });
        let username_sub = cx.subscribe_in(
            &auth_username_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    window.focus(&this.pin_input.focus_handle(cx), cx);
                }
                cx.notify();
            },
        );
        let search_sub = cx.subscribe(&search_input, |_, _, _: &InputEvent, cx| cx.notify());
        let pin_sub = cx.subscribe_in(
            &pin_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. }
                    if matches!(this.pin_dialog, Some(PinDialog::Entry(_)))
                        && this.admission.is_none() =>
                {
                    this.submit_pin(window, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );

        let mut subscriptions = vec![
            sub_activation,
            sub_appearance,
            search_sub,
            pin_sub,
            username_sub,
        ];
        for (input, is_name) in [(&device_name_input, true), (&vnc_password_input, false)] {
            subscriptions.push(
                cx.subscribe(input, move |this, _, ev: &InputEvent, cx| match ev {
                    InputEvent::PressEnter { .. }
                        if this.settings_open
                            && this.connection_dialog.is_none()
                            && this.pin_dialog.is_none()
                            && this.admission.is_none() =>
                    {
                        if is_name {
                            this.save_device_name(cx);
                        } else {
                            this.save_vnc(cx);
                        }
                    }
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }),
            );
        }

        subscriptions.push(cx.subscribe_in(
            &auth_password_input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. }
                    if this.settings_open
                        && this.settings_section == 2
                        && (this.auth_password_pending
                            || this.engine.settings().authentication.mode
                                == removent_core::AuthenticationMode::Password)
                        && this.connection_dialog.is_none()
                        && this.pin_dialog.is_none()
                        && this.admission.is_none() =>
                {
                    this.save_authentication(removent_core::AuthenticationMode::Password, cx);
                }
                InputEvent::Change => {
                    if matches!(
                        this.auth_password_error,
                        Some(AuthenticationFormError::InvalidPassword)
                    ) && removent_core::AuthenticationMode::Password
                        .valid_input(&this.auth_password_input.read(cx).value())
                    {
                        this.auth_password_error = None;
                    }
                    cx.notify();
                }
                _ => {}
            },
        ));

        Self {
            my_fp_short: engine.fingerprint_short(),
            trusted: engine.trusted_short_fps(),
            update_status: engine.update_status(),
            // CloudSync status will be populated by the first UiEvent::CloudSync from the
            // async task; attempting to read it synchronously here races with startup.
            cloud_sync_status: serde_json::json!({"enabled": false}),
            saved: engine.saved_connections(),
            engine,
            _subscriptions: subscriptions,
            devices: BTreeMap::new(),
            selected: None,
            status: None,
            sharing_open: false,
            save_warning: None,
            host_on: false,
            daemon_online: false,
            daemon_perms: None,
            daemon_power: None,
            #[cfg(target_os = "macos")]
            startup_error: None,
            #[cfg(target_os = "macos")]
            startup_details_open: false,
            #[cfg(target_os = "macos")]
            inactive_since: (!window.is_window_active()).then(std::time::Instant::now),
            connecting: None,
            connection_stage: ConnectionStage::Resolving,
            cancelled_generation: None,
            admission: None,
            pin_dialog: None,
            pin_input,
            auth_username_input,
            auth_mode: Default::default(),
            remember_auth: false,
            auth_password_input,
            otp_qr: None,
            otp_secret_visible: false,
            otp_setup_error: false,
            auth_password_pending: false,
            auth_password_error: None,
            search_input,
            connection_dialog: None,
            connection_subscription: None,
            connection_save_task: None,
            sidebar_hidden: false,
            settings_open: false,
            settings_section: 0,
            dialog_seq: 0,
            device_name_input,
            vnc_password_input,
            focus,
            bridge_alive,
        }
    }
}

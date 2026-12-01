use super::*;

impl Render for ViewerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_hit_target(window);
        let toolbar_visible = !self.ended
            && self
                .toolbar_until
                .is_some_and(|until| Instant::now() < until);

        let canvas_bounds = self.canvas_bounds.clone();
        let hit_target = self.hit_target.clone();
        let colors = cx.theme().colors;
        // Text/icons on the fixed dark surface (0x05070A background) do not use theme
        // tokens — muted_foreground lacks contrast on a dark base in the light theme;
        // a fixed light color is used uniformly.
        let on_dark = gpui::white().opacity(0.65);
        div()
            .key_context("Viewer")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ViewerEscape, window, _cx| {
                if window.is_fullscreen() {
                    window.toggle_fullscreen();
                } else {
                    this.disconnect(window);
                }
            }))
            .on_action(
                cx.listener(|_this, _: &ViewerToggleFullscreen, window, cx| {
                    window.toggle_fullscreen();
                    cx.notify();
                }),
            )
            .on_action(cx.listener(|this, _: &ViewerToggleInfo, window, cx| {
                this.toggle_info(window, cx);
            }))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                let y = f32::from(ev.position.y);
                let now = Instant::now();
                let toolbar_visible = this.toolbar_until.is_some_and(|until| now < until);
                let show = y < TOOLBAR_SHOW_EDGE
                    || (y < TOOLBAR_HOVER_AREA && this.toolbar_until.is_some());
                if show {
                    if !toolbar_visible {
                        this.toolbar_seq += 1;
                    }
                    this.toolbar_until = Some(now + TOOLBAR_HIDE_AFTER);
                    // Arm the hide timer on the hidden → visible transition only;
                    // later refreshes are picked up when the timer re-arms itself.
                    if !toolbar_visible {
                        this.arm_toolbar_hide_timer(cx);
                    }
                    cx.notify();
                }
                // Pointer over the visible toolbar: swallow the move so the remote
                // cursor does not jump to the top of the picture (down/up keep the
                // existing toolbar click interception and release clamping).
                if toolbar_visible && y < TOOLBAR_HOVER_AREA && this.buttons == 0 {
                    return;
                }
                // Drag kinds are derived host-side from the buttons bitmask.
                this.forward_mouse(ev.position, MouseKind::Moved, window);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    // Clicking elsewhere on the picture collapses the toolbar immediately
                    // while it is visible.
                    let on_picture = f32::from(ev.position.y) >= TOOLBAR_HOVER_AREA
                        || this.toolbar_until.is_none();
                    if !on_picture {
                        return;
                    }
                    if this.frame_px(ev.position, window, false).is_none() {
                        return;
                    }
                    if this.toolbar_until.is_some() {
                        this.toolbar_until = None;
                        cx.notify();
                    }
                    this.buttons |= 0x1;
                    this.forward_mouse(ev.position, MouseKind::LeftDown, window);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, _cx| {
                    if this.frame_px(ev.position, window, false).is_none() {
                        return;
                    }
                    this.buttons |= 0x2;
                    this.forward_mouse(ev.position, MouseKind::RightDown, window);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, _cx| {
                    if this.frame_px(ev.position, window, false).is_none() {
                        return;
                    }
                    this.buttons |= 0x4;
                    this.forward_mouse(ev.position, MouseKind::MiddleDown, window);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseUpEvent, window, _cx| {
                    if this.buttons & 0x1 == 0 {
                        return;
                    }
                    this.buttons &= !0x1;
                    this.forward_mouse(ev.position, MouseKind::LeftUp, window);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseUpEvent, window, _cx| {
                    if this.buttons & 0x2 == 0 {
                        return;
                    }
                    this.buttons &= !0x2;
                    this.forward_mouse(ev.position, MouseKind::RightUp, window);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, ev: &gpui::MouseUpEvent, window, _cx| {
                    if this.buttons & 0x4 == 0 {
                        return;
                    }
                    this.buttons &= !0x4;
                    this.forward_mouse(ev.position, MouseKind::MiddleUp, window);
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, _cx| {
                    this.forward_navigation(gpui::NavigationDirection::Back, ev.position, window);
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, _cx| {
                    this.forward_navigation(
                        gpui::NavigationDirection::Forward,
                        ev.position,
                        window,
                    );
                }),
            )
            .on_pinch(cx.listener(|this, ev: &gpui::PinchEvent, window, cx| {
                let had_toolbar = this.toolbar_until.is_some();
                this.forward_pinch(ev, window);
                if had_toolbar && this.toolbar_until.is_none() {
                    cx.notify();
                }
            }))
            .on_scroll_wheel(
                cx.listener(|this, ev: &gpui::ScrollWheelEvent, window, _cx| {
                    // Only scroll when the pointer is over the remote picture; the wire
                    // event carries no position (the host scrolls at its own cursor,
                    // which tracks our forwarded mouse moves).
                    let ending =
                        matches!(ev.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled);
                    if !this.pointer_in_remote_picture(ev.position) {
                        if ending && std::mem::take(&mut this.scrolling) {
                            this.engine.send_input_scroll(0, 0., 0., ScrollPhase::Ended);
                        }
                        return;
                    }
                    // The protocol carries millimetres; convert logical px at 96 dpi
                    // (line deltas via a 16px line height approximation).
                    const MM_PER_PX: f32 = 25.4 / 96.;
                    let delta = ev.delta.pixel_delta(px(16.));
                    // Negate: gpui's delta is positive when scrolling up, while the host
                    // side negates again for CGEvent — keeping the remote direction
                    // identical to the local gesture.
                    let dx_mm = -f32::from(delta.x) * MM_PER_PX;
                    let dy_mm = -f32::from(delta.y) * MM_PER_PX;
                    let zero_delta = dx_mm == 0. && dy_mm == 0.;
                    let phase = match ev.touch_phase {
                        TouchPhase::Started => {
                            this.scrolling = true;
                            ScrollPhase::Began
                        }
                        TouchPhase::Moved => {
                            if zero_delta {
                                return;
                            }
                            if !this.scrolling {
                                this.scrolling = true;
                                ScrollPhase::Began
                            } else {
                                ScrollPhase::Changed
                            }
                        }
                        TouchPhase::Ended | TouchPhase::Cancelled => {
                            if !std::mem::take(&mut this.scrolling) && zero_delta {
                                return;
                            }
                            ScrollPhase::Ended
                        }
                    };
                    this.forward_mouse(ev.position, MouseKind::Moved, window);
                    this.engine.send_input_scroll(0, dx_mm, dy_mm, phase);
                }),
            )
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _w, _cx| {
                this.forward_key(&ev.keystroke, KeyKind::Down);
            }))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _w, _cx| {
                this.forward_key(&ev.keystroke, KeyKind::Up);
            }))
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, _w, _cx| {
                this.forward_modifiers(ev);
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(gpui::rgb(0x05070A))
            .text_color(colors.foreground)
            .child(
                TitleBar::new()
                    .bg(gpui::rgb(0x05070A))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.))
                            .text_color(on_dark)
                            .child(self.peer_name.clone())
                            .when(self.observing, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(7.))
                                        .py(px(2.))
                                        .rounded_full()
                                        .text_size(px(11.))
                                        .bg(gpui::white().opacity(0.12))
                                        .child(t!("viewer.observing").to_string()),
                                )
                            }),
                    )
                    .child(div()),
            )
            .child(
                div()
                    .debug_selector(|| "viewer-canvas".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(match (self.surface.clone(), self.current.clone()) {
                        #[cfg(target_os = "macos")]
                        (Some(surface), _) => {
                            let telemetry = self.presentation.clone();
                            let pts = self.surface_pts;
                            let presented = gpui::SurfacePresented(Arc::new(move |at| {
                                telemetry.presented(pts, at)
                            }));
                            let hit_target = hit_target.clone();
                            gpui::canvas(
                                move |bounds, _, _| {
                                    canvas_bounds.set(Some(bounds));
                                    let mut target = hit_target.get();
                                    target.canvas_bounds = Some(bounds);
                                    hit_target.set(target);
                                },
                                move |bounds, _, window, _| {
                                    let picture = ObjectFit::Contain.get_bounds(
                                        bounds,
                                        size(
                                            surface.get_width().into(),
                                            surface.get_height().into(),
                                        ),
                                    );
                                    window.paint_surface_with_callback(
                                        picture,
                                        surface,
                                        Some(presented),
                                    );
                                },
                            )
                            .absolute()
                            .size_full()
                            .into_any_element()
                        }
                        (_, Some(image)) => gpui::canvas(
                            move |bounds, _, _| {
                                canvas_bounds.set(Some(bounds));
                                let mut target = hit_target.get();
                                target.canvas_bounds = Some(bounds);
                                hit_target.set(target);
                            },
                            move |bounds, _, window, _| {
                                // Img's intrinsic aspect ratio can expand its percentage
                                // height under flex layout. Paint in the exact bounds used
                                // by input instead, independent of image layout sizing.
                                let picture = ObjectFit::Contain.get_bounds(bounds, image.size(0));
                                if let Err(error) = window.paint_image(
                                    bounds,
                                    picture,
                                    Default::default(),
                                    image,
                                    0,
                                    false,
                                ) {
                                    tracing::warn!(%error, "could not paint remote frame");
                                }
                            },
                        )
                        .absolute()
                        .size_full()
                        .into_any_element(),
                        (_, None) => div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .child(icon("loader-circle").text_color(on_dark))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(on_dark)
                                            .child(t!("viewer.waiting_stream").to_string()),
                                    ),
                            )
                            .into_any_element(),
                    })
                    .when(toolbar_visible, |el| el.child(self.render_toolbar(cx)))
                    .when(self.info_visible && !self.ended, |el| {
                        el.child(self.render_info(window, cx))
                    })
                    .when(self.ended, |el| el.child(self.render_ended_overlay(cx)))
                    .when(
                        matches!(
                            self.recovery.state(),
                            removent_client::recovery::State::Offline
                                | removent_client::recovery::State::Reconnecting {
                                    after_offline: true
                                }
                        ),
                        |el| el.child(self.render_network_overlay(cx)),
                    ),
            )
    }
}

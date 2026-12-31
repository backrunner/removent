//! Application button styles. Keep GPUI's keyboard/focus/tooltip behavior while
//! supplying complete normal, hover, pressed, selected, and disabled palettes.
use gpui::{
    AnyElement, App, ClickEvent, ElementId, Interactivity, IntoElement, JustifyContent, RenderOnce,
    SharedString, StyleRefinement, Window, div, prelude::*, relative,
};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, Size,
    button::{Button as NativeButton, ButtonCustomVariant, ButtonVariants},
    menu::DropdownMenu,
};

#[derive(Clone, Copy, Default)]
enum Tone {
    #[default]
    Secondary,
    Primary,
    Ghost,
    Surface,
    Indicator(gpui::Hsla),
    Sidebar(bool),
    Segment(bool),
    Destructive,
}

#[derive(IntoElement)]
pub struct Button {
    inner: NativeButton,
    tone: Tone,
    label: Option<SharedString>,
    icon: Option<Icon>,
    children: Vec<AnyElement>,
    disabled: bool,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            inner: NativeButton::new(id),
            tone: Tone::Secondary,
            label: None,
            icon: None,
            children: Vec::new(),
            disabled: false,
        }
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        self.inner = self.inner.accessibility_label(label.clone());
        self.label = Some(label);
        self
    }
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.inner = self.inner.accessibility_label(label);
        self
    }
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.inner = self.inner.tooltip(text);
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.inner = self.inner.on_click(f);
        self
    }
    pub fn primary(mut self) -> Self {
        self.tone = Tone::Primary;
        self
    }
    pub fn outline(mut self) -> Self {
        self.tone = Tone::Secondary;
        self
    }
    pub fn ghost(mut self) -> Self {
        self.tone = Tone::Ghost;
        self
    }
    pub fn surface(mut self) -> Self {
        self.tone = Tone::Surface;
        self
    }
    pub fn indicator(mut self, color: gpui::Hsla) -> Self {
        self.tone = Tone::Indicator(color);
        self
    }
    pub fn sidebar(mut self, selected: bool) -> Self {
        self.tone = Tone::Sidebar(selected);
        self.inner = self.inner.toggled(selected);
        self
    }
    pub fn segment(mut self, selected: bool) -> Self {
        self.tone = Tone::Segment(selected);
        self.inner = self.inner.toggled(selected);
        self
    }
    pub fn destructive(mut self) -> Self {
        self.tone = Tone::Destructive;
        self
    }
    pub fn compact(mut self) -> Self {
        self.inner = self.inner.compact();
        self
    }
}
impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}
impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}
impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.inner = self.inner.selected(selected);
        self
    }
    fn is_selected(&self) -> bool {
        self.inner.is_selected()
    }
}
impl DropdownMenu for Button {}
impl Sizable for Button {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.inner = self.inner.with_size(size);
        self
    }
}
impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.inner = self.inner.disabled(disabled);
        self
    }
}
impl ParentElement for Button {
    fn extend(&mut self, children: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(children);
    }
}
impl RenderOnce for Button {
    fn render(mut self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let align_start = self.inner.style().justify_content == Some(JustifyContent::Start);
        let t = cx.theme();
        let clear = t.transparent;
        let (normal, hover, pressed, foreground, border, raised) = match self.tone {
            Tone::Primary => (
                t.primary,
                t.primary_hover,
                t.primary_active,
                t.primary_foreground,
                clear,
                true,
            ),
            Tone::Secondary => (
                t.secondary,
                t.secondary_hover,
                t.secondary_active,
                t.foreground,
                t.border,
                false,
            ),
            Tone::Surface => (
                t.group_box,
                t.list_hover,
                t.secondary_active,
                t.foreground,
                t.border,
                false,
            ),
            Tone::Ghost | Tone::Segment(false) => (
                clear,
                t.list_hover,
                t.secondary_active,
                t.muted_foreground,
                clear,
                false,
            ),
            Tone::Indicator(color) => (
                t.group_box,
                t.group_box.blend(color.opacity(0.07)),
                t.group_box.blend(color.opacity(0.13)),
                color,
                t.border,
                false,
            ),
            Tone::Sidebar(true) => (
                t.sidebar_accent,
                t.sidebar.blend(t.sidebar_accent).blend(t.list_hover),
                t.sidebar.blend(t.sidebar_accent).blend(t.list_active),
                t.sidebar_accent_foreground,
                clear,
                false,
            ),
            Tone::Sidebar(false) => (
                clear,
                t.list_hover,
                t.list_active,
                t.sidebar_foreground,
                clear,
                false,
            ),
            Tone::Segment(true) => (
                t.tab_active,
                t.tab_active,
                t.tab_active.blend(t.list_active),
                t.foreground,
                clear,
                true,
            ),
            Tone::Destructive => (
                clear,
                t.danger.opacity(0.16),
                t.danger.opacity(0.26),
                t.danger,
                clear,
                false,
            ),
        };
        let (foreground, hover_fg) = if self.disabled {
            (t.muted_foreground, t.muted_foreground)
        } else {
            let hover_fg = match self.tone {
                Tone::Ghost | Tone::Segment(false) => t.foreground,
                Tone::Primary => t.primary_foreground,
                _ => foreground,
            };
            (foreground, hover_fg)
        };
        let style = ButtonCustomVariant::new(cx)
            .color(normal)
            .hover(hover)
            .active(pressed)
            .foreground(foreground)
            .shadow(raised);
        let mut content = Vec::new();
        if let Some(icon) = self.icon {
            content.push(
                div()
                    .flex_none()
                    .child(icon.text_color(foreground))
                    .when(!self.disabled, |d| d.hover(|s| s.text_color(hover_fg)))
                    .into_any_element(),
            );
        }
        if let Some(label) = self.label {
            content.push(
                div()
                    .flex_none()
                    .line_height(relative(1.))
                    .text_color(foreground)
                    .when(!self.disabled, |d| d.hover(|s| s.text_color(hover_fg)))
                    .child(label)
                    .into_any_element(),
            );
        }
        if !self.children.is_empty() {
            content.push(
                div()
                    .min_w_0()
                    .when(align_start, |d| d.flex_1())
                    .text_color(foreground)
                    .when(!self.disabled, |d| d.hover(|s| s.text_color(hover_fg)))
                    .children(self.children)
                    .into_any_element(),
            );
        }
        self.inner
            .custom(style)
            // The new component defaults custom normal backgrounds to 20%
            // opacity. Preserve the app's solid semantic button palette.
            .bg(if self.disabled {
                normal.opacity(0.15)
            } else {
                normal
            })
            .border_1()
            .border_color(border)
            .when(!self.disabled, |b| b.cursor_pointer())
            .when(self.disabled, |b| b.cursor_default())
            // Explicit child colors also avoid gpui-component's hard-coded
            // red hover label. Only the interaction surface changes color.
            .map(|b| {
                if align_start {
                    // NativeButton centers its full-width inner content row.
                    // Fill that row so the caller's left alignment reaches the
                    // icon and label, not just the outer interaction surface.
                    b.child(
                        div()
                            .flex()
                            .items_center()
                            .w_full()
                            .gap_2()
                            .children(content),
                    )
                } else {
                    b.children(content)
                }
            })
    }
}

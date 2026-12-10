// SPDX-License-Identifier: GPL-3.0-only

mod layout;

use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, FontWeight, Global, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, rgb, size,
    transparent_black,
};
#[cfg(target_os = "windows")]
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::agent::{
    PlatformKind,
    runtime::{AgentCommand, AgentRuntime, AgentSnapshot},
    settings::{HandoffModifier, PicturePosition},
};

const INK: u32 = 0xf4f1f2;
const MUTED: u32 = 0xbbb5bb;
const BORDER: u32 = 0x464348;
const SURFACE: u32 = 0x343237;
const CANVAS: u32 = 0x242327;
const ACCENT: u32 = 0xff8878;
const READY: u32 = 0x87d59d;
const WARNING: u32 = 0xf4be84;

struct RuntimeGlobal {
    runtime: AgentRuntime,
    #[cfg(target_os = "windows")]
    tray: Option<TrayShell>,
    opening_main: bool,
    opening_preview: bool,
}

impl Global for RuntimeGlobal {}

#[cfg(target_os = "windows")]
mod tray {
    use super::*;
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum TrayState {
        Ready,
        Paused,
        Attention,
    }

    pub(super) struct TrayShell {
        icon: TrayIcon,
        status: MenuItem,
        switch: MenuItem,
        pause: MenuItem,
        last_state: TrayState,
        last_tooltip: String,
    }

    impl TrayShell {
        pub(super) fn new() -> std::result::Result<Self, String> {
            let menu = Menu::new();
            let status = MenuItem::with_id("status", "Starting monitor-kvm…", false, None);
            let switch = MenuItem::with_id("switch", "Switch to other computer", false, None);
            let pause = MenuItem::with_id("pause", "Pause edge switching", true, None);
            let open = MenuItem::with_id("open", "Open monitor-kvm", true, None);
            let separator = PredefinedMenuItem::separator();
            let quit = MenuItem::with_id("quit", "Quit monitor-kvm", true, None);
            menu.append_items(&[&status, &switch, &pause, &open, &separator, &quit])
                .map_err(|error| format!("build tray menu: {error}"))?;
            let icon = TrayIconBuilder::new()
                .with_id("monitor-kvm")
                .with_menu(Box::new(menu))
                .with_tooltip("monitor-kvm is starting")
                .with_icon(tray_icon_image(TrayState::Attention)?)
                .build()
                .map_err(|error| format!("create tray icon: {error}"))?;
            Ok(Self {
                icon,
                status,
                switch,
                pause,
                last_state: TrayState::Attention,
                last_tooltip: "monitor-kvm is starting".into(),
            })
        }

        pub(super) fn update(&mut self, snapshot: &AgentSnapshot) {
            let state = if snapshot.attention.is_some() {
                TrayState::Attention
            } else if snapshot.edge_paused {
                TrayState::Paused
            } else {
                TrayState::Ready
            };
            let status = snapshot.status_title();
            self.status.set_text(&status);
            self.switch.set_enabled(snapshot.can_switch);
            self.pause.set_text(if snapshot.edge_paused {
                "Resume edge switching"
            } else {
                "Pause edge switching"
            });
            if state != self.last_state {
                if let Ok(icon) = tray_icon_image(state) {
                    let _ = self.icon.set_icon(Some(icon));
                }
                self.last_state = state;
            }
            if status != self.last_tooltip {
                let _ = self.icon.set_tooltip(Some(&status));
                self.last_tooltip = status;
            }
        }
    }

    fn tray_icon_image(state: TrayState) -> std::result::Result<Icon, String> {
        const SIZE: usize = 32;
        let mut rgba = vec![0_u8; SIZE * SIZE * 4];
        let color = match state {
            TrayState::Ready => [49, 94, 251],
            TrayState::Paused => [102, 112, 133],
            TrayState::Attention => [190, 111, 0],
        };
        for y in 2..30 {
            for x in 2..30 {
                let dx = x as i32 - 16;
                let dy = y as i32 - 16;
                if dx * dx + dy * dy <= 14 * 14 {
                    set_pixel(&mut rgba, x, y, [color[0], color[1], color[2], 255]);
                }
            }
        }
        match state {
            TrayState::Ready => {
                for y in 8..24 {
                    set_pixel(&mut rgba, 15, y, [255; 4]);
                    set_pixel(&mut rgba, 16, y, [255; 4]);
                }
                for offset in 0..5 {
                    set_pixel(&mut rgba, 11 + offset, 11 - offset, [255; 4]);
                    set_pixel(&mut rgba, 20 - offset, 11 - offset, [255; 4]);
                    set_pixel(&mut rgba, 11 + offset, 20 + offset, [255; 4]);
                    set_pixel(&mut rgba, 20 - offset, 20 + offset, [255; 4]);
                }
            }
            TrayState::Paused => {
                for y in 9..23 {
                    for x in 10..14 {
                        set_pixel(&mut rgba, x, y, [255; 4]);
                    }
                    for x in 18..22 {
                        set_pixel(&mut rgba, x, y, [255; 4]);
                    }
                }
            }
            TrayState::Attention => {
                for y in 8..20 {
                    for x in 14..18 {
                        set_pixel(&mut rgba, x, y, [255; 4]);
                    }
                }
                for y in 23..27 {
                    for x in 14..18 {
                        set_pixel(&mut rgba, x, y, [255; 4]);
                    }
                }
            }
        }
        Icon::from_rgba(rgba, SIZE as u32, SIZE as u32)
            .map_err(|error| format!("build tray icon pixels: {error}"))
    }

    fn set_pixel(rgba: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
        let offset = (y * 32 + x) * 4;
        rgba[offset..offset + 4].copy_from_slice(&color);
    }
}
#[cfg(target_os = "windows")]
use tray::TrayShell;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Handoff,
    Pairing,
    General,
}

#[derive(Clone)]
struct DragPeer(String);

impl Render for DragPeer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .bg(rgb(0x754842))
            .px_3()
            .py_2()
            .text_color(rgb(INK))
            .child(self.0.clone())
    }
}

struct AppView {
    modifier_picker: bool,
    last_modifier: HandoffModifier,
    screen_names: std::collections::HashMap<String, String>,
    page: Page,
    logo: std::sync::Arc<gpui::Image>,
    wallpaper: std::sync::Arc<gpui::Image>,
    digits: String,
    pin_focus: gpui::FocusHandle,
}

struct PreviewView;

impl Render for PreviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = cx
            .global::<RuntimeGlobal>()
            .runtime
            .snapshot()
            .overlay_preview;
        let Some(preview) = preview else {
            return div().size_full();
        };
        let width = preview.display_bounds.width.max(1.0);
        let height = preview.display_bounds.height.max(1.0);
        let t = preview.edge_fraction.clamp(0.0, 1.0);
        let (x, y) = match preview.position {
            PicturePosition::Left => (width - 18.0, t * height),
            PicturePosition::Right => (0.0, t * height),
            PicturePosition::Top => (t * width, height - 18.0),
            PicturePosition::Bottom => (t * width, 0.0),
        };
        div().relative().size_full().bg(transparent_black()).child(
            div()
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .size_4()
                .rounded_full()
                .bg(rgb(ACCENT)),
        )
    }
}

impl AppView {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            digits: String::new(),
            pin_focus: cx.focus_handle(),
            page: Page::Handoff,
            modifier_picker: false,
            last_modifier: HandoffModifier::Control,
            screen_names: screen_names(),
            logo: gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../assets/brand.png").to_vec(),
            )
            .into(),
            wallpaper: gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../assets/handoff.png").to_vec(),
            )
            .into(),
        }
    }

    fn command(&mut self, command: AgentCommand, cx: &mut Context<Self>) {
        if let Err(error) = cx.global::<RuntimeGlobal>().runtime.send(command) {
            eprintln!("monitor-kvm GUI command failed: {error}");
        }
        cx.notify();
    }

    fn layout(
        &self,
        snapshot: &AgentSnapshot,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use PicturePosition::{Bottom, Left, Right, Top};
        let mut canvas = div()
            .relative()
            .h(px(height))
            .flex_none()
            .rounded_lg()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(0x29282d));
        let position = snapshot.local.position.unwrap_or(Left);
        let Some(layout) = layout::arrange(
            &snapshot.display_choices,
            snapshot.display_id.as_deref(),
            position,
            width,
            height,
        ) else {
            return canvas.child("Waiting for local displays");
        };
        let rect = |b: &crate::agent::identity::LogicalBounds| {
            div()
                .absolute()
                .left(px(b.x as f32))
                .top(px(b.y as f32))
                .w(px(b.width as f32))
                .h(px(b.height as f32))
        };
        for (index, (id, bounds)) in layout.screens.into_iter().enumerate() {
            let chosen = snapshot.display_id.as_ref() == Some(id);
            let mut tile = rect(&bounds)
                .rounded_md()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .child(
                            div()
                                .max_w_full()
                                .px_1()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.screen_label(id)),
                        )
                        .when(chosen, |d| {
                            d.child(
                                div()
                                    .max_w_full()
                                    .px_1()
                                    .truncate()
                                    .text_color(rgb(MUTED))
                                    .child(snapshot.local.name.clone()),
                            )
                        }),
                );
            for (n, side) in [Left, Right, Top, Bottom].into_iter().enumerate() {
                let id = id.clone();
                let edge = div()
                    .id(("snap", index * 4 + n))
                    .absolute()
                    .when(side == Left, |d| {
                        d.left_0().top_0().h_full().w(gpui::relative(0.25))
                    })
                    .when(side == Right, |d| {
                        d.right_0().top_0().h_full().w(gpui::relative(0.25))
                    })
                    .when(side == Top, |d| {
                        d.top_0()
                            .left(gpui::relative(0.25))
                            .w(gpui::relative(0.5))
                            .h(gpui::relative(0.5))
                    })
                    .when(side == Bottom, |d| {
                        d.bottom_0()
                            .left(gpui::relative(0.25))
                            .w(gpui::relative(0.5))
                            .h(gpui::relative(0.5))
                    })
                    .drag_over::<DragPeer>(|d, _, _, _| d.bg(gpui::rgba(0xff887899)))
                    .on_drop(cx.listener(move |this, _: &DragPeer, _, cx| {
                        this.command(
                            AgentCommand::ArrangeDisplay(id.clone(), side.opposite()),
                            cx,
                        )
                    }));
                tile = tile.child(edge);
            }
            if chosen {
                let seam = div().absolute().bg(rgb(ACCENT));
                tile = tile.child(match position.opposite() {
                    Left => seam.left_0().top_0().h_full().w(px(2.)),
                    Right => seam.right_0().top_0().h_full().w(px(2.)),
                    Top => seam.top_0().left_0().w_full().h(px(2.)),
                    Bottom => seam.bottom_0().left_0().w_full().h(px(2.)),
                });
            }
            canvas = canvas.child(tile);
        }
        let name = snapshot
            .peer
            .as_ref()
            .map_or("Other computer", |p| p.name.as_str())
            .to_owned();
        canvas.child(
            rect(&layout.peer)
                .id("drag-peer")
                .cursor_move()
                .rounded_md()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(0x79646b))
                .child(
                    gpui::img(self.wallpaper.clone())
                        .absolute()
                        .size_full()
                        .object_fit(gpui::ObjectFit::Fill),
                )
                .child(
                    div()
                        .relative()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_sm()
                        .child(div().max_w_full().px_1().truncate().child(name.clone())),
                )
                .on_drag(DragPeer(name), |peer, _, _, cx| cx.new(|_| peer.clone())),
        )
    }

    fn setup_controls(&mut self, snapshot: &AgentSnapshot, cx: &mut Context<Self>) -> gpui::Div {
        let modifiers = [
            ("Ctrl", HandoffModifier::Control),
            ("Alt / Option", HandoffModifier::AltOption),
            ("Shift", HandoffModifier::Shift),
        ];
        let snapshot_modifier = snapshot.modifier;
        let enabled = snapshot.modifier != HandoffModifier::None;
        let modifier = modifiers
            .iter()
            .find(|(_, m)| *m == snapshot.modifier)
            .map_or("Ctrl", |(name, _)| name);
        let mut controls = div().flex().flex_col().gap_2();
        controls = controls.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child("Require modifier")
                .child(
                    div()
                        .id("require-modifier")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .w(px(36.))
                        .h(px(20.))
                        .px(px(3.))
                        .rounded_full()
                        .bg(rgb(if enabled { ACCENT } else { BORDER }))
                        .when(enabled, |d| d.justify_end())
                        .child(div().size(px(14.)).rounded_full().bg(rgb(INK)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.modifier_picker = false;
                            let value = if enabled {
                                this.last_modifier = snapshot_modifier;
                                HandoffModifier::None
                            } else {
                                this.last_modifier
                            };
                            this.command(AgentCommand::SetModifier(value), cx);
                        })),
                )
                .when(enabled, |d| {
                    d.child(self.modifier_button(modifier.to_string(), cx))
                }),
        );
        if enabled && self.modifier_picker {
            let mut choices = div().flex().gap_2();
            for (label, value) in modifiers {
                choices = choices.child(option_button(label, value == snapshot.modifier).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.modifier_picker = false;
                        this.last_modifier = value;
                        this.command(AgentCommand::SetModifier(value), cx);
                    }),
                ));
            }
            controls = controls.child(choices);
        }
        controls
    }

    fn screen_label(&self, id: &str) -> String {
        self.screen_names.get(id).map_or_else(
            || id.to_owned(),
            |name| {
                if self
                    .screen_names
                    .values()
                    .filter(|other| *other == name)
                    .count()
                    > 1
                {
                    format!("{name} · {id}")
                } else {
                    name.clone()
                }
            },
        )
    }

    fn modifier_button(&self, label: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("modifiers")
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(SURFACE))
            .px_3()
            .py_1()
            .cursor_pointer()
            .child(format!("{label}   ⌄"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.modifier_picker = !this.modifier_picker;
                cx.notify();
            }))
    }

    fn pairing(&mut self, snapshot: &AgentSnapshot, cx: &mut Context<Self>) -> gpui::Div {
        let mut controls = div().flex().flex_col().gap_4().items_start();
        if snapshot.has_peer_trust {
            if let Some(peer) = snapshot.peer.as_ref().filter(|peer| peer.connected) {
                controls = controls.child(format!("Connected to {}", peer.name));
            }
            return controls
                .child("To pair again, forget the saved pairing on each computer that has one, then generate a new PIN on the Mac.")
                .child(option_button("Forget paired computer", false).on_click(
                    cx.listener(|this, _, _, cx| this.command(AgentCommand::ResetPeerTrust, cx)),
                ));
        }
        if snapshot.local.platform == PlatformKind::Macos {
            controls = controls.child(option_button("Generate pairing PIN", false).on_click(
                cx.listener(|this, _, _, cx| this.command(AgentCommand::GeneratePin, cx)),
            ));
            if let Some(pin) = &snapshot.pairing_pin {
                controls =
                    controls.child(format!("Enter {pin} on Windows (valid for two minutes)"));
            }
        } else {
            let empty = self.digits.is_empty();
            controls = controls.child("Enter the Mac PIN").child(
                div()
                    .id("pairing-pin")
                    .track_focus(&self.pin_focus)
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .focus(|field| field.border_color(rgb(ACCENT)))
                    .bg(rgb(SURFACE))
                    .px_3()
                    .py_2()
                    .w(px(160.))
                    .text_color(rgb(if empty { MUTED } else { INK }))
                    .child(if empty {
                        "6-digit PIN".into()
                    } else {
                        "•".repeat(self.digits.len())
                    })
                    .on_click(cx.listener(|this, _, window, cx| window.focus(&this.pin_focus, cx)))
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        let key = &event.keystroke;
                        if key.modifiers.alt || key.modifiers.platform {
                            return;
                        }
                        if key.modifiers.control {
                            if key.key != "v" || key.modifiers.shift {
                                return;
                            }
                            let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                            else {
                                return;
                            };
                            let pin = text.trim();
                            if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
                                return;
                            }
                            this.digits = pin.to_owned();
                        } else if key.key == "backspace" {
                            this.digits.pop();
                        } else if key.key == "escape" {
                            this.digits.clear();
                        } else {
                            let digit = key.key_char.as_deref().unwrap_or(&key.key);
                            if digit.len() != 1
                                || !digit.as_bytes()[0].is_ascii_digit()
                                || event.is_held
                            {
                                return;
                            }
                            this.digits.push_str(digit);
                        }
                        if this.digits.len() == 6 {
                            let pin = std::mem::take(&mut this.digits);
                            this.command(AgentCommand::EnterPin(pin), cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        controls
    }

    fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let diagnostics = cx
            .global::<RuntimeGlobal>()
            .runtime
            .snapshot()
            .diagnostics_markdown();
        cx.write_to_clipboard(ClipboardItem::new_string(diagnostics));
        cx.notify();
    }
}

impl Render for AppView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = cx.global::<RuntimeGlobal>().runtime.snapshot();
        let paired = snapshot.peer.as_ref().is_some_and(|p| p.connected);
        let mut sidebar = div()
            .w(px(148.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .bg(rgb(0x29282c))
            .border_r_1()
            .border_color(rgb(BORDER));
        for (page, label, symbol) in [
            (Page::Handoff, "Handoff", "⇄"),
            (Page::Pairing, "Pairing", "◇"),
            (Page::General, "General", "⚙"),
        ] {
            sidebar = sidebar.child(
                div()
                    .id(label)
                    .cursor_pointer()
                    .rounded_md()
                    .px_3()
                    .py_2()
                    .flex()
                    .gap_3()
                    .when(self.page == page, |d| d.bg(rgb(0x69413e)))
                    .hover(|d| d.bg(rgb(0x494044)))
                    .child(symbol)
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if page == Page::Pairing
                            && !snapshot.has_peer_trust
                            && snapshot.local.platform != PlatformKind::Macos
                        {
                            window.focus(&this.pin_focus, cx);
                        } else {
                            this.digits.clear();
                        }
                        this.page = page;
                        this.modifier_picker = false;
                        cx.notify();
                    })),
            );
        }
        let mut body = div()
            .id("page")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_5();
        body = body.child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(
            match self.page {
                Page::Handoff => "Handoff",
                Page::Pairing => "Pairing",
                Page::General => "General",
            },
        ));
        match self.page {
            Page::Handoff => {
                body = body
                    .child(self.layout(
                        &snapshot,
                        f32::from(_window.viewport_size().width) - 194.,
                        (f32::from(_window.viewport_size().height) - 290.).clamp(250., 440.),
                        cx,
                    ))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(
                        "Drag the other computer onto a local screen’s edge to connect them.",
                    ))
                    .child(self.setup_controls(&snapshot, cx))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                option_button("Switch USB", false)
                                    .when(!snapshot.can_switch, |d| d.opacity(0.45))
                                    .when(snapshot.can_switch, |d| {
                                        d.on_click(cx.listener(|this, _, _, cx| {
                                            this.command(AgentCommand::SwitchToPeer, cx)
                                        }))
                                    }),
                            )
                            .child(
                                option_button(
                                    if snapshot.edge_paused {
                                        "Resume switching"
                                    } else {
                                        "Pause switching"
                                    },
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.command(AgentCommand::ToggleEdgePause, cx)
                                    },
                                )),
                            ),
                    );
                if snapshot.attention.is_some() {
                    body = body.child(
                        div()
                            .text_color(rgb(WARNING))
                            .child(snapshot.status_detail.clone()),
                    );
                }
            }
            Page::Pairing => {
                body = body.child(self.pairing(&snapshot, cx));
            }
            Page::General => {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_4()
                        .child(
                            option_button(
                                if snapshot.launch_at_login {
                                    "Launch at login · On"
                                } else {
                                    "Launch at login · Off"
                                },
                                snapshot.launch_at_login,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.command(AgentCommand::ToggleLaunchAtLogin, cx)
                            })),
                        )
                        .child("Switch USB shortcut  ·  Ctrl + Alt/Option + K")
                        .child(
                            option_button("Copy diagnostics", false)
                                .on_click(cx.listener(|this, _, _, cx| this.copy_diagnostics(cx))),
                        )
                        .child(
                            option_button("Quit MonitorKVM", false).on_click(|_, _, cx| cx.quit()),
                        ),
                );
            }
        }
        let upstream = snapshot
            .kvm_target
            .as_deref()
            .map(|target| {
                let owner = [Some(&snapshot.local), snapshot.peer.as_ref()]
                    .into_iter()
                    .flatten()
                    .find(|c| c.usb_target.eq_ignore_ascii_case(target));
                match owner {
                    Some(c) => format!("{} → {}", target.to_uppercase(), c.platform.display_name()),
                    None => target.to_uppercase(),
                }
            })
            .unwrap_or_else(|| "USB upstream unknown".into());
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(CANVAS))
            .text_sm()
            .text_color(rgb(INK))
            .child(
                div()
                    .h(px(44.))
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(rgb(0x302e32))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .when(cfg!(target_os = "macos"), |d| d.ml(px(64.)))
                            .child(gpui::img(self.logo.clone()).size_6())
                            .child("MonitorKVM"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .child(div().size_2().rounded_full().bg(rgb(if paired {
                                READY
                            } else {
                                MUTED
                            })))
                            .child(if paired { "Paired" } else { "Disconnected" }),
                    ),
            )
            .child(
                div().flex().flex_1().min_h_0().child(sidebar).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(body)
                        .child(
                            div()
                                .flex_none()
                                .px_5()
                                .py_2()
                                .border_t_1()
                                .border_color(rgb(BORDER))
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .flex()
                                .justify_between()
                                .child(if snapshot.monitor.is_some() {
                                    "LG DualUp"
                                } else {
                                    "LG DualUp offline"
                                })
                                .child(upstream),
                        ),
                ),
            )
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn screen_names() -> std::collections::HashMap<String, String> {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    let mut names = std::collections::HashMap::new();
    // NSScreen provides a localized name and the same CGDirectDisplayID used by the agent.
    unsafe {
        let screens: *mut Object = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        let key: *mut Object =
            msg_send![class!(NSString),stringWithUTF8String:c"NSScreenNumber".as_ptr()];
        for i in 0..count {
            let screen: *mut Object = msg_send![screens,objectAtIndex:i];
            let desc: *mut Object = msg_send![screen, deviceDescription];
            let number: *mut Object = msg_send![desc,objectForKey:key];
            let id: u32 = msg_send![number, unsignedIntValue];
            let name: *mut Object = msg_send![screen, localizedName];
            let bytes: *const std::ffi::c_char = msg_send![name, UTF8String];
            if !number.is_null() && !bytes.is_null() {
                names.insert(
                    id.to_string(),
                    std::ffi::CStr::from_ptr(bytes)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    names
}

#[cfg(not(target_os = "macos"))]
fn screen_names() -> std::collections::HashMap<String, String> {
    Default::default()
}

fn option_button(label: &'static str, selected: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(label)
        .cursor_pointer()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(if selected { 0x754842 } else { SURFACE }))
        .child(label)
}

fn open_main_window(cx: &mut App) {
    if let Some(window) = cx
        .windows()
        .into_iter()
        .find(|window| window.downcast::<AppView>().is_some())
    {
        let _ = window.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return;
    }

    let bounds = Bounds::centered(None, size(px(830.0), px(620.0)), cx);
    if cx.global::<RuntimeGlobal>().opening_main {
        return;
    }
    cx.global_mut::<RuntimeGlobal>().opening_main = true;
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("MonitorKVM".into()),
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(14.), px(15.))),
            }),
            window_min_size: Some(size(px(710.0), px(470.0))),
            app_id: Some("dev.monitor-kvm".into()),
            ..Default::default()
        },
        |_, cx| cx.new(AppView::new),
    );
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            cx.global_mut::<RuntimeGlobal>().opening_main = false;
            match result {
                Ok(_) => cx.activate(true),
                Err(error) => eprintln!("could not open monitor-kvm window: {error}"),
            }
        });
    })
    .detach();
}

fn sync_preview_window(cx: &mut App, snapshot: &AgentSnapshot) {
    let windows = cx
        .windows()
        .into_iter()
        .filter(|window| window.downcast::<PreviewView>().is_some())
        .collect::<Vec<_>>();
    let Some(preview) = snapshot.overlay_preview else {
        for handle in windows {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        return;
    };

    if let Some(handle) = windows.first().copied() {
        let _ = handle.update(cx, |_, window, cx| {
            window.refresh();
            cx.refresh_windows();
        });
        return;
    }

    let display = preview.display_bounds;
    let bounds = Bounds {
        origin: point(px(display.x as f32), px(display.y as f32)),
        size: size(px(display.width as f32), px(display.height as f32)),
    };
    if cx.global::<RuntimeGlobal>().opening_preview {
        return;
    }
    cx.global_mut::<RuntimeGlobal>().opening_preview = true;
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("dev.monitor-kvm.preview".into()),
            ..Default::default()
        },
        |window, cx| {
            make_preview_click_through(window);
            cx.new(|_| PreviewView)
        },
    );
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            eprintln!("could not open handoff preview: {error}");
        }
        cx.update(|cx| cx.global_mut::<RuntimeGlobal>().opening_preview = false);
    })
    .detach();
}

#[cfg(target_os = "windows")]
fn make_preview_click_through(window: &mut Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowLongPtrW, SetWindowPos, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
    };

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            style | WS_EX_NOACTIVATE as isize | WS_EX_TRANSPARENT as isize,
        );
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

#[cfg(target_os = "macos")]
#[allow(
    unexpected_cfgs,
    reason = "objc 0.2 selector macros check the historical cargo-clippy feature"
)]
fn make_preview_click_through(window: &mut Window) {
    use objc::{msg_send, runtime::Object, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let view = handle.ns_view.as_ptr().cast::<Object>();
    unsafe {
        let panel: *mut Object = msg_send![view, window];
        if !panel.is_null() {
            let _: () = msg_send![panel, setIgnoresMouseEvents: true];
            let _: () = msg_send![panel, setHidesOnDeactivate: false];
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn make_preview_click_through(_window: &mut Window) {}

fn start_background_updates(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let Some(snapshot) =
                cx.try_read_global::<RuntimeGlobal, _>(|state, _| state.runtime.snapshot())
            else {
                break;
            };
            cx.update(|cx| {
                sync_preview_window(cx, &snapshot);
                #[cfg(target_os = "windows")]
                poll_tray(cx, &snapshot);
            });
        }
    })
    .detach();
}

#[cfg(target_os = "windows")]
fn poll_tray(cx: &mut App, snapshot: &AgentSnapshot) {
    let events = MenuEvent::receiver().try_iter().collect::<Vec<_>>();
    if let Some(tray) = cx.global_mut::<RuntimeGlobal>().tray.as_mut() {
        tray.update(snapshot);
    }

    let mut open = false;
    let mut quit = false;
    for event in events {
        match event.id.as_ref() {
            "switch" => {
                if let Err(error) = cx
                    .global::<RuntimeGlobal>()
                    .runtime
                    .send(AgentCommand::SwitchToPeer)
                {
                    eprintln!("tray switch command failed: {error}");
                }
            }
            "pause" => {
                if let Err(error) = cx
                    .global::<RuntimeGlobal>()
                    .runtime
                    .send(AgentCommand::ToggleEdgePause)
                {
                    eprintln!("tray pause command failed: {error}");
                }
            }
            "open" => open = true,
            "quit" => quit = true,
            _ => {}
        }
    }
    if open {
        open_main_window(cx);
    }
    if quit {
        cx.quit();
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn set_dock_icon() {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    // Install the artwork on the running NSApplication as well as in the bundle.
    unsafe {
        let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
        let resource: *mut Object =
            msg_send![class!(NSString), stringWithUTF8String:c"MonitorKVM.icns".as_ptr()];
        let path: *mut Object = msg_send![bundle, pathForImageResource:resource];
        if path.is_null() {
            return;
        }
        let image: *mut Object = msg_send![class!(NSImage), alloc];
        let image: *mut Object = msg_send![image, initWithContentsOfFile:path];
        if !image.is_null() {
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, setApplicationIconImage:image];
            let _: () = msg_send![image, release];
        }
    }
}

pub fn run() {
    let application = gpui_platform::application();
    #[cfg(target_os = "macos")]
    application.on_reopen(|cx| {
        if cx.try_global::<RuntimeGlobal>().is_some() {
            open_main_window(cx);
        }
    });
    application.run(|cx: &mut App| {
        #[cfg(target_os = "macos")]
        set_dock_icon();
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        let runtime = match AgentRuntime::start() {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("could not start monitor-kvm background agent: {error}");
                cx.quit();
                return;
            }
        };
        #[cfg(target_os = "windows")]
        let tray = TrayShell::new()
            .map_err(|error| eprintln!("could not create monitor-kvm tray icon: {error}"))
            .ok();
        cx.set_global(RuntimeGlobal {
            runtime,
            #[cfg(target_os = "windows")]
            tray,
            opening_main: false,
            opening_preview: false,
        });
        open_main_window(cx);
        start_background_updates(cx);
    });
}

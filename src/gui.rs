// SPDX-License-Identifier: GPL-3.0-only

use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, FontWeight, Global, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, rgb, size,
    transparent_black,
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::agent::{
    PlatformKind,
    runtime::{AgentCommand, AgentRuntime, AgentSnapshot, ComputerSummary},
    settings::PicturePosition,
};

const INK: u32 = 0x172033;
const MUTED: u32 = 0x667085;
const BORDER: u32 = 0xd9deea;
const SURFACE: u32 = 0xffffff;
const CANVAS: u32 = 0xf3f5f9;
const ACCENT: u32 = 0x315efb;
const READY: u32 = 0x17745b;
const WARNING: u32 = 0x9a5b00;

struct RuntimeGlobal {
    runtime: AgentRuntime,
    tray: Option<TrayShell>,
    opening_main: bool,
    opening_preview: bool,
}

impl Global for RuntimeGlobal {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayState {
    Ready,
    Paused,
    Attention,
}

struct TrayShell {
    icon: TrayIcon,
    status: MenuItem,
    switch: MenuItem,
    pause: MenuItem,
    last_state: TrayState,
    last_tooltip: String,
}

impl TrayShell {
    fn new() -> std::result::Result<Self, String> {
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

    fn update(&mut self, snapshot: &AgentSnapshot) {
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

struct AppView;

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
        let marker_x =
            (preview.normalized_x.clamp(0.0, 1.0) * width).clamp(24.0, (width - 24.0).max(24.0));
        let marker_y = match preview.position {
            PicturePosition::Top => height - 44.0,
            PicturePosition::Bottom => 8.0,
        };
        let label_width = 220.0;
        let label_x =
            (marker_x - label_width / 2.0).clamp(8.0, (width - label_width - 8.0).max(8.0));
        let label_y = match preview.position {
            PicturePosition::Top => (marker_y - 40.0).max(8.0),
            PicturePosition::Bottom => marker_y + 26.0,
        };
        let shared_edge_y = match preview.position {
            PicturePosition::Top => height - 3.0,
            PicturePosition::Bottom => 0.0,
        };
        let label = if preview.destination {
            "Pointer will enter here"
        } else {
            "Release Ctrl to switch"
        };

        div()
            .relative()
            .size_full()
            .bg(transparent_black())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(shared_edge_y as f32))
                    .w_full()
                    .h_1()
                    .bg(rgb(ACCENT)),
            )
            .child(
                div()
                    .absolute()
                    .left(px((marker_x - 9.0) as f32))
                    .top(px(marker_y as f32))
                    .size_5()
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(SURFACE))
                    .bg(rgb(ACCENT)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(label_x as f32))
                    .top(px(label_y as f32))
                    .w(px(label_width as f32))
                    .rounded_lg()
                    .bg(rgb(INK))
                    .px_3()
                    .py_2()
                    .text_center()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(SURFACE))
                    .child(label),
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
        Self
    }

    fn command(&mut self, command: AgentCommand, cx: &mut Context<Self>) {
        if let Err(error) = cx.global::<RuntimeGlobal>().runtime.send(command) {
            eprintln!("monitor-kvm GUI command failed: {error}");
        }
        cx.notify();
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
        let status_color = if snapshot.attention.is_none() {
            READY
        } else {
            WARNING
        };
        let (top, bottom) = arranged_computers(&snapshot);
        let top_label = if snapshot.local.position.is_none() {
            "POSITION NOT SET"
        } else {
            "TOP PICTURE"
        };
        let monitor_line = snapshot.monitor.as_ref().map_or_else(
            || "LG DualUp not detected".to_owned(),
            |monitor| {
                format!(
                    "{} · product {:04X} · display …{}",
                    monitor.model, monitor.product_code, monitor.fingerprint_suffix
                )
            },
        );
        let kvm_line = snapshot.kvm_target.as_ref().map_or_else(
            || "KVM state unavailable".to_owned(),
            |target| format!("Current USB upstream: {target}"),
        );

        div()
            .id("root")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(CANVAS))
            .text_color(rgb(INK))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_7()
                    .py_5()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(SURFACE))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size_9()
                                    .rounded_lg()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(rgb(ACCENT))
                                    .text_color(rgb(SURFACE))
                                    .font_weight(FontWeight::BOLD)
                                    .child("↕"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("monitor-kvm"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child("One DualUp, two computers"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .child(div().size_2().rounded_full().bg(rgb(status_color)))
                            .child(if snapshot.attention.is_none() {
                                "Ready"
                            } else {
                                "Needs attention"
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .p_7()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(snapshot.status_title()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(MUTED))
                                    .child(snapshot.status_detail.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Picture arrangement"),
                                    )
                                    .child(
                                        div()
                                            .id("swap-layout")
                                            .cursor_pointer()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(rgb(BORDER))
                                            .bg(rgb(SURFACE))
                                            .px_3()
                                            .py_1p5()
                                            .text_sm()
                                            .hover(|style| style.bg(rgb(0xeceff8)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.command(AgentCommand::SwapPosition, cx);
                                            }))
                                            .child("Swap top and bottom"),
                                    ),
                            )
                            .child(computer_card(top_label, top.as_ref()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .px_5()
                                    .child(div().h_px().flex_1().bg(rgb(BORDER)))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(MUTED))
                                            .child("SHARED EDGE"),
                                    )
                                    .child(div().h_px().flex_1().bg(rgb(BORDER))),
                            )
                            .child(computer_card("BOTTOM PICTURE", bottom.as_ref())),
                    )
                    .child(
                        div()
                            .rounded_xl()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(SURFACE))
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Detected hardware"),
                            )
                            .child(div().text_sm().text_color(rgb(MUTED)).child(monitor_line))
                            .child(div().text_sm().text_color(rgb(MUTED)).child(kvm_line))
                            .child(
                                div()
                                    .flex()
                                    .gap_4()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child(format!(
                                        "Input observer: {}",
                                        yes_no(snapshot.input_available)
                                    ))
                                    .child(format!(
                                        "Global shortcut: {}",
                                        yes_no(snapshot.shortcut_available)
                                    ))
                                    .child(format!(
                                        "KVM control: {}",
                                        yes_no(snapshot.kvm_available)
                                    )),
                            ),
                    )
                    .when_some(snapshot.last_action.clone(), |content, action| {
                        content.child(
                            div()
                                .rounded_lg()
                                .bg(rgb(0xe9eeff))
                                .px_4()
                                .py_3()
                                .text_sm()
                                .text_color(rgb(0x2949a8))
                                .child(action),
                        )
                    })
                    .when(snapshot.preview_active, |content| {
                        content.child(
                            div()
                                .rounded_lg()
                                .border_1()
                                .border_color(rgb(ACCENT))
                                .bg(rgb(0xf4f6ff))
                                .px_4()
                                .py_3()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0x2949a8))
                                .child("Handoff preview active — release Ctrl to switch"),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                div()
                                    .id("switch-now")
                                    .cursor_pointer()
                                    .rounded_lg()
                                    .px_4()
                                    .py_2p5()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_sm()
                                    .bg(if snapshot.can_switch {
                                        rgb(ACCENT)
                                    } else {
                                        rgb(0xaeb8d4)
                                    })
                                    .text_color(rgb(SURFACE))
                                    .when(snapshot.can_switch, |button| {
                                        button.hover(|style| style.bg(rgb(0x254bd1))).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.command(AgentCommand::SwitchToPeer, cx);
                                            }),
                                        )
                                    })
                                    .child("Switch to other computer"),
                            )
                            .child(
                                div()
                                    .id("toggle-pause")
                                    .cursor_pointer()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(rgb(BORDER))
                                    .bg(rgb(SURFACE))
                                    .px_4()
                                    .py_2p5()
                                    .text_sm()
                                    .hover(|style| style.bg(rgb(0xeceff8)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.command(AgentCommand::ToggleEdgePause, cx);
                                    }))
                                    .child(if snapshot.edge_paused {
                                        "Resume edge switching"
                                    } else {
                                        "Pause edge switching"
                                    }),
                            )
                            .child(
                                div()
                                    .id("toggle-launch-at-login")
                                    .cursor_pointer()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(rgb(BORDER))
                                    .bg(rgb(SURFACE))
                                    .px_4()
                                    .py_2p5()
                                    .text_sm()
                                    .hover(|style| style.bg(rgb(0xeceff8)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.command(AgentCommand::ToggleLaunchAtLogin, cx);
                                    }))
                                    .child(if snapshot.launch_at_login {
                                        "Launch at login: On"
                                    } else {
                                        "Launch at login: Off"
                                    }),
                            )
                            .child(
                                div()
                                    .id("copy-diagnostics")
                                    .cursor_pointer()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(rgb(BORDER))
                                    .bg(rgb(SURFACE))
                                    .px_4()
                                    .py_2p5()
                                    .text_sm()
                                    .hover(|style| style.bg(rgb(0xeceff8)))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_diagnostics(cx);
                                    }))
                                    .child("Copy diagnostics"),
                            )
                            .when(snapshot.local.position.is_none(), |actions| {
                                actions
                                    .child(
                                        div()
                                            .id("set-local-top")
                                            .cursor_pointer()
                                            .rounded_lg()
                                            .border_1()
                                            .border_color(rgb(BORDER))
                                            .bg(rgb(SURFACE))
                                            .px_4()
                                            .py_2p5()
                                            .text_sm()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.command(
                                                    AgentCommand::SetLocalPosition(
                                                        PicturePosition::Top,
                                                    ),
                                                    cx,
                                                );
                                            }))
                                            .child("This computer is on top"),
                                    )
                                    .child(
                                        div()
                                            .id("set-local-bottom")
                                            .cursor_pointer()
                                            .rounded_lg()
                                            .border_1()
                                            .border_color(rgb(BORDER))
                                            .bg(rgb(SURFACE))
                                            .px_4()
                                            .py_2p5()
                                            .text_sm()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.command(
                                                    AgentCommand::SetLocalPosition(
                                                        PicturePosition::Bottom,
                                                    ),
                                                    cx,
                                                );
                                            }))
                                            .child("This computer is on bottom"),
                                    )
                            }),
                    )
                    .child(
                        div().text_xs().text_color(rgb(MUTED)).child(
                            "Ctrl + Alt/Option + K switches after the full chord is released.",
                        ),
                    ),
            )
    }
}

fn arranged_computers(
    snapshot: &AgentSnapshot,
) -> (Option<ComputerSummary>, Option<ComputerSummary>) {
    let mut top = None;
    let mut bottom = None;
    for computer in [Some(snapshot.local.clone()), snapshot.peer.clone()]
        .into_iter()
        .flatten()
    {
        match computer.position {
            Some(PicturePosition::Top) => top = Some(computer),
            Some(PicturePosition::Bottom) => bottom = Some(computer),
            None if top.is_none() => top = Some(computer),
            None => bottom = Some(computer),
        }
    }
    (top, bottom)
}

fn computer_card(label: &'static str, computer: Option<&ComputerSummary>) -> gpui::Div {
    let (name, platform, target, connected) = match computer {
        Some(computer) => (
            computer.name.clone(),
            computer.platform.display_name(),
            computer.usb_target,
            computer.connected,
        ),
        None => (
            "Waiting for the other computer…".into(),
            "Not connected",
            "—",
            false,
        ),
    };
    div()
        .rounded_xl()
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(SURFACE))
        .p_5()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .size_11()
                        .rounded_lg()
                        .bg(rgb(0xe9eeff))
                        .text_color(rgb(ACCENT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if platform == PlatformKind::Macos.display_name() {
                            "Mac"
                        } else if platform == PlatformKind::Windows.display_name() {
                            "Win"
                        } else {
                            "…"
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(MUTED))
                                .child(label),
                        )
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child(format!("{platform} · USB {target}")),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(rgb(if connected { READY } else { MUTED }))
                .child(if connected {
                    "● Connected"
                } else {
                    "○ Offline"
                }),
        )
}

const fn yes_no(value: bool) -> &'static str {
    if value { "available" } else { "unavailable" }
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

    let bounds = Bounds::centered(None, size(px(760.0), px(800.0)), cx);
    if cx.global::<RuntimeGlobal>().opening_main {
        return;
    }
    cx.global_mut::<RuntimeGlobal>().opening_main = true;
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(680.0), px(620.0))),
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

fn start_tray_polling(cx: &mut App) {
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
                let events = MenuEvent::receiver().try_iter().collect::<Vec<_>>();
                if let Some(tray) = cx.global_mut::<RuntimeGlobal>().tray.as_mut() {
                    tray.update(&snapshot);
                }
                sync_preview_window(cx, &snapshot);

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
            });
        }
    })
    .detach();
}

pub fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        let runtime = match AgentRuntime::start() {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("could not start monitor-kvm background agent: {error}");
                cx.quit();
                return;
            }
        };
        let tray = TrayShell::new()
            .map_err(|error| eprintln!("could not create monitor-kvm tray icon: {error}"))
            .ok();
        cx.set_global(RuntimeGlobal {
            runtime,
            tray,
            opening_main: false,
            opening_preview: false,
        });
        open_main_window(cx);
        start_tray_polling(cx);
    });
}

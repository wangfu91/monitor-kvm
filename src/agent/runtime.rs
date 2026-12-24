// SPDX-License-Identifier: GPL-3.0-only

mod peer_io;
mod usb;
use peer_io::PeerIo;
use usb::UsbWorker;

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::{
    diagnostics::event,
    recovery::{ReceiveGuard, RemoteSession, adopt_layout, resolve_display, unique_key},
};
use uuid::Uuid;

use crate::{core, error::Result};

use super::{
    PlatformKind,
    discovery::{self, DiscoveryEvent, DiscoveryService},
    handoff::{GestureConfig, HandoffAction, HandoffMachine, PointerSample},
    identity::{DisplayIdentity, LogicalBounds},
    key_store::{self, PeerTrust},
    noise::{
        AgentMessage, HandoffDirection, PeerHello, StaticKeypair, SwitchReadiness, TrustDecision,
        initiate, public_key_string, respond, verify_peer_trust,
    },
    pairing::{
        CandidateError, PeerAdvertisement, eligible_candidates, select_unambiguous_candidate,
    },
    platform,
    platform_input::{InputEvent, InputService, PointerMotion, place_cursor},
    readiness::{AttentionReason, ReadinessInputs, attention_reason},
    settings::{self, GuiSettings, HandoffModifier, PicturePosition},
    startup,
};

const CONNECTION_TIMEOUT: Duration = Duration::from_millis(1_500);
const CONNECTION_RETRY: Duration = Duration::from_millis(750);
const PEER_TICK: Duration = Duration::from_millis(50);
const PEER_HEALTH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerSummary {
    pub name: String,
    pub platform: PlatformKind,
    pub position: Option<PicturePosition>,
    pub usb_target: &'static str,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorSummary {
    pub model: String,
    pub product_code: u16,
    pub fingerprint_suffix: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewOverlay {
    pub edge_fraction: f64,
    pub position: PicturePosition,
    pub display_bounds: LogicalBounds,
    pub destination: bool,
}

#[derive(Debug, Clone)]
pub struct AgentSnapshot {
    pub local: ComputerSummary,
    pub peer: Option<ComputerSummary>,
    pub monitor: Option<MonitorSummary>,
    pub attention: Option<AttentionReason>,
    pub status_detail: String,
    pub handoff_notice: Option<String>,
    pub display_choices: Vec<(String, LogicalBounds)>,
    pub display_id: Option<String>,
    pub modifier: HandoffModifier,
    pub has_peer_trust: bool,
    pub pairing_pin: Option<String>,
    pub edge_paused: bool,
    pub launch_at_login: bool,
    pub input_available: bool,
    pub shortcut_available: bool,
    pub kvm_available: bool,
    pub kvm_target: Option<String>,
    pub compatible_peer_count: usize,
    pub can_switch: bool,
    pub preview_active: bool,
    pub overlay_preview: Option<PreviewOverlay>,
    pub last_action: Option<String>,
}

impl AgentSnapshot {
    fn starting(platform: PlatformKind) -> Self {
        Self {
            local: ComputerSummary {
                name: computer_name(platform),
                platform,
                position: None,
                usb_target: usb_target(platform),
                connected: true,
            },
            peer: None,
            monitor: None,
            attention: Some(AttentionReason::Searching),
            status_detail: "Starting the background agent…".into(),
            handoff_notice: None,
            display_choices: vec![],
            display_id: None,
            modifier: HandoffModifier::Control,
            has_peer_trust: false,
            pairing_pin: None,
            edge_paused: false,
            launch_at_login: true,
            input_available: false,
            shortcut_available: false,
            kvm_available: false,
            kvm_target: None,
            compatible_peer_count: 0,
            can_switch: false,
            preview_active: false,
            overlay_preview: None,
            last_action: None,
        }
    }

    pub fn status_title(&self) -> String {
        if let Some(notice) = &self.handoff_notice {
            return notice.clone();
        }
        if self.edge_paused && self.attention.is_none() {
            return "Automatic switching paused".into();
        }
        match self.attention {
            Some(reason) => reason.message().into(),
            None => match &self.peer {
                Some(peer) => format!("Ready — {} ↕ {}", self.local.name, peer.name),
                None => "Ready".into(),
            },
        }
    }

    pub fn diagnostics_markdown(&self) -> String {
        let (monitor_model, product_code, fingerprint_suffix) = self.monitor.as_ref().map_or(
            (
                "not detected".to_owned(),
                "unknown".to_owned(),
                "none".to_owned(),
            ),
            |monitor| {
                (
                    monitor.model.clone(),
                    format!("{:04X}", monitor.product_code),
                    format!("…{}", monitor.fingerprint_suffix),
                )
            },
        );
        let peer_platform = self
            .peer
            .as_ref()
            .map_or("none", |peer| peer.platform.display_name());
        format!(
            "# monitor-kvm diagnostics\n\n\
             - Version: {}\n\
             - Local platform: {}\n\
             - Local picture position: {}\n\
             - Peer platform: {peer_platform}\n\
             - Peer connected: {}\n\
             - Compatible peers found: {}\n\
             - Readiness: {}\n\
             - Monitor: {monitor_model}\n\
             - Product code: {product_code}\n\
             - Masked display fingerprint: {fingerprint_suffix}\n\
             - Input observer: {}\n\
             - Global shortcut: {}\n\
             - KVM control: {}\n\
             - Edge switching paused: {}\n\
             - Launch at login: {}\n",
            env!("CARGO_PKG_VERSION"),
            self.local.platform.display_name(),
            self.local.position.map_or("not configured", position_name),
            self.peer.as_ref().is_some_and(|peer| peer.connected),
            self.compatible_peer_count,
            if self.attention.is_none() && self.handoff_notice.is_none() {
                "ready"
            } else {
                "needs attention"
            },
            self.input_available,
            self.shortcut_available,
            self.kvm_available,
            self.edge_paused,
            self.launch_at_login,
        )
    }
}

#[derive(Debug)]
pub enum AgentCommand {
    SetModifier(HandoffModifier),
    GeneratePin,
    EnterPin(String),
    ArrangeDisplay(String, PicturePosition),
    ToggleEdgePause,
    ToggleLaunchAtLogin,
    SwitchToPeer,
    ResetPeerTrust,
    Shutdown,
}

pub struct AgentRuntime {
    snapshot: Arc<Mutex<AgentSnapshot>>,
    commands: Sender<AgentCommand>,
    worker: Option<JoinHandle<()>>,
}

impl AgentRuntime {
    pub fn start() -> Result<Self> {
        let platform = PlatformKind::current().ok_or_else(|| {
            crate::error::AppError::ConfigInvalid(
                "the GUI background agent supports macOS and Windows only".into(),
            )
        })?;
        let snapshot = Arc::new(Mutex::new(AgentSnapshot::starting(platform)));
        let worker_snapshot = snapshot.clone();
        let (commands, command_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("monitor-kvm-agent".into())
            .spawn(move || run_agent(worker_snapshot, command_rx, platform))
            .map_err(|error| {
                crate::error::AppError::Transport(format!("start background agent: {error}"))
            })?;
        Ok(Self {
            snapshot,
            commands,
            worker: Some(worker),
        })
    }

    pub fn snapshot(&self) -> AgentSnapshot {
        lock_snapshot(&self.snapshot).clone()
    }

    pub fn send(&self, command: AgentCommand) -> Result<()> {
        self.commands.send(command).map_err(|_| {
            crate::error::AppError::Transport("the background agent is not running".into())
        })
    }
}

impl Drop for AgentRuntime {
    fn drop(&mut self) {
        let _ = self.commands.send(AgentCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct DiscoveredPeer {
    advertisement: PeerAdvertisement,
    addresses: Vec<IpAddr>,
}

fn refresh_screens(state: &mut AgentState) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let (remote, blocked) = super::displays::session_state();
        let session_changed =
            (remote, blocked) != (state.remote_session.active, state.desktop_blocked);

        state.desktop_blocked = blocked;
        let displays = super::displays::displays().unwrap_or_default();
        let keys = displays
            .iter()
            .map(|d| (d.id.clone(), d.key.clone()))
            .collect::<Vec<_>>();
        let screens = displays
            .into_iter()
            .map(|d| (d.id, d.bounds))
            .collect::<Vec<_>>();
        if state.platform == PlatformKind::Windows
            && !blocked
            && !state.input.as_ref().is_some_and(InputService::is_running)
            && state.last_input_retry.elapsed() >= Duration::from_secs(5)
        {
            state.last_input_retry = Instant::now();
            restart_input(state, state.settings.handoff_modifier);
            event(format_args!(
                "input restart running={}",
                state.input.is_some()
            ));
        }
        if !session_changed && state.screens == screens && state.keys == keys {
            return;
        }
        state.remote_session.refresh(remote, &keys);
        state.screens = screens;
        state.keys = keys;
        if state.outgoing_handoff_id.is_some() || state.remote_preview_id.is_some() {
            disconnect(state);
        } else {
            reset_handoff(state);
        }
        if !state.remote_session.active
            && !state.desktop_blocked
            && let Some(id) = state.settings.display_id.as_deref()
            && let Some(found) =
                resolve_display(id, state.settings.display_key.as_deref(), &state.keys)
        {
            let key = unique_key(&state.keys, found);
            if key.is_some() && (id != found || state.settings.display_key.is_none()) {
                state.settings.display_id = Some(found.to_owned());
                state.settings.display_key = key;
                if settings::save(&state.settings, &state.settings_path).is_err() {
                    event("display binding save failed")
                } else {
                    event("display identity bound")
                }
            }
        }
        let selected = active_screen(state).map(|(id, _)| id.as_str());
        let ids = state
            .keys
            .iter()
            .map(|(id, k)| (id, k.is_some()))
            .collect::<Vec<_>>();
        event(format_args!(
            "display saved={:?} hardware_key={} screens_with_key={ids:?} selected={selected:?} match={} remote={remote} desktop_blocked={blocked}",
            state.settings.display_id,
            state.settings.display_key.is_some(),
            display_match(state)
        ));
        event(format_args!(
            "topology screens={} selected={} position={:?} revision={:?}",
            state.screens.len(),
            active_screen(state).is_some(),
            state.settings.local_position,
            state.settings.layout_revision
        ));
    }
}
fn disconnect(state: &mut AgentState) {
    if state.peer_connected {
        event("peer disconnected")
    }
    state.secure = None;
    state.peer_connected = false;
    state.peer_ready = SwitchReadiness::Unavailable;
    state.peer_position = None;
    state.last_peer_heartbeat = None;
    reset_handoff(state);
}

struct AgentState {
    usb: UsbWorker,
    last_input_retry: Instant,
    remote_session: RemoteSession,
    desktop_blocked: bool,
    screens: Vec<(String, LogicalBounds)>,
    refreshed: Instant,
    guard: ReceiveGuard,
    keys: Vec<(String, Option<String>)>,
    pending_since: Option<Instant>,
    last_switch: Instant,
    cache_since: Instant,
    landing: Option<(Uuid, Instant)>,
    expedited_probe: Option<Instant>,
    last_edge_trace: Option<Instant>,
    pairing: Option<(String, Instant)>,
    platform: PlatformKind,
    settings: GuiSettings,
    settings_path: std::path::PathBuf,
    keypair: StaticKeypair,
    trusted_peer: Option<PeerTrust>,
    instance_id: Uuid,
    display: Option<DisplayIdentity>,
    input: Option<InputService>,
    shortcut_available: bool,
    kvm_available: bool,
    kvm_target: Option<String>,
    uncertain: bool,
    permission_error: Option<String>,
    network_error: Option<String>,
    peers: HashMap<String, DiscoveredPeer>,
    peer: Option<PeerAdvertisement>,
    peer_connected: bool,
    peer_ready: SwitchReadiness,
    peer_position: Option<PicturePosition>,
    peer_key_matches: bool,
    last_action: Option<String>,
    secure: Option<PeerIo>,
    outbox: VecDeque<AgentMessage>,
    handoff: Option<HandoffMachine>,
    outgoing_handoff_id: Option<Uuid>,
    local_preview_fraction: Option<f64>,
    remote_preview_id: Option<Uuid>,
    remote_preview_fraction: Option<f64>,
    preview_active: bool,
    sequence: u64,
    started_at: Instant,
    last_peer_heartbeat: Option<Instant>,
    last_connection_attempt: Instant,
    last_peer_tick: Instant,
}

fn run_agent(
    snapshot: Arc<Mutex<AgentSnapshot>>,
    commands: Receiver<AgentCommand>,
    platform_kind: PlatformKind,
) {
    if let Err(error) = run_agent_inner(&snapshot, &commands, platform_kind) {
        let mut current = lock_snapshot(&snapshot);
        current.attention = Some(AttentionReason::KvmUnavailable);
        current.status_detail = error.to_string();
        current.can_switch = false;
    }
}

fn run_agent_inner(
    snapshot: &Arc<Mutex<AgentSnapshot>>,
    commands: &Receiver<AgentCommand>,
    platform_kind: PlatformKind,
) -> Result<()> {
    let (settings, settings_path) = settings::load()?;
    super::diagnostics::start(&settings_path);
    event(format_args!(
        "start {platform_kind:?} version={}",
        env!("CARGO_PKG_VERSION")
    ));
    let startup_error = if settings.local_position.is_some() {
        startup::set_enabled(settings.launch_at_login)
            .err()
            .map(|error| error.to_string())
    } else {
        None
    };
    let keypair = key_store::load_or_create()?;
    let trusted_peer = key_store::load_peer_trust()?;
    let instance_id = keypair.instance_id();
    let display = platform::select_dualup().ok();
    let (input, permission_error, shortcut_available) =
        match InputService::start(settings.handoff_modifier, settings.shortcut.clone()) {
            Ok(input) => (Some(input), None, true),
            Err(error) => (None, Some(error.to_string()), false),
        };

    let listener = TcpListener::bind(("0.0.0.0", 0)).map_err(|error| {
        crate::error::AppError::Transport(format!("bind local peer listener: {error}"))
    })?;
    listener.set_nonblocking(true).map_err(|error| {
        crate::error::AppError::Transport(format!("configure local peer listener: {error}"))
    })?;
    let port = listener
        .local_addr()
        .map_err(|error| {
            crate::error::AppError::Transport(format!("read local peer listener address: {error}"))
        })?
        .port();

    let discovery = DiscoveryService::start(discovery::local_advertisement(
        instance_id,
        computer_name(platform_kind),
        platform_kind,
        port,
    ));
    let (discovery_service, discovery_rx, network_error) = match discovery {
        Ok((service, events)) => (Some(service), Some(events), None),
        Err(error) => (None, None, Some(error.to_string())),
    };
    let handoff = settings
        .local_position
        .map(|position| HandoffMachine::new(position, GestureConfig::default()));

    let mut state = AgentState {
        last_input_retry: Instant::now(),
        remote_session: RemoteSession::default(),
        desktop_blocked: false,
        screens: vec![],
        refreshed: Instant::now() - Duration::from_secs(2),
        guard: ReceiveGuard::default(),
        keys: vec![],
        pending_since: None,
        last_switch: Instant::now(),
        cache_since: Instant::now(),
        landing: None,
        expedited_probe: None,
        last_edge_trace: None,
        pairing: None,
        platform: platform_kind,
        settings,
        settings_path,
        keypair,
        trusted_peer,
        instance_id,
        display,
        input,
        shortcut_available,
        usb: UsbWorker::start()?,
        kvm_available: false,
        kvm_target: None,
        uncertain: false,
        permission_error,
        network_error,
        peers: HashMap::new(),
        peer: None,
        peer_connected: false,
        peer_ready: SwitchReadiness::Unavailable,
        peer_position: None,
        peer_key_matches: true,
        last_action: startup_error,
        secure: None,
        outbox: VecDeque::new(),
        handoff,
        outgoing_handoff_id: None,
        local_preview_fraction: None,
        remote_preview_id: None,
        remote_preview_fraction: None,
        preview_active: false,
        sequence: 0,
        started_at: Instant::now(),
        last_peer_heartbeat: None,
        last_connection_attempt: Instant::now() - CONNECTION_RETRY,
        last_peer_tick: Instant::now() - PEER_TICK,
    };

    let mut probing = false;
    let mut last_loop = std::time::SystemTime::now();
    let mut last_probe = Instant::now() - Duration::from_secs(2);
    let mut published = Instant::now() - PEER_TICK;
    let mut previous = None;
    publish(snapshot, &state);
    loop {
        let now = std::time::SystemTime::now();
        if now
            .duration_since(last_loop)
            .is_ok_and(|gap| gap >= PEER_HEALTH_TIMEOUT)
        {
            event("resume or long scheduling gap");
            disconnect(&mut state);
            state.kvm_available = false;
            state.last_switch = Instant::now();
            state.refreshed = Instant::now() - Duration::from_secs(2);
        }
        last_loop = now;
        if state
            .pending_since
            .is_some_and(|at| at.elapsed() > PEER_HEALTH_TIMEOUT)
        {
            event("handoff timeout");
            disconnect(&mut state);
        }
        if let Ok((at, target)) = state.usb.result.try_recv() {
            probing = false;
            if at >= state.last_switch {
                state.kvm_available = target.as_deref() == Some(usb_target(state.platform));
                if state.uncertain && target.is_some() {
                    event("usb ownership verified after uncertain write");
                    state.uncertain = false;
                    reset_handoff(&mut state);
                    state.guard.arm(Instant::now());
                }
                state.kvm_target = target;
            }
        }

        if let Some(events) = &discovery_rx {
            drain_discovery(events, &mut state);
        }
        if state.refreshed.elapsed() >= Duration::from_secs(1) {
            state.refreshed = Instant::now();
            refresh_screens(&mut state);
        }
        if state.kvm_available
            || state
                .expedited_probe
                .is_some_and(|at| at.elapsed() > Duration::from_secs(2))
        {
            state.expedited_probe = None;
        }
        let status = (
            state.peer_connected,
            peer_readiness(&state),
            local_ready(&state),
            state.kvm_available,
            state.uncertain,
            state.guard.active(),
            manual_ready(&state),
        );
        if previous != Some(status) {
            event(format_args!(
                "connected={} peer={:?} local={:?} usb={} uncertain={} guard={} manual={}",
                status.0, status.1, status.2, status.3, status.4, status.5, status.6
            ));
            previous = Some(status);
        }
        drain_input(&mut state);
        let mut shutdown = false;
        while let Ok(command) = commands.try_recv() {
            if handle_command(command, &mut state)? {
                shutdown = true;
                break;
            }
        }
        if shutdown {
            break;
        }

        choose_peer(&mut state);
        let connecting = state.secure.is_none();
        maintain_connection(&listener, &mut state);
        // Address fallback plus the handshake may exceed the wake threshold.
        // A session established during that interval is already fresh.
        if connecting && state.secure.is_some() {
            last_loop = std::time::SystemTime::now();
            event(format_args!(
                "connection setup_ms={}",
                state.last_connection_attempt.elapsed().as_millis()
            ));
        }
        // Service queued edge and peer actions before scheduling an idle read.
        let interval = if state.expedited_probe.is_some() {
            Duration::from_millis(120)
        } else {
            Duration::from_millis(900)
        };
        if !probing
            && state.pending_since.is_none()
            && (last_probe.elapsed() >= interval || last_probe < state.last_switch)
        {
            last_probe = Instant::now();
            probing = state
                .usb
                .probe(last_probe, state.cache_since.max(state.last_switch));
        }
        if published.elapsed() >= Duration::from_millis(25) {
            publish(snapshot, &state);
            published = Instant::now();
        }
        thread::park_timeout(Duration::from_millis(25));
    }
    drop(discovery_service);
    Ok(())
}

fn drain_discovery(events: &Receiver<DiscoveryEvent>, state: &mut AgentState) {
    while let Ok(event) = events.try_recv() {
        match event {
            DiscoveryEvent::Resolved {
                advertisement,
                addresses,
                fullname,
            } => {
                if advertisement.instance_id != state.instance_id {
                    state.peers.insert(
                        fullname,
                        DiscoveredPeer {
                            advertisement,
                            addresses,
                        },
                    );
                }
            }
            DiscoveryEvent::Removed { fullname } => {
                state.peers.remove(&fullname);
            }
            DiscoveryEvent::Error(error) => state.network_error = Some(error),
            DiscoveryEvent::SearchStarted => state.network_error = None,
        }
    }
}

fn drain_input(state: &mut AgentState) {
    let Some(input) = &state.input else {
        return;
    };
    let mut events = Vec::new();
    while let Ok(event) = input.try_recv() {
        events.push(event);
    }
    for event in events {
        match event {
            #[cfg(target_os = "windows")]
            InputEvent::SessionChanged(reason) => {
                super::diagnostics::event(format_args!("session {reason}"));
                if matches!(
                    reason,
                    "remote-disconnect"
                        | "remote-connect"
                        | "console-connect"
                        | "console-disconnect"
                ) {
                    state.remote_session = RemoteSession::default();
                }
                if state.pending_since.is_some() {
                    disconnect(state)
                } else {
                    reset_handoff(state)
                }
                state.refreshed = Instant::now();
                refresh_screens(state);
                state.last_peer_tick = Instant::now() - PEER_TICK;
                continue;
            }
            InputEvent::ShortcutRegistrationFailed(error) => {
                state.shortcut_available = false;
                state.last_action = Some(error);
            }
            InputEvent::ShortcutReleased => {
                if manual_ready(state) {
                    switch_to_peer(state);
                } else {
                    state.last_action =
                        Some("Shortcut ignored because the paired computer is not ready".into());
                }
            }
            InputEvent::PointerMotion(motion) => handle_pointer_motion(state, motion),
            InputEvent::ShortcutArmed => {}
        }
    }
}

fn handle_pointer_motion(state: &mut AgentState, motion: PointerMotion) {
    if let Some((id, landed)) = state.landing
        && motion.observed_at >= landed
        && (motion.delta_x != 0 || motion.delta_y != 0)
    {
        let delay = motion.observed_at.duration_since(landed);
        if delay <= Duration::from_secs(10) {
            event(format_args!(
                "perf id={id} landing_to_first_motion_us={}",
                delay.as_micros()
            ));
        }
        state.landing = None;
    }
    let Some(position) = state.settings.local_position else {
        return;
    };
    let Some(bounds) = active_screen(state).map(|(_, bounds)| *bounds) else {
        return;
    };
    let (x, y) = (
        f64::from(motion.x) - bounds.x,
        f64::from(motion.y) - bounds.y,
    );
    let inside_display = x >= 0.0 && x <= bounds.width && y >= 0.0 && y <= bounds.height;
    let (distance_from_shared_edge, outward_delta, along, span) = match position {
        PicturePosition::Left => (
            bounds.width - x,
            f64::from(motion.delta_x),
            y,
            bounds.height,
        ),
        PicturePosition::Right => (x, -f64::from(motion.delta_x), y, bounds.height),
        PicturePosition::Top => (
            bounds.height - y,
            f64::from(motion.delta_y),
            x,
            bounds.width,
        ),
        PicturePosition::Bottom => (y, -f64::from(motion.delta_y), x, bounds.width),
    };
    if distance_from_shared_edge.abs() <= 3.0
        && outward_delta > 0.0
        && state
            .last_edge_trace
            .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
    {
        state.last_edge_trace = Some(Instant::now());
        event(format_args!(
            "edge age_ms={} inside={} modifier={} escape={} guard={} usb={} connected={} peer={:?} local={:?} pending={} corner={} enabled={}",
            motion.observed_at.elapsed().as_millis(),
            inside_display,
            motion.modifier_pressed,
            motion.escape_pressed,
            state.guard.active(),
            state.kvm_available,
            state.peer_connected,
            peer_readiness(state),
            local_ready(state),
            state.outgoing_handoff_id.is_some(),
            along < 1.0 || along >= span - 1.0,
            state.settings.edge_enabled
        ));
    }
    let fresh = motion.observed_at.elapsed() <= Duration::from_millis(300);
    if state.guard.blocks(
        motion.observed_at,
        inside_display,
        distance_from_shared_edge,
        outward_delta > 0.,
        fresh,
    ) || !fresh
    {
        return;
    }
    let corner_safe = along >= 1.0 && along < span - 1.0;
    let ready = inside_display
        && state.kvm_available
        && corner_safe
        && state.settings.edge_enabled
        && state.peer_connected
        && peer_accepts_edge(state)
        && local_ready(state) == SwitchReadiness::ManualAndEdge;
    let sample = PointerSample {
        edge_fraction: along / (span - 1.0).max(1.0),
        distance_from_shared_edge,
        outward_delta,
        modifier_down: motion.modifier_pressed,
        escape_down: motion.escape_pressed,
        ready,
        now_millis: elapsed_millis(state.started_at),
    };
    let Some(machine) = state.handoff.as_mut() else {
        return;
    };
    let action = machine.sample(sample);
    let direction = HandoffDirection::from_source(position);
    match action {
        HandoffAction::None => {}
        HandoffAction::ShowPreview { edge_fraction } => {
            let handoff_id = Uuid::new_v4();
            state.outgoing_handoff_id = Some(handoff_id);
            state.local_preview_fraction = Some(edge_fraction);
            state.preview_active = true;
            queue_preview(state, handoff_id, edge_fraction, direction);
        }
        HandoffAction::UpdatePreview { edge_fraction } => {
            state.local_preview_fraction = Some(edge_fraction);
            if let Some(handoff_id) = state.outgoing_handoff_id {
                queue_preview(state, handoff_id, edge_fraction, direction);
            }
        }
        HandoffAction::HidePreview => {
            if let Some(handoff_id) = state.outgoing_handoff_id.take() {
                state.pending_since = None;
                state.outbox.retain(|message| {
                    !matches!(message, AgentMessage::Preview { handoff_id: queued, .. } if *queued == handoff_id)
                });
                state
                    .outbox
                    .push_back(AgentMessage::CancelPreview { handoff_id });
            }
            state.local_preview_fraction = None;
            state.preview_active = false;
        }
        HandoffAction::CommitRequested { edge_fraction } => {
            event(format_args!("prepare {direction:?}"));
            state.pending_since = Some(motion.observed_at);
            state.local_preview_fraction = Some(edge_fraction);
            let handoff_id = *state.outgoing_handoff_id.get_or_insert_with(Uuid::new_v4);
            {
                state.outbox.retain(|message| {
                    !matches!(message, AgentMessage::Preview { handoff_id: queued, .. } if *queued == handoff_id)
                });
                state.outbox.push_back(AgentMessage::PrepareHandoff {
                    handoff_id,
                    edge_fraction,
                    direction,
                });
            }
        }
    }
}

fn queue_preview(
    state: &mut AgentState,
    handoff_id: Uuid,
    edge_fraction: f64,
    direction: HandoffDirection,
) {
    if let Some(AgentMessage::Preview {
        edge_fraction: queued_fraction,
        ..
    }) = state.outbox.iter_mut().rev().find(|message| {
        matches!(message, AgentMessage::Preview { handoff_id: queued, .. } if *queued == handoff_id)
    }) {
        *queued_fraction = edge_fraction;
        return;
    }
    state.outbox.push_back(AgentMessage::Preview {
        handoff_id,
        edge_fraction,
        direction,
    });
}

fn active_screen(state: &AgentState) -> Option<&(String, LogicalBounds)> {
    if state.settings.display_id.is_some() || state.remote_session.selected().is_some() {
        let id = state.remote_session.resolve(&state.settings, &state.keys)?;
        return state.screens.iter().find(|(name, _)| name == id);
    }
    let position = state.settings.local_position?;
    let coordinate = |b: LogicalBounds| match position {
        PicturePosition::Left => b.x + b.width,
        PicturePosition::Right => -b.x,
        PicturePosition::Top => b.y + b.height,
        PicturePosition::Bottom => -b.y,
    };
    state
        .screens
        .iter()
        .max_by(|a, b| coordinate(a.1).total_cmp(&coordinate(b.1)))
}

fn apply_modifier(state: &mut AgentState, modifier: HandoffModifier) {
    if state.settings.handoff_modifier == modifier {
        return;
    }
    restart_input(state, modifier);
}

fn restart_input(state: &mut AgentState, modifier: HandoffModifier) {
    state.settings.handoff_modifier = modifier;
    drop(state.input.take());
    match InputService::start(modifier, state.settings.shortcut.clone()) {
        Ok(input) => {
            state.input = Some(input);
            state.permission_error = None;
            state.shortcut_available = true;
        }
        Err(error) => {
            state.permission_error = Some(error.to_string());
            state.shortcut_available = false;
        }
    }
}

fn handle_command(command: AgentCommand, state: &mut AgentState) -> Result<bool> {
    if let AgentCommand::ArrangeDisplay(id, _) = &command
        && !state.screens.iter().any(|(screen, _)| screen == id)
    {
        return Ok(false);
    }
    if matches!(
        command,
        AgentCommand::SetModifier(_) | AgentCommand::ArrangeDisplay(_, _)
    ) {
        state.settings.layout_revision = (
            state.settings.layout_revision.0.saturating_add(1),
            u8::from(state.platform == PlatformKind::Windows),
        );
        reset_handoff(state);
    }
    match command {
        AgentCommand::SetModifier(modifier) => {
            apply_modifier(state, modifier);
            settings::save(&state.settings, &state.settings_path)?;
        }

        AgentCommand::GeneratePin if state.platform == PlatformKind::Macos => {
            let number = Uuid::new_v4().as_u128() as u32 % 1_000_000;
            state.pairing = Some((format!("{number:06}"), Instant::now()));
        }
        AgentCommand::EnterPin(pin)
            if state.platform == PlatformKind::Windows
                && pin.len() == 6
                && pin.bytes().all(|b| b.is_ascii_digit()) =>
        {
            state.pairing = Some((pin, Instant::now()));
        }
        AgentCommand::GeneratePin | AgentCommand::EnterPin(_) => {}

        AgentCommand::ArrangeDisplay(id, position) => {
            let first_layout = state.settings.local_position.is_none();
            state
                .remote_session
                .arrange(&mut state.settings, id, &state.keys);
            state.last_peer_tick = Instant::now() - PEER_TICK;
            event(format_args!(
                "layout local {position:?} {:?} remote_selection={:?}",
                state.settings.layout_revision,
                state.remote_session.selected()
            ));
            state.settings.local_position = Some(position);
            settings::save(&state.settings, &state.settings_path)?;
            state.handoff = Some(HandoffMachine::new(position, GestureConfig::default()));
            state.last_action = Some(format!(
                "{} is now the {} picture",
                computer_name(state.platform),
                position_name(position)
            ));
            if first_layout {
                apply_initial_login_preference(state);
            }
        }
        AgentCommand::ToggleEdgePause => {
            state.settings.edge_paused = !state.settings.edge_paused;
            settings::save(&state.settings, &state.settings_path)?;
            state.last_action = Some(if state.settings.edge_paused {
                "Edge switching paused".into()
            } else {
                "Edge switching resumed".into()
            });
        }
        AgentCommand::ToggleLaunchAtLogin => {
            let enabled = !state.settings.launch_at_login;
            match startup::set_enabled(enabled) {
                Ok(()) => {
                    state.settings.launch_at_login = enabled;
                    settings::save(&state.settings, &state.settings_path)?;
                    state.last_action = Some(if enabled {
                        "Launch at login enabled".into()
                    } else {
                        "Launch at login disabled".into()
                    });
                }
                Err(error) => {
                    state.last_action = Some(format!("Could not update launch at login: {error}"));
                }
            }
        }
        AgentCommand::SwitchToPeer => {
            if manual_ready(state) {
                switch_to_peer(state);
            } else {
                state.last_action =
                    Some("Switch blocked because the paired computer is not ready".into());
            }
        }
        AgentCommand::ResetPeerTrust => {
            key_store::reset_peer_trust()?;
            state.trusted_peer = None;
            state.pairing = None;
            state.peer_ready = SwitchReadiness::Unavailable;
            state.last_peer_heartbeat = None;
            state.network_error = None;
            state.secure = None;
            state.peer_connected = false;
            state.peer_key_matches = true;
            reset_handoff(state);
            state.last_action = Some("Paired computer trust was reset".into());
        }
        AgentCommand::Shutdown => return Ok(true),
    }
    Ok(false)
}

fn apply_initial_login_preference(state: &mut AgentState) {
    if let Err(error) = startup::set_enabled(state.settings.launch_at_login) {
        state.last_action = Some(format!("Could not update launch at login: {error}"));
    }
}

fn candidates(state: &AgentState) -> impl Iterator<Item = &PeerAdvertisement> {
    eligible_candidates(
        state.instance_id,
        state.platform,
        state.trusted_peer.as_ref().map(|trust| trust.instance_id),
        state.peers.values().map(|peer| &peer.advertisement),
    )
}

fn choose_peer(state: &mut AgentState) {
    let selected = select_unambiguous_candidate(candidates(state)).cloned();
    match selected {
        Ok(peer) => {
            if state.peer.as_ref().map(|old| old.instance_id) != Some(peer.instance_id) {
                disconnect(state);
            }
            state.peer = Some(peer);
        }
        Err(CandidateError::NotFound | CandidateError::Ambiguous) => {
            state.peer = None;
            disconnect(state);
        }
    }
}

fn maintain_connection(listener: &TcpListener, state: &mut AgentState) {
    if state.secure.is_none() && state.last_connection_attempt.elapsed() >= CONNECTION_RETRY {
        state.last_connection_attempt = Instant::now();
        if let Err(error) = establish_connection(listener, state) {
            state.network_error = Some(error.to_string());
            state.peer_connected = false;
        }
    }

    if state.secure.is_some() {
        let result = exchange_peer_message(state);
        if let Err(error) = result {
            state.network_error = Some(error.to_string());
            event(match error {
                crate::error::AppError::Protocol(_) => "exchange failed: protocol",
                _ => "exchange failed: transport",
            });
            disconnect(state);
        }
    }
}

fn establish_connection(listener: &TcpListener, state: &mut AgentState) -> Result<()> {
    let Some(peer) = state.peer.clone() else {
        return Ok(());
    };
    if state
        .pairing
        .as_ref()
        .is_some_and(|(_, started)| started.elapsed() >= Duration::from_secs(120))
    {
        state.pairing = None;
    }
    if state.trusted_peer.is_none() && state.pairing.is_none() {
        return Ok(());
    }
    let local_is_initiator = state.platform == PlatformKind::Windows;
    let stream = if local_is_initiator {
        let discovered = state
            .peers
            .values()
            .find(|candidate| candidate.advertisement.instance_id == peer.instance_id)
            .ok_or_else(|| {
                crate::error::AppError::Transport("selected peer address disappeared".into())
            })?;
        connect_any(&discovered.addresses, peer.port)?
    } else {
        match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => {
                return Err(crate::error::AppError::Transport(format!(
                    "accept peer connection: {error}"
                )));
            }
        }
    };
    stream.set_nonblocking(false).map_err(|error| {
        crate::error::AppError::Transport(format!("configure peer socket: {error}"))
    })?;
    stream
        .set_read_timeout(Some(CONNECTION_TIMEOUT))
        .map_err(|error| {
            crate::error::AppError::Transport(format!("configure peer read timeout: {error}"))
        })?;
    stream
        .set_write_timeout(Some(CONNECTION_TIMEOUT))
        .map_err(|error| {
            crate::error::AppError::Transport(format!("configure peer write timeout: {error}"))
        })?;

    let hello = PeerHello::new(state.instance_id, state.platform);
    let mut secure = if local_is_initiator {
        initiate(stream, &state.keypair, &hello)?
    } else {
        respond(stream, &state.keypair, &hello)?
    };
    secure.remote_hello().validate_for(state.platform)?;
    if secure.remote_hello().instance_id != peer.instance_id {
        return Err(crate::error::AppError::Protocol(
            "authenticated peer did not match the selected discovery record".into(),
        ));
    }
    match verify_peer_trust(
        peer.instance_id,
        secure.remote_public_key(),
        state.trusted_peer.as_ref(),
    ) {
        Ok(TrustDecision::FirstContact) => {
            let (pin, _) = state
                .pairing
                .take()
                .ok_or_else(|| crate::error::AppError::Protocol("Pairing PIN required".into()))?;
            secure.confirm_pin(&pin, local_is_initiator)?;
            let trust = PeerTrust {
                instance_id: peer.instance_id,
                public_key: public_key_string(secure.remote_public_key()),
            };
            key_store::save_peer_trust(&trust)?;
            state.trusted_peer = Some(trust);
        }
        Ok(TrustDecision::Trusted) => {}
        Err(error) => {
            state.peer_key_matches = false;
            return Err(error);
        }
    }
    state.peer_key_matches = true;
    state.peer_connected = true;
    state.cache_since = Instant::now();
    state.network_error = None;
    state.secure = Some(PeerIo::start(secure)?);
    state.last_peer_heartbeat = None;
    event("peer connected");
    state.last_peer_tick = Instant::now() - PEER_TICK;
    Ok(())
}

// Both agents listen on 0.0.0.0. DNS-SD can also advertise IPv6 addresses
// which this listener cannot accept. Try private LAN addresses first.
fn peer_addresses(addresses: &[IpAddr]) -> impl Iterator<Item = IpAddr> + '_ {
    let ipv4 = addresses.iter().copied().filter_map(|ip| match ip {
        IpAddr::V4(v) => Some(v),
        _ => None,
    });
    ipv4.clone()
        .filter(|v| v.is_private())
        .chain(ipv4.filter(|v| !v.is_private()))
        .map(IpAddr::V4)
}

fn connect_any(addresses: &[IpAddr], port: u16) -> Result<TcpStream> {
    let mut last_error = None;
    for address in peer_addresses(addresses) {
        let socket = SocketAddr::new(address, port);
        match TcpStream::connect_timeout(&socket, CONNECTION_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(format!("{socket}: {error}")),
        }
    }
    Err(crate::error::AppError::Transport(format!(
        "connect to discovered peer: {}",
        last_error.unwrap_or_else(|| "mDNS returned no usable local address".into())
    )))
}

fn exchange_peer_message(state: &mut AgentState) -> Result<()> {
    // Drain incoming work before generating a heartbeat. A Prepared response
    // queued by the handler goes straight back out in this same iteration.
    for _ in 0..16 {
        match state.secure.as_mut().expect("connected").receive() {
            Ok(reply) => handle_peer_message(state, reply?)?,
            Err(mpsc::TryRecvError::Empty) => break,
            Err(_) => {
                return Err(crate::error::AppError::Transport(
                    "peer worker stopped".into(),
                ));
            }
        }
    }
    if state.outbox.is_empty() && state.last_peer_tick.elapsed() < PEER_TICK {
        return Ok(());
    }
    if state.outbox.is_empty() {
        state.last_peer_tick = Instant::now();
    }
    state.sequence = state.sequence.wrapping_add(1);
    let outgoing = state.outbox.pop_front().unwrap_or(AgentMessage::Heartbeat {
        ready: local_ready(state),
        position: state.settings.local_position,
        revision: state.settings.layout_revision,
        modifier: state.settings.handoff_modifier,
        sequence: state.sequence,
    });
    let secure = state
        .secure
        .as_mut()
        .ok_or_else(|| crate::error::AppError::Transport("peer session is not connected".into()))?;
    let mut next = Some(outgoing);
    while let Some(msg) = next {
        if let AgentMessage::PrepareHandoff { handoff_id, .. } = &msg
            && let Some(start) = state.pending_since
        {
            event(format_args!(
                "perf id={handoff_id} edge_to_enqueue_us={}",
                start.elapsed().as_micros()
            ));
        }
        secure.enqueue(msg)?;
        next = state.outbox.pop_front();
    }
    Ok(())
}

fn handle_peer_message(state: &mut AgentState, message: AgentMessage) -> Result<()> {
    match message {
        AgentMessage::Heartbeat {
            ready,
            position,
            revision,
            modifier,
            ..
        } => {
            state.peer_ready = ready;
            state.last_peer_heartbeat = Some(Instant::now());
            state.peer_position = position;
            if position.map(PicturePosition::opposite) != state.settings.local_position
                || revision != state.settings.layout_revision
                || modifier != state.settings.handoff_modifier
            {
                state.peer_ready = SwitchReadiness::Unavailable;
            }
            if adopt_layout(
                (
                    state.settings.layout_revision,
                    state.settings.local_position,
                    state.settings.handoff_modifier,
                ),
                (revision, position, modifier),
                state.platform == PlatformKind::Windows,
            ) {
                event(format_args!("layout sync {revision:?} peer={position:?}"));
                reset_handoff(state);
                let first_layout = state.settings.local_position.is_none() && position.is_some();
                state.settings.layout_revision = revision;
                state.settings.local_position = position.map(PicturePosition::opposite);
                apply_modifier(state, modifier);
                settings::save(&state.settings, &state.settings_path)?;
                if first_layout {
                    apply_initial_login_preference(state);
                }
                state.handoff = state
                    .settings
                    .local_position
                    .map(|position| HandoffMachine::new(position, GestureConfig::default()));
            }
        }
        AgentMessage::Preview {
            handoff_id,
            edge_fraction,
            direction,
        } => {
            if validate_destination_handoff(state, direction)? == EdgeTarget::UsbOnly {
                return Ok(());
            }
            state.remote_preview_id = Some(handoff_id);
            state.remote_preview_fraction = Some(edge_fraction);
            state.preview_active = true;
            state.last_action = Some(format!(
                "Previewing handoff at {}%",
                (edge_fraction * 100.0).round()
            ));
        }
        AgentMessage::CancelPreview { handoff_id } => {
            if state.remote_preview_id == Some(handoff_id) {
                state.remote_preview_id = None;
                state.remote_preview_fraction = None;
                state.preview_active = false;
            }
        }
        AgentMessage::PrepareHandoff {
            handoff_id,
            edge_fraction,
            direction,
        } => {
            let mode = validate_destination_handoff(state, direction)?;
            match mode {
                EdgeTarget::Cursor => {
                    let display = active_screen(state).map(|(_, b)| *b).ok_or_else(|| {
                        crate::error::AppError::Protocol(
                            "destination display became unavailable during handoff".into(),
                        )
                    })?;
                    let position = state.settings.local_position.ok_or_else(|| {
                        crate::error::AppError::Protocol(
                            "destination picture position is not configured".into(),
                        )
                    })?;
                    let before = Instant::now();
                    place_cursor(display, position, edge_fraction, 8.0)?;
                    state.landing = Some((handoff_id, Instant::now()));
                    event(format_args!(
                        "perf id={handoff_id} cursor_us={}",
                        before.elapsed().as_micros()
                    ));
                    state.remote_preview_fraction = Some(edge_fraction);
                    state.preview_active = true;
                    event("cursor prepared");
                }
                EdgeTarget::UsbOnly => {
                    // A locked/disconnected session has no usable cursor. Acknowledge
                    // the transfer, but never call SetCursorPos or display an overlay.
                    state.landing = None;
                    state.remote_preview_fraction = None;
                    state.preview_active = false;
                    event(format_args!(
                        "handoff id={handoff_id} usb-only desktop unavailable"
                    ));
                }
            }
            state.guard.arm(Instant::now());
            state.pending_since = Some(Instant::now());
            state.remote_preview_id = Some(handoff_id);
            state
                .outbox
                .push_back(AgentMessage::Prepared { handoff_id });
        }
        AgentMessage::Prepared { handoff_id } => {
            if state.outgoing_handoff_id != Some(handoff_id) {
                return Err(crate::error::AppError::Protocol(
                    "peer prepared an unknown handoff".into(),
                ));
            }
            if let Some(machine) = state.handoff.as_mut() {
                machine.mark_switching();
            }
            if state
                .pending_since
                .is_none_or(|at| at.elapsed() > CONNECTION_TIMEOUT)
                || !state.kvm_available
                || local_ready(state) != SwitchReadiness::ManualAndEdge
                || !peer_accepts_edge(state)
            {
                event("prepared expired or unavailable");
                return Err(crate::error::AppError::Protocol("handoff expired".into()));
            }
            if let Some(edge) = state.pending_since {
                event(format_args!(
                    "perf id={handoff_id} edge_to_prepared_us={}",
                    edge.elapsed().as_micros()
                ));
            }
            let result = perform_switch_to_peer(state);
            state.pending_since = None;
            let changed = result.as_ref().is_ok_and(|outcome| outcome.changed);
            let uncertain = matches!(
                result,
                Err(crate::error::AppError::SwitchIndeterminate { .. })
            );
            let error = result.err().map(|err| err.to_string());
            event(format_args!(
                "usb changed={changed} uncertain={uncertain} error={}",
                error.is_some()
            ));
            state.outbox.push_back(AgentMessage::SwitchResult {
                handoff_id,
                changed,
                uncertain,
                error,
            });
            let now_millis = elapsed_millis(state.started_at);
            if let Some(machine) = state.handoff.as_mut() {
                if uncertain {
                    machine.fail();
                } else {
                    machine.complete(now_millis);
                }
            }
            state.outgoing_handoff_id = None;
            state.local_preview_fraction = None;
            state.preview_active = false;
        }
        AgentMessage::SwitchResult {
            handoff_id,
            changed,
            uncertain,
            error,
        } => {
            if state.remote_preview_id != Some(handoff_id) {
                return Err(crate::error::AppError::Protocol(
                    "peer completed an unknown handoff".into(),
                ));
            }
            let usb_only = state.remote_preview_fraction.is_none();
            state.remote_preview_id = None;
            state.remote_preview_fraction = None;
            state.preview_active = false;
            state.pending_since = None;
            state.uncertain = uncertain;
            state.last_switch = Instant::now();
            if changed || error.is_none() {
                state.expedited_probe = Some(Instant::now());
            } else {
                state.landing = None;
            }
            state.kvm_available = false;
            if !changed && error.is_some() {
                state.guard = ReceiveGuard::default()
            }
            event(format_args!(
                "result changed={changed} uncertain={uncertain}"
            ));
            state.last_action = Some(error.unwrap_or_else(|| {
                if usb_only {
                    "USB handed off without moving the pointer".into()
                } else if changed {
                    "Pointer handoff completed".into()
                } else {
                    "Pointer moved; KVM was already at the destination".into()
                }
            }));
            let now_millis = elapsed_millis(state.started_at);
            if let Some(machine) = state.handoff.as_mut() {
                machine.complete(now_millis);
            }
        }
    }
    Ok(())
}

// Manual USB transfer never places a cursor. It still requires a fresh,
// authenticated peer, a confirmed local USB owner and no outstanding write.
fn manual_ready(state: &AgentState) -> bool {
    let authenticated = state.peer_connected
        && state.secure.is_some()
        && state.peer_key_matches
        && state
            .peer
            .as_ref()
            .zip(state.trusted_peer.as_ref())
            .is_some_and(|(peer, trust)| peer.instance_id == trust.instance_id)
        && state
            .last_peer_heartbeat
            .is_some_and(|at| at.elapsed() <= PEER_HEALTH_TIMEOUT);
    manual_allowed(
        authenticated,
        state.kvm_available,
        state.uncertain,
        state.pending_since.is_some(),
    )
}
fn manual_allowed(authenticated: bool, owns_usb: bool, uncertain: bool, busy: bool) -> bool {
    authenticated && owns_usb && !uncertain && !busy
}
fn switch_to_peer(state: &mut AgentState) {
    let result = perform_switch_to_peer(state);
    event(format_args!(
        "manual usb ok={} uncertain={}",
        result.is_ok(),
        state.uncertain
    ));
}

fn perform_switch_to_peer(state: &mut AgentState) -> Result<core::SwitchOutcome> {
    let Some(peer) = state.peer.clone() else {
        return Err(crate::error::AppError::Protocol(
            "paired computer disappeared".into(),
        ));
    };
    let timing = state.outgoing_handoff_id.zip(state.pending_since);
    let result = state.usb.switch(
        usb_target(peer.platform),
        usb_target(state.platform),
        state.cache_since.max(state.last_switch),
        timing,
    );
    state.last_switch = Instant::now();
    state.kvm_available = false;
    match result {
        Ok(outcome) => {
            state.kvm_target = Some(outcome.target.clone());
            state.last_action = Some(if outcome.changed {
                format!("Switch request sent to {}", peer.computer_name)
            } else {
                format!("{} already owns the KVM", peer.computer_name)
            });
            state.uncertain = false;
            Ok(outcome)
        }
        Err(error) => {
            state.uncertain = matches!(error, crate::error::AppError::SwitchIndeterminate { .. });
            state.last_action = Some(error.to_string());
            state.kvm_available = false;
            Err(error)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeTarget {
    Cursor,
    UsbOnly,
}

fn edge_target(platform: PlatformKind, readiness: SwitchReadiness) -> Option<EdgeTarget> {
    match (platform, readiness) {
        (_, SwitchReadiness::ManualAndEdge) => Some(EdgeTarget::Cursor),
        (PlatformKind::Windows, SwitchReadiness::DesktopUnavailable) => Some(EdgeTarget::UsbOnly),
        _ => None,
    }
}
fn peer_accepts_edge(state: &AgentState) -> bool {
    state
        .peer
        .as_ref()
        .is_some_and(|peer| edge_target(peer.platform, peer_readiness(state)).is_some())
}
fn validate_destination_handoff(
    state: &AgentState,
    direction: HandoffDirection,
) -> Result<EdgeTarget> {
    let mode = edge_target(state.platform, local_ready(state));
    if peer_readiness(state) != SwitchReadiness::ManualAndEdge {
        return Err(crate::error::AppError::Protocol(
            "destination is not ready for a pointer handoff".into(),
        ));
    }
    let expected = match state.settings.local_position {
        Some(position) => HandoffDirection::from_source(position.opposite()),
        None => {
            return Err(crate::error::AppError::Protocol(
                "destination picture position is not configured".into(),
            ));
        }
    };
    if direction != expected {
        event("direction mismatch");
        return Err(crate::error::AppError::Protocol(
            "handoff direction does not match the shared-edge layout".into(),
        ));
    }
    mode.ok_or_else(|| crate::error::AppError::Protocol("destination unavailable".into()))
}

fn peer_readiness(state: &AgentState) -> SwitchReadiness {
    if state
        .last_peer_heartbeat
        .is_some_and(|heartbeat| heartbeat.elapsed() <= PEER_HEALTH_TIMEOUT)
    {
        state.peer_ready
    } else {
        SwitchReadiness::Unavailable
    }
}

fn reset_handoff(state: &mut AgentState) {
    state.cache_since = Instant::now();
    state.landing = None;
    state.pending_since = None;
    state.guard = ReceiveGuard::default();
    if let Some(machine) = state.handoff.as_mut() {
        machine.reset();
    }
    state.outbox.clear();
    state.outgoing_handoff_id = None;
    state.local_preview_fraction = None;
    state.remote_preview_id = None;
    state.remote_preview_fraction = None;
    state.preview_active = false;
}

fn elapsed_millis(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn display_match(state: &AgentState) -> &'static str {
    let Some((selected, _)) = active_screen(state) else {
        return if state.screens.is_empty() {
            "no-screen"
        } else if state.settings.display_key.is_some() {
            "identity-mismatch-or-ambiguous"
        } else {
            "saved-id-missing"
        };
    };
    if state.remote_session.selected().is_some() {
        return "session-selection";
    }
    match state.settings.display_id.as_deref() {
        None => "layout",
        Some(saved)
            if resolve_display(saved, state.settings.display_key.as_deref(), &state.keys)
                != Some(selected.as_str()) =>
        {
            "temporary-single"
        }
        Some(_) if state.settings.display_key.is_some() => "hardware",
        Some(_) => "os-id",
    }
}

fn handoff_notice(state: &AgentState) -> Option<String> {
    if state.desktop_blocked {
        return Some("Desktop unavailable. Unlock Windows to restore cursor placement.".into());
    }
    if state.settings.display_id.is_some() && active_screen(state).is_none() {
        return Some("Saved display unavailable. Reconnect it or select a screen edge.".into());
    }
    if state.peer_connected {
        let peer = state.peer.as_ref()?.platform.display_name();
        match peer_readiness(state) {
            SwitchReadiness::DesktopUnavailable => {
                if state.settings.edge_paused || !state.settings.edge_enabled {
                    return Some("Edge switching paused. Use Switch USB to unlock Windows.".into());
                }
                return Some("Windows desktop unavailable. Cross the edge to switch USB without moving the pointer.".into());
            }
            SwitchReadiness::DisplayUnavailable => {
                return Some(format!(
                    "{peer} display unavailable. Check its display layout."
                ));
            }
            SwitchReadiness::Unavailable => {
                return Some(format!(
                    "{peer} is connected. Waiting for handoff readiness."
                ));
            }
            SwitchReadiness::ManualOnly => {
                return Some(format!("Edge switching paused on {peer}."));
            }
            SwitchReadiness::ManualAndEdge => {}
        }
    }
    if display_match(state) == "temporary-single" {
        return Some(
            "Using the only available display temporarily. Saved layout unchanged.".into(),
        );
    }
    None
}

fn blocked_readiness(paused: bool, enabled: bool) -> SwitchReadiness {
    if paused || !enabled {
        SwitchReadiness::ManualOnly
    } else {
        SwitchReadiness::DesktopUnavailable
    }
}

fn local_ready(state: &AgentState) -> SwitchReadiness {
    if state.uncertain {
        return SwitchReadiness::Unavailable;
    }
    if state.desktop_blocked {
        return blocked_readiness(state.settings.edge_paused, state.settings.edge_enabled);
    }
    if active_screen(state).is_none() {
        return SwitchReadiness::DisplayUnavailable;
    }

    SwitchReadiness::new(
        state.input.as_ref().is_some_and(InputService::is_running),
        state.settings.edge_paused,
    )
}

fn publish(snapshot: &Arc<Mutex<AgentSnapshot>>, state: &AgentState) {
    let compatible_peer_count = candidates(state).count();
    let monitor = state.display.as_ref().and_then(|display| {
        let identity = display.normalized_monitor_identity().ok()?;
        let suffix = identity
            .fingerprint
            .as_str()
            .chars()
            .rev()
            .take(8)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        Some(MonitorSummary {
            model: display
                .model_name
                .clone()
                .unwrap_or_else(|| "LG DualUp".into()),
            product_code: identity.product_code,
            fingerprint_suffix: suffix,
        })
    });
    let inputs = ReadinessInputs {
        permission_granted: state.input.as_ref().is_some_and(InputService::is_running),
        has_local_screen: !state.screens.is_empty(),
        peer_count: compatible_peer_count,
        peer_connected: state.peer_connected,
        layout_configured: state.settings.local_position.is_some()
            && active_screen(state).is_some(),
        peer_key_matches: state.peer_key_matches,
        can_control_usb: state.kvm_available,
        switch_outcome_uncertain: state.uncertain,
    };
    let attention = attention_reason(inputs);
    let peer = state.peer.as_ref().map(|peer| ComputerSummary {
        name: peer.computer_name.clone(),
        platform: peer.platform,
        position: state
            .peer_position
            .or_else(|| state.settings.local_position.map(PicturePosition::opposite)),
        usb_target: usb_target(peer.platform),
        connected: state.peer_connected,
    });
    let status_detail = status_detail(state, attention);
    let can_switch = manual_ready(state);
    *lock_snapshot(snapshot) = AgentSnapshot {
        local: ComputerSummary {
            name: computer_name(state.platform),
            platform: state.platform,
            position: state.settings.local_position,
            usb_target: usb_target(state.platform),
            connected: true,
        },
        peer,
        monitor,
        attention,
        status_detail,
        handoff_notice: handoff_notice(state),
        display_choices: state.screens.clone(),
        display_id: active_screen(state).map(|(id, _)| id.clone()),
        modifier: state.settings.handoff_modifier,
        has_peer_trust: state.trusted_peer.is_some(),
        pairing_pin: state
            .pairing
            .as_ref()
            .filter(|_| state.platform == PlatformKind::Macos)
            .map(|(pin, _)| pin.clone()),
        edge_paused: state.settings.edge_paused,
        launch_at_login: state.settings.launch_at_login,
        input_available: state.input.as_ref().is_some_and(InputService::is_running),
        shortcut_available: state.shortcut_available,
        kvm_available: state.kvm_available,
        kvm_target: state.kvm_target.clone(),
        compatible_peer_count,
        can_switch,
        preview_active: state.preview_active,
        overlay_preview: state
            .remote_preview_fraction
            .map(|edge_fraction| (edge_fraction, true))
            .or_else(|| {
                state
                    .local_preview_fraction
                    .map(|edge_fraction| (edge_fraction, false))
            })
            .and_then(|(edge_fraction, destination)| {
                Some(PreviewOverlay {
                    edge_fraction,
                    position: state.settings.local_position?,
                    display_bounds: active_screen(state)?.1,
                    destination,
                })
            }),
        last_action: state.last_action.clone(),
    };
}

fn status_detail(state: &AgentState, attention: Option<AttentionReason>) -> String {
    if let Some(error) = &state.permission_error {
        return error.clone();
    }

    if matches!(attention, Some(AttentionReason::Searching)) {
        return "Both agents will connect automatically when they find the same DualUp on this private LAN."
            .into();
    }
    if let Some(error) = &state.network_error {
        return error.clone();
    }
    if let Some(reason) = attention {
        return reason.message().into();
    }
    if state.settings.edge_paused {
        return "The shortcut and explicit switch remain available.".into();
    }
    "Move through the shared edge to hand off.".into()
}

const fn usb_target(platform: PlatformKind) -> &'static str {
    match platform {
        PlatformKind::Macos => "usb-c",
        PlatformKind::Windows => "usb-b",
    }
}

fn computer_name(platform: PlatformKind) -> String {
    #[cfg(target_os = "macos")]
    if platform == PlatformKind::Macos {
        static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        if let Some(name) = NAME.get_or_init(|| {
            let result = std::process::Command::new("/usr/sbin/scutil")
                .args(["--get", "ComputerName"])
                .output()
                .ok()?;
            if !result.status.success() {
                return None;
            }
            let name = String::from_utf8(result.stdout).ok()?.trim().to_owned();
            (!name.is_empty()).then_some(name)
        }) {
            return name.clone();
        }
    }
    ["COMPUTERNAME", "HOSTNAME"]
        .into_iter()
        .find_map(|name| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| format!("{} computer", platform.display_name()))
}

const fn position_name(position: PicturePosition) -> &'static str {
    match position {
        PicturePosition::Left => "left",
        PicturePosition::Right => "right",
        PicturePosition::Top => "top",
        PicturePosition::Bottom => "bottom",
    }
}

fn lock_snapshot(snapshot: &Arc<Mutex<AgentSnapshot>>) -> std::sync::MutexGuard<'_, AgentSnapshot> {
    snapshot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_lan_addresses_for_ipv4_listener() {
        let ips: [IpAddr; 3] = ["::1", "169.254.2.3", "192.168.1.2"].map(|s| s.parse().unwrap());
        assert_eq!(peer_addresses(&ips).collect::<Vec<_>>(), [ips[2], ips[1]]);
    }

    #[test]
    fn locked_windows_is_a_usb_only_destination_until_unlock() {
        use SwitchReadiness::*;
        assert_eq!(
            edge_target(PlatformKind::Windows, blocked_readiness(false, true)),
            Some(EdgeTarget::UsbOnly)
        );
        assert_eq!(
            edge_target(PlatformKind::Windows, ManualAndEdge),
            Some(EdgeTarget::Cursor)
        );
        assert_eq!(
            edge_target(PlatformKind::Macos, ManualAndEdge),
            Some(EdgeTarget::Cursor)
        );
        assert_eq!(edge_target(PlatformKind::Macos, DesktopUnavailable), None);
        for blocked in [
            Unavailable,
            DisplayUnavailable,
            ManualOnly,
            blocked_readiness(true, true),
            blocked_readiness(false, false),
        ] {
            assert_eq!(edge_target(PlatformKind::Windows, blocked), None);
        }
    }

    #[test]
    fn manual_switch_needs_trust_and_idle_verified_usb_only() {
        assert!(manual_allowed(true, true, false, false));
        assert!(!manual_allowed(false, true, false, false));
        assert!(!manual_allowed(true, false, false, false));
        assert!(!manual_allowed(true, true, true, false));
        assert!(!manual_allowed(true, true, false, true));
    }
    #[test]
    fn fixed_usb_wiring_never_depends_on_picture_position() {
        assert_eq!(usb_target(PlatformKind::Macos), "usb-c");
        assert_eq!(usb_target(PlatformKind::Windows), "usb-b");
    }

    #[test]
    fn status_title_includes_both_computers_when_ready() {
        let mut snapshot = AgentSnapshot::starting(PlatformKind::Windows);
        snapshot.attention = None;
        snapshot.local.name = "PC".into();
        snapshot.peer = Some(ComputerSummary {
            name: "Mac mini".into(),
            platform: PlatformKind::Macos,
            position: Some(PicturePosition::Top),
            usb_target: "usb-c",
            connected: true,
        });
        assert_eq!(snapshot.status_title(), "Ready — PC ↕ Mac mini");
    }

    #[test]
    fn copied_diagnostics_omit_computer_names_and_raw_status_errors() {
        let mut snapshot = AgentSnapshot::starting(PlatformKind::Windows);
        snapshot.local.name = "private-host-name".into();
        snapshot.status_detail = r"backend failed at C:\Users\Someone\secret".into();
        let diagnostics = snapshot.diagnostics_markdown();
        assert!(!diagnostics.contains("private-host-name"));
        assert!(!diagnostics.contains("Someone"));
        assert!(diagnostics.contains("Local platform: Windows"));
    }
}

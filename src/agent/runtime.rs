// SPDX-License-Identifier: GPL-3.0-only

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

use uuid::Uuid;

use crate::{config, core, error::Result, profile, transport};

use super::{
    PlatformKind,
    discovery::{DiscoveryEvent, DiscoveryService},
    handoff::{GestureConfig, HandoffAction, HandoffMachine, PointerSample},
    identity::{DisplayIdentity, LogicalBounds},
    key_store::{self, PeerTrust},
    noise::{
        AgentMessage, HandoffDirection, PeerHello, SecureTransport, StaticKeypair, TrustDecision,
        initiate, public_key_string, respond, verify_peer_trust,
    },
    pairing::{
        AGENT_PROTOCOL_VERSION, CandidateError, DUALUP_PROFILE_ID, PeerAdvertisement,
        select_unambiguous_candidate,
    },
    platform,
    platform_input::{InputEvent, InputService, PointerMotion, place_cursor},
    readiness::{AttentionReason, ReadinessInputs, attention_reason},
    settings::{self, GuiSettings, PicturePosition},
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
    pub normalized_x: f64,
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
            if self.attention.is_none() {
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
    SetLocalPosition(PicturePosition),
    SwapPosition,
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

struct AgentState {
    platform: PlatformKind,
    settings: GuiSettings,
    settings_path: std::path::PathBuf,
    keypair: StaticKeypair,
    instance_id: Uuid,
    display: Option<DisplayIdentity>,
    input: Option<InputService>,
    shortcut_available: bool,
    kvm_available: bool,
    kvm_target: Option<String>,
    uncertain: bool,
    permission_error: Option<String>,
    monitor_error: Option<String>,
    network_error: Option<String>,
    peers: HashMap<String, DiscoveredPeer>,
    peer: Option<PeerAdvertisement>,
    peer_connected: bool,
    peer_ready: bool,
    peer_position: Option<PicturePosition>,
    peer_key_matches: bool,
    last_action: Option<String>,
    secure: Option<SecureTransport<TcpStream>>,
    outbox: VecDeque<AgentMessage>,
    handoff: Option<HandoffMachine>,
    outgoing_handoff_id: Option<Uuid>,
    local_preview_x: Option<f64>,
    remote_preview_id: Option<Uuid>,
    remote_preview_x: Option<f64>,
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
    let startup_error = if settings.local_position.is_some() {
        startup::set_enabled(settings.launch_at_login)
            .err()
            .map(|error| error.to_string())
    } else {
        None
    };
    let keypair = key_store::load_or_create()?;
    let instance_id = keypair.instance_id();
    let display_result = platform::select_dualup();
    let (display, monitor_error) = match display_result {
        Ok(display) => (Some(display), None),
        Err(error) => (None, Some(error.to_string())),
    };
    let (kvm_available, kvm_target, kvm_error) = probe_kvm();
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

    let normalized = display
        .as_ref()
        .and_then(|display| display.normalized_monitor_identity().ok());
    let discovery = normalized.as_ref().map(|identity| {
        DiscoveryService::start(PeerAdvertisement {
            protocol_version: AGENT_PROTOCOL_VERSION,
            instance_id,
            computer_name: computer_name(platform_kind),
            platform: platform_kind,
            profile_id: DUALUP_PROFILE_ID.into(),
            monitor_fingerprint: identity.fingerprint.clone(),
            product_code: identity.product_code,
            port,
        })
    });
    let (discovery_service, discovery_rx, network_error) = match discovery {
        Some(Ok((service, events))) => (Some(service), Some(events), None),
        Some(Err(error)) => (None, None, Some(error.to_string())),
        None => (None, None, None),
    };
    let handoff = settings
        .local_position
        .map(|position| HandoffMachine::new(position, GestureConfig::default()));

    let mut state = AgentState {
        platform: platform_kind,
        settings,
        settings_path,
        keypair,
        instance_id,
        display,
        input,
        shortcut_available,
        kvm_available,
        kvm_target,
        uncertain: false,
        permission_error,
        monitor_error,
        network_error,
        peers: HashMap::new(),
        peer: None,
        peer_connected: false,
        peer_ready: false,
        peer_position: None,
        peer_key_matches: true,
        last_action: startup_error.or(kvm_error),
        secure: None,
        outbox: VecDeque::new(),
        handoff,
        outgoing_handoff_id: None,
        local_preview_x: None,
        remote_preview_id: None,
        remote_preview_x: None,
        preview_active: false,
        sequence: 0,
        started_at: Instant::now(),
        last_peer_heartbeat: None,
        last_connection_attempt: Instant::now() - CONNECTION_RETRY,
        last_peer_tick: Instant::now() - PEER_TICK,
    };

    publish(snapshot, &state);
    loop {
        if let Some(events) = &discovery_rx {
            drain_discovery(events, &mut state);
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
        maintain_connection(&listener, &mut state);
        publish(snapshot, &state);
        thread::sleep(Duration::from_millis(25));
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
            InputEvent::ShortcutRegistrationFailed(error) => {
                state.shortcut_available = false;
                state.last_action = Some(error);
            }
            InputEvent::ShortcutReleased => {
                if state.peer_connected && peer_ready_recent(state) && state.kvm_available {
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
    let Some(display) = state.display.as_ref() else {
        return;
    };
    let Some(position) = state.settings.local_position else {
        return;
    };
    let bounds = display.logical_bounds;
    let pointer_x = f64::from(motion.x);
    let pointer_y = f64::from(motion.y);
    let inside_display = pointer_x >= bounds.x
        && pointer_x <= bounds.x + bounds.width
        && pointer_y >= bounds.y
        && pointer_y <= bounds.y + bounds.height;
    let corner_safe = pointer_x >= bounds.x + GestureConfig::default().corner_guard
        && pointer_x <= bounds.x + bounds.width - GestureConfig::default().corner_guard;
    let (distance_from_shared_edge, outward_delta) = match position {
        PicturePosition::Top => (
            (bounds.y + bounds.height - pointer_y).max(0.0),
            f64::from(motion.delta_y),
        ),
        PicturePosition::Bottom => ((pointer_y - bounds.y).max(0.0), -f64::from(motion.delta_y)),
    };
    let ready = inside_display
        && corner_safe
        && state.settings.edge_enabled
        && !state.settings.edge_paused
        && state.peer_connected
        && peer_ready_recent(state)
        && local_ready(state);
    let sample = PointerSample {
        normalized_x: bounds.normalized_x(pointer_x),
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
        HandoffAction::ShowPreview { normalized_x } => {
            let handoff_id = Uuid::new_v4();
            state.outgoing_handoff_id = Some(handoff_id);
            state.local_preview_x = Some(normalized_x);
            state.preview_active = true;
            queue_preview(state, handoff_id, normalized_x, direction);
        }
        HandoffAction::UpdatePreview { normalized_x } => {
            state.local_preview_x = Some(normalized_x);
            if let Some(handoff_id) = state.outgoing_handoff_id {
                queue_preview(state, handoff_id, normalized_x, direction);
            }
        }
        HandoffAction::HidePreview => {
            if let Some(handoff_id) = state.outgoing_handoff_id.take() {
                state.outbox.retain(|message| {
                    !matches!(message, AgentMessage::Preview { handoff_id: queued, .. } if *queued == handoff_id)
                });
                state
                    .outbox
                    .push_back(AgentMessage::CancelPreview { handoff_id });
            }
            state.local_preview_x = None;
            state.preview_active = false;
        }
        HandoffAction::CommitRequested { normalized_x } => {
            state.local_preview_x = Some(normalized_x);
            if let Some(handoff_id) = state.outgoing_handoff_id {
                state.outbox.retain(|message| {
                    !matches!(message, AgentMessage::Preview { handoff_id: queued, .. } if *queued == handoff_id)
                });
                state.outbox.push_back(AgentMessage::PrepareHandoff {
                    handoff_id,
                    normalized_x,
                    direction,
                });
            } else {
                reset_handoff(state);
            }
        }
    }
}

fn queue_preview(
    state: &mut AgentState,
    handoff_id: Uuid,
    normalized_x: f64,
    direction: HandoffDirection,
) {
    if let Some(AgentMessage::Preview {
        normalized_x: queued_x,
        ..
    }) = state.outbox.iter_mut().rev().find(|message| {
        matches!(message, AgentMessage::Preview { handoff_id: queued, .. } if *queued == handoff_id)
    }) {
        *queued_x = normalized_x;
        return;
    }
    state.outbox.push_back(AgentMessage::Preview {
        handoff_id,
        normalized_x,
        direction,
    });
}

fn handle_command(command: AgentCommand, state: &mut AgentState) -> Result<bool> {
    match command {
        AgentCommand::SetLocalPosition(position) => {
            state.settings.local_position = Some(position);
            settings::save(&state.settings, &state.settings_path)?;
            if let Err(error) = startup::set_enabled(state.settings.launch_at_login) {
                state.last_action = Some(format!("Could not update launch at login: {error}"));
            }
            state.handoff = Some(HandoffMachine::new(position, GestureConfig::default()));
            if state
                .last_action
                .as_deref()
                .is_none_or(|action| !action.starts_with("Could not update launch at login"))
            {
                state.last_action = Some(format!(
                    "{} is now the {} picture",
                    computer_name(state.platform),
                    position_name(position)
                ));
            }
        }
        AgentCommand::SwapPosition => {
            let completing_setup = state.settings.local_position.is_none();
            if state.settings.local_position.is_none() {
                state.settings.local_position = Some(PicturePosition::Top);
            } else {
                state.settings.swap_position();
            }
            settings::save(&state.settings, &state.settings_path)?;
            if completing_setup
                && let Err(error) = startup::set_enabled(state.settings.launch_at_login)
            {
                state.last_action = Some(format!("Could not update launch at login: {error}"));
            }
            state.handoff = state
                .settings
                .local_position
                .map(|position| HandoffMachine::new(position, GestureConfig::default()));
            if state
                .last_action
                .as_deref()
                .is_none_or(|action| !action.starts_with("Could not update launch at login"))
            {
                state.last_action = Some("Top and bottom pictures swapped".into());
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
            if state.peer_connected && peer_ready_recent(state) && state.kvm_available {
                switch_to_peer(state);
            } else {
                state.last_action =
                    Some("Switch blocked because the paired computer is not ready".into());
            }
        }
        AgentCommand::ResetPeerTrust => {
            key_store::reset_peer_trust()?;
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

fn choose_peer(state: &mut AgentState) {
    let Some(identity) = state
        .display
        .as_ref()
        .and_then(|display| display.normalized_monitor_identity().ok())
    else {
        state.peer = None;
        return;
    };
    let candidates: Vec<_> = state
        .peers
        .values()
        .map(|peer| peer.advertisement.clone())
        .collect();
    match select_unambiguous_candidate(
        state.instance_id,
        state.platform,
        &identity.fingerprint,
        &candidates,
    ) {
        Ok(peer) => {
            if state.peer.as_ref().map(|old| old.instance_id) != Some(peer.instance_id) {
                state.secure = None;
                state.peer_connected = false;
                state.peer_ready = false;
                state.peer_position = None;
                reset_handoff(state);
            }
            state.peer = Some(peer.clone());
        }
        Err(CandidateError::NotFound | CandidateError::Ambiguous) => {
            state.peer = None;
            state.secure = None;
            state.peer_connected = false;
            state.peer_ready = false;
            state.peer_position = None;
            reset_handoff(state);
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

    if state.secure.is_some() && state.last_peer_tick.elapsed() >= PEER_TICK {
        state.last_peer_tick = Instant::now();
        let result = exchange_peer_message(state);
        if let Err(error) = result {
            state.network_error = Some(error.to_string());
            state.secure = None;
            state.peer_connected = false;
            state.peer_ready = false;
            reset_handoff(state);
        }
    }
}

fn establish_connection(listener: &TcpListener, state: &mut AgentState) -> Result<()> {
    let Some(peer) = state.peer.clone() else {
        return Ok(());
    };
    let local_is_initiator = state.instance_id.as_bytes() < peer.instance_id.as_bytes();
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

    let identity = state
        .display
        .as_ref()
        .and_then(|display| display.normalized_monitor_identity().ok())
        .ok_or_else(|| {
            crate::error::AppError::Protocol("local monitor identity became unavailable".into())
        })?;
    let hello = PeerHello::new(
        state.instance_id,
        state.platform,
        identity.fingerprint.clone(),
    );
    let secure = if local_is_initiator {
        initiate(stream, &state.keypair, &hello)?
    } else {
        respond(stream, &state.keypair, &hello)?
    };
    secure
        .remote_hello()
        .validate_for(state.platform, &identity.fingerprint)?;
    if secure.remote_hello().instance_id != peer.instance_id {
        return Err(crate::error::AppError::Protocol(
            "authenticated peer did not match the selected discovery record".into(),
        ));
    }
    let saved = key_store::load_peer_trust()?;
    match verify_peer_trust(peer.instance_id, secure.remote_public_key(), saved.as_ref()) {
        Ok(TrustDecision::FirstContact) => key_store::save_peer_trust(&PeerTrust {
            instance_id: peer.instance_id,
            public_key: public_key_string(secure.remote_public_key()),
        })?,
        Ok(TrustDecision::Trusted) => {}
        Err(error) => {
            state.peer_key_matches = false;
            return Err(error);
        }
    }
    state.peer_key_matches = true;
    state.peer_connected = true;
    state.network_error = None;
    state.secure = Some(secure);
    state.last_peer_tick = Instant::now() - PEER_TICK;
    Ok(())
}

fn connect_any(addresses: &[IpAddr], port: u16) -> Result<TcpStream> {
    let mut last_error = None;
    for address in addresses {
        let socket = SocketAddr::new(*address, port);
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
    state.sequence = state.sequence.wrapping_add(1);
    let outgoing = state.outbox.pop_front().unwrap_or(AgentMessage::Heartbeat {
        ready: local_ready(state),
        position: state.settings.local_position,
        sequence: state.sequence,
    });
    let secure = state
        .secure
        .as_mut()
        .ok_or_else(|| crate::error::AppError::Transport("peer session is not connected".into()))?;
    secure.send(&outgoing)?;
    let incoming = secure.receive()?;
    handle_peer_message(state, incoming)
}

fn handle_peer_message(state: &mut AgentState, message: AgentMessage) -> Result<()> {
    match message {
        AgentMessage::Heartbeat {
            ready, position, ..
        } => {
            state.peer_ready = ready;
            state.last_peer_heartbeat = Some(Instant::now());
            state.peer_position = position;
            if let Some(peer_position) = position
                && (state.settings.local_position.is_none()
                    || state.settings.local_position == Some(peer_position))
            {
                state.settings.local_position = Some(peer_position.opposite());
                settings::save(&state.settings, &state.settings_path)?;
                state.handoff = state
                    .settings
                    .local_position
                    .map(|position| HandoffMachine::new(position, GestureConfig::default()));
            }
        }
        AgentMessage::Preview {
            handoff_id,
            normalized_x,
            direction,
        } => {
            validate_destination_handoff(state, direction)?;
            state.remote_preview_id = Some(handoff_id);
            state.remote_preview_x = Some(normalized_x);
            state.preview_active = true;
            state.last_action = Some(format!(
                "Previewing handoff at {}%",
                (normalized_x * 100.0).round()
            ));
        }
        AgentMessage::CancelPreview { handoff_id } => {
            if state.remote_preview_id == Some(handoff_id) {
                state.remote_preview_id = None;
                state.remote_preview_x = None;
                state.preview_active = false;
            }
        }
        AgentMessage::PrepareHandoff {
            handoff_id,
            normalized_x,
            direction,
        } => {
            validate_destination_handoff(state, direction)?;
            let display = state.display.as_ref().ok_or_else(|| {
                crate::error::AppError::Protocol(
                    "destination display became unavailable during handoff".into(),
                )
            })?;
            let position = state.settings.local_position.ok_or_else(|| {
                crate::error::AppError::Protocol(
                    "destination picture position is not configured".into(),
                )
            })?;
            place_cursor(display.logical_bounds, position, normalized_x, 8.0)?;
            state.remote_preview_id = Some(handoff_id);
            state.remote_preview_x = Some(normalized_x);
            state.preview_active = true;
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
            let (changed, uncertain, error) = perform_switch_to_peer(state);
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
            state.local_preview_x = None;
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
            state.remote_preview_id = None;
            state.remote_preview_x = None;
            state.preview_active = false;
            state.uncertain = uncertain;
            state.last_action = Some(error.unwrap_or_else(|| {
                if changed {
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

fn switch_to_peer(state: &mut AgentState) {
    let _ = perform_switch_to_peer(state);
}

fn perform_switch_to_peer(state: &mut AgentState) -> (bool, bool, Option<String>) {
    let Some(peer) = state.peer.clone() else {
        return (false, false, Some("paired computer disappeared".into()));
    };
    match guarded_switch(usb_target(peer.platform)) {
        Ok(outcome) => {
            state.kvm_target = Some(outcome.target.clone());
            state.last_action = Some(if outcome.changed {
                format!("Switch request sent to {}", peer.computer_name)
            } else {
                format!("{} already owns the KVM", peer.computer_name)
            });
            state.uncertain = false;
            (outcome.changed, false, None)
        }
        Err(error) => {
            let message = error.to_string();
            state.uncertain = message.contains("indeterminate");
            state.last_action = Some(message.clone());
            state.kvm_available = false;
            (false, state.uncertain, Some(message))
        }
    }
}

fn validate_destination_handoff(state: &AgentState, direction: HandoffDirection) -> Result<()> {
    if !local_ready(state) || !peer_ready_recent(state) {
        return Err(crate::error::AppError::Protocol(
            "destination is not ready for a pointer handoff".into(),
        ));
    }
    let expected = match state.settings.local_position {
        Some(PicturePosition::Top) => HandoffDirection::BottomToTop,
        Some(PicturePosition::Bottom) => HandoffDirection::TopToBottom,
        None => {
            return Err(crate::error::AppError::Protocol(
                "destination picture position is not configured".into(),
            ));
        }
    };
    if direction != expected {
        return Err(crate::error::AppError::Protocol(
            "handoff direction does not match the shared-edge layout".into(),
        ));
    }
    Ok(())
}

fn peer_ready_recent(state: &AgentState) -> bool {
    state.peer_ready
        && state
            .last_peer_heartbeat
            .is_some_and(|heartbeat| heartbeat.elapsed() <= PEER_HEALTH_TIMEOUT)
}

fn reset_handoff(state: &mut AgentState) {
    if let Some(machine) = state.handoff.as_mut() {
        machine.reset();
    }
    state.outbox.clear();
    state.outgoing_handoff_id = None;
    state.local_preview_x = None;
    state.remote_preview_id = None;
    state.remote_preview_x = None;
    state.preview_active = false;
}

fn elapsed_millis(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn probe_kvm() -> (bool, Option<String>, Option<String>) {
    match read_kvm() {
        Ok(target) => (true, Some(target), None),
        Err(error) => (false, None, Some(error.to_string())),
    }
}

fn read_kvm() -> Result<String> {
    let profiles = profile::built_in_profiles()?;
    let selected = profile::select(&profiles, None)?;
    let (config, _) = config::load(None)?;
    let platform = transport::platform_transport()?;
    let (_, mut handle) = platform.open(selected, &config.device)?;
    Ok(core::read_state(handle.as_mut(), selected)?.target)
}

fn guarded_switch(target: &str) -> Result<core::SwitchOutcome> {
    let profiles = profile::built_in_profiles()?;
    let selected = profile::select(&profiles, None)?;
    let (config, _) = config::load(None)?;
    let platform = transport::platform_transport()?;
    let (_, mut handle) = platform.open(selected, &config.device)?;
    core::switch(handle.as_mut(), selected, target)
}

fn local_ready(state: &AgentState) -> bool {
    state.display.is_some()
        && state
            .display
            .as_ref()
            .is_some_and(DisplayIdentity::corroborates_vertical_pbp)
        && state.input.is_some()
        && state.kvm_available
        && state.settings.local_position.is_some()
        && !state.uncertain
}

fn publish(snapshot: &Arc<Mutex<AgentSnapshot>>, state: &AgentState) {
    let normalized = state
        .display
        .as_ref()
        .and_then(|display| display.normalized_monitor_identity().ok());
    let compatible_peer_count = normalized.as_ref().map_or(0, |identity| {
        state
            .peers
            .values()
            .filter(|peer| {
                peer.advertisement.instance_id != state.instance_id
                    && peer.advertisement.protocol_version == AGENT_PROTOCOL_VERSION
                    && state.platform.is_opposite(peer.advertisement.platform)
                    && peer.advertisement.profile_id == DUALUP_PROFILE_ID
                    && peer.advertisement.monitor_fingerprint == identity.fingerprint
            })
            .count()
    });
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
    let pbp = state
        .display
        .as_ref()
        .is_some_and(DisplayIdentity::corroborates_vertical_pbp);
    let inputs = ReadinessInputs {
        permission_granted: state.input.is_some(),
        monitor_identified: state.display.is_some(),
        serial_available: normalized.is_some(),
        pbp_corroborated: pbp,
        peer_count: compatible_peer_count,
        peer_connected: state.peer_connected,
        monitor_matches: state.peer.is_some(),
        layout_configured: state.settings.local_position.is_some(),
        peer_key_matches: state.peer_key_matches,
        kvm_available: state.kvm_available,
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
    let can_switch = attention.is_none() && peer_ready_recent(state);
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
            .remote_preview_x
            .map(|normalized_x| (normalized_x, true))
            .or_else(|| {
                state
                    .local_preview_x
                    .map(|normalized_x| (normalized_x, false))
            })
            .and_then(|(normalized_x, destination)| {
                Some(PreviewOverlay {
                    normalized_x,
                    position: state.settings.local_position?,
                    display_bounds: state.display.as_ref()?.logical_bounds,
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
    if let Some(error) = &state.monitor_error {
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
    "Hold Ctrl, push through the shared edge, then release Ctrl to hand off.".into()
}

const fn usb_target(platform: PlatformKind) -> &'static str {
    match platform {
        PlatformKind::Macos => "usb-c",
        PlatformKind::Windows => "usb-b",
    }
}

fn computer_name(platform: PlatformKind) -> String {
    let candidates = match platform {
        PlatformKind::Macos => ["COMPUTERNAME", "HOSTNAME"],
        PlatformKind::Windows => ["COMPUTERNAME", "HOSTNAME"],
    };
    candidates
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

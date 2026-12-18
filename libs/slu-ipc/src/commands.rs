use std::path::PathBuf;

use seelen_core::resource::ResourceKind;
use serde::{Deserialize, Serialize};

// ===== Execution mode =====

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandExecutionMode {
    Direct,
    MainInstance,
}

pub trait SluCliCommand {
    fn execution_mode(&self) -> CommandExecutionMode {
        CommandExecutionMode::MainInstance
    }
}

// ===== Top-level =====

/// NAI OS Command Line Interface
#[derive(Debug, clap::Parser)]
#[command(version, name = "nai-os-cli")]
pub struct AppCli {
    /// Prints some extra information on the console.
    #[arg(long, default_value_t)]
    pub verbose: bool,
    /// Renders command output as raw json (otherwise pretty human layout).
    #[arg(long, default_value_t)]
    pub json: bool,
    /// Boot pipeline flight recorder of the queried instance.
    #[arg(long)]
    pub boot: bool,
    /// Instance count of the queried session.
    #[arg(long)]
    pub instances: bool,
    #[command(subcommand)]
    pub command: Option<AppCommand>,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum AppCommand {
    /// Opens the NAI OS settings gui.
    Settings,
    VirtualDesk(VirtualDesktopCli),
    Debugger(DebuggerCli),
    WindowManager(WindowManagerCli),
    Popup(PopupsCli),
    Weg(WegCli),
    Widget(WidgetCli),
    Resource(ResourceManagerCli),
    Art(ArtCli),
    TaskSwitcher(TaskSwitcherClient),
    Wallpaper(WallpaperCli),
    /// Toggle the global shortcuts pause state
    ToggleShortcutsPause,
    /// Gracefully closes NAI OS.
    Quit,
    /// Restarts NAI OS.
    Restart,
    /// System tray semantic API
    Tray(TrayCli),
    /// Runtime provenance / instance diagnostics
    Runtime(RuntimeCli),
    /// NAI semantic desktop kernel surface
    Nai(NaiCli),
    /// Modular split-package management and seamless updates
    Package(PackageCli),
}

impl SluCliCommand for AppCommand {
    fn execution_mode(&self) -> CommandExecutionMode {
        match self {
            AppCommand::Art(_) => CommandExecutionMode::Direct,
            AppCommand::Resource(r) => r.execution_mode(),
            _ => CommandExecutionMode::MainInstance,
        }
    }
}

// ===== Runtime =====

/// Runtime diagnostics
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct RuntimeCli {
    #[command(subcommand)]
    pub subcommand: RuntimeCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum RuntimeCommand {
    /// GUI PID, service PID, session id, mutex ownership, HTTP port owner
    Instance,
    /// Build provenance: git sha, profile, tauri mode, bundle hashes
    Provenance,
}

// ===== Debugger =====

/// Debugger cli
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct DebuggerCli {
    #[command(subcommand)]
    pub subcommand: DebuggerSubCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum DebuggerSubCommand {
    /// Toggles the tracing of window events
    ToggleWinEvents,
}

// ===== Art =====

#[derive(Debug, Clone, Copy, Serialize, Deserialize, clap::ValueEnum)]
pub enum ArtVariant {
    NaiLogo,
    NaiLogoSmall,
}

#[derive(Debug, Clone, Serialize, Deserialize, clap::Args)]
pub struct ArtCli {
    pub variant: ArtVariant,
}

// ===== Resource =====

/// Manage the NAI OS Resources.
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct ResourceManagerCli {
    #[command(subcommand)]
    pub subcommand: ResourceSubCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum ResourceSubCommand {
    /// loads a widget into the internal registry
    Load {
        kind: ClapResourceKind,
        path: PathBuf,
    },
    /// deletes the widget from internal registry
    Unload {
        kind: ClapResourceKind,
        path: PathBuf,
    },
    /// Bundles a widget into a single file to be shared.
    ///
    /// Exported file will be at the same location as the passed path
    /// with a filename `export_{date}.yml`.
    Bundle {
        kind: ClapResourceKind,
        path: PathBuf,
    },
    /// Translates a resource text file to all the supported languages by NAI OS
    /// this file should contain the source language key and value in order to be translated.
    ///
    /// Example:
    /// ```yaml
    /// # The file will be completed with the rest of the supported languages
    /// en: Some text to be translated
    /// ```
    Translate {
        /// The file to be translated
        path: PathBuf,
        /// The source language of the file, by default `en`
        source_lang: Option<String>,
    },
}

impl SluCliCommand for ResourceSubCommand {
    fn execution_mode(&self) -> CommandExecutionMode {
        match self {
            ResourceSubCommand::Bundle { .. } => CommandExecutionMode::Direct,
            ResourceSubCommand::Translate { .. } => CommandExecutionMode::Direct,
            ResourceSubCommand::Load { .. } | ResourceSubCommand::Unload { .. } => {
                CommandExecutionMode::MainInstance
            }
        }
    }
}

impl SluCliCommand for ResourceManagerCli {
    fn execution_mode(&self) -> CommandExecutionMode {
        self.subcommand.execution_mode()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, clap::ValueEnum)]
pub enum ClapResourceKind {
    Theme,
    Widget,
    Plugin,
    IconPack,
    Wallpaper,
    SoundPack,
}

impl From<ClapResourceKind> for ResourceKind {
    fn from(value: ClapResourceKind) -> Self {
        match value {
            ClapResourceKind::Theme => ResourceKind::Theme,
            ClapResourceKind::IconPack => ResourceKind::IconPack,
            ClapResourceKind::Widget => ResourceKind::Widget,
            ClapResourceKind::Plugin => ResourceKind::Plugin,
            ClapResourceKind::Wallpaper => ResourceKind::Wallpaper,
            ClapResourceKind::SoundPack => ResourceKind::SoundPack,
        }
    }
}

// ===== VirtualDesktop =====

/// Manage the NAI OS Window Manager.
#[derive(Debug, Serialize, Deserialize, clap::Args)]
#[command(alias = "vd")]
pub struct VirtualDesktopCli {
    #[command(subcommand)]
    pub subcommand: VdCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum VdCommand {
    /// Switch to a neighbor workspace
    SwitchTo { direction: DirectionOrIndex },
    /// Send the active window to a neighbor workspace
    SendTo { direction: DirectionOrIndex },
    /// Move to a neighbor workspace and switch to it
    MoveTo { direction: DirectionOrIndex },
    /// Create a new workspace column
    CreateNewWorkspace,
    /// Create a new workspace row
    CreateNewWorkspaceRow,
    /// Destroy the current workspace column or row if there is only one column
    DestroyCurrentWorkspace,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum DirectionOrIndex {
    Direction(Direction),
    Index(usize),
}

impl std::str::FromStr for DirectionOrIndex {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if let Ok(n) = s.parse::<usize>() {
            Ok(Self::Index(n))
        } else {
            Ok(match s.to_lowercase().as_str() {
                "left" => Self::Direction(Direction::Left),
                "right" => Self::Direction(Direction::Right),
                "up" => Self::Direction(Direction::Up),
                "down" => Self::Direction(Direction::Down),
                _ => return Err("Invalid direction or index".to_string()),
            })
        }
    }
}

// ===== Widget =====

#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct WidgetCli {
    #[command(subcommand)]
    pub command: WidgetCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum WidgetCommand {
    /// Triggers a widget
    Trigger {
        /// widget id (e.g. @seelen/weg-preview)
        widget_id: String,
        /// optional JSON object merged as `customArgs` (e.g. t0Date, hwnds)
        args: Option<String>,
    },
    /// Triggers a widget with a raw typed `WidgetTriggerPayload` JSON, preserving
    /// top-level fields (`desiredPosition`, `alignX`, `alignY`, `customArgs`)
    /// instead of flattening everything into `customArgs`. Diagnostics/acceptance
    /// use this to reproduce the exact production trigger payload.
    TriggerRaw {
        /// full `WidgetTriggerPayload` JSON (camelCase), e.g.
        /// {"id":"@seelen/weg-preview","desiredPosition":{"x":100,"y":200},"customArgs":{...}}
        payload: String,
    },
    /// List all widget instances with status, HWND and monitor/instance ids
    List,
    /// Print the boot pipeline flight recorder (all pods or one widget)
    Boot {
        /// widget id (e.g. @seelen/weg); omit for the global overview
        widget_id: Option<String>,
    },
    /// Open DevTools for a widget (by widget id)
    Devtools {
        /// widget id (e.g. @seelen/weg)
        widget_id: String,
    },
}

// ===== NAI semantic kernel =====

/// NAI OS semantic desktop commands
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct NaiCli {
    #[command(subcommand)]
    pub subcommand: NaiCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum NaiCommand {
    /// Snapshot of the semantic desktop graph (windows, workspaces, monitors)
    Graph,
    /// Capability registry (id, risk, provider, latency class)
    Capabilities,
    /// One capability descriptor
    CapabilityShow {
        id: String,
    },
    /// Capability health snapshot
    CapabilitiesHealth,
    /// Activate an object by logical identity or alias
    Activate {
        /// identification token
        identification: String,
    },
    /// Undo the last reversible NAI action
    Undo,
    /// Flight-recorder trace
    Trace,
    /// NAI app registry (launcher table: browser, mail, office, voice, ...)
    Apps,
    /// Launch one registry entry by id or name
    Launch {
        /// app id (e.g. email) or displayed name (e.g. "NAI E-Mail")
        name: String,
    },
    /// JSON store catalog (schema + curated entries)
    Catalog,
    /// One catalog entry by id
    CatalogEntry {
        /// stable catalog id
        id: String,
    },
    /// Install one catalog entry through its executor
    Install {
        /// stable catalog id
        id: String,
    },
    /// Update one installed catalog entry
    Update {
        /// stable catalog id
        id: String,
    },
    /// Uninstall one catalog entry
    Uninstall {
        /// stable catalog id
        id: String,
    },
    /// Independent install-state detection for one catalog entry
    AppStatus {
        /// stable catalog id
        id: String,
    },
    /// Recent package-manager jobs (newest first, with lifecycle state)
    Jobs,
    /// Cancel one package job by numeric id
    Cancel {
        /// job id as reported by the install/update/uninstall result
        job_id: u64,
    },
    /// Agentic Apps Enhancer: discover install candidates for one app
    AgenticDiscover {
        /// stable agentic app id (e.g. freecad, comfyui, blender)
        app_id: String,
        /// optional user path to validate against the manifest markers
        path: Option<String>,
    },
    /// Agentic Apps Enhancer: inspect one install root (version, running state)
    AgenticInspect {
        /// stable agentic app id
        app_id: String,
        /// validated install root (from agentic-discover)
        path: String,
    },
    /// Agentic Apps Enhancer: deterministic package-manager update check
    AgenticCheckUpdate {
        /// stable agentic app id
        app_id: String,
    },
    /// Agentic Apps Enhancer: desired-state reconcile (API → MCP → skills)
    AgenticReconcile {
        /// stable agentic app id
        app_id: String,
        /// validated install root (from agentic-discover)
        path: String,
        /// expose the app API on 0.0.0.0 (local network)
        #[clap(long)]
        listen_all: bool,
    },
    /// Agentic Apps Enhancer: verify every layer and persist the instance record
    AgenticProbe {
        /// stable agentic app id
        app_id: String,
    },
    /// Agentic Apps Enhancer: generate the machine contract (json) + markdown
    AgenticHandoff {
        /// stable agentic app id
        app_id: String,
    },
    /// Canonical agentic instance record for one app
    AgenticInstance {
        /// stable agentic app id
        app_id: String,
    },
    /// Agentic install queue snapshot (active + history jobs)
    AgenticQueueList,
    /// Enqueue an agentic install pipeline (full = app + providers + handoff)
    AgenticQueueEnqueue {
        /// stable agentic app id
        app_id: String,
        /// scope: full (default) or combo (providers + handoff on installed app)
        scope: Option<String>,
    },
    /// Cancel one agentic queue job by numeric id
    AgenticQueueCancel {
        /// job id from the enqueue receipt / queue list
        job_id: u64,
    },
    /// Clear the persisted agentic install-queue history (Settings surface)
    AgenticQueueClearHistory,
    /// Agentic Apps Enhancer: canonical record (`nai.agentic-record/v1`)
    AgenticRecord {
        /// stable agentic app id
        app_id: String,
    },
    /// Agentic Apps Enhancer: generate + run the handoff through N-Pilot
    AgenticRunHandoff {
        /// stable agentic app id
        app_id: String,
    },
    /// Dictation: target captured at N-Pilot activation (or last external focus)
    DictationTarget,
    /// Dictation: lease the exact destination for one take (scripted verification)
    DictationClaim,
    /// Dictation: drop an unused take lease
    DictationRelease,
    /// Dictation: insert text into the take lease (or the activation target)
    DictationDeliver {
        /// transcript to insert
        text: String,
        /// smart (default) | always | never
        #[arg(long)]
        submit_mode: Option<String>,
    },
    /// Open NAI OS settings on a route (e.g. /, /general, /widget)
    OpenSettings {
        /// settings route path
        route: String,
    },
    /// PWA providers in priority order (NAI Browser first, no silent fallback)
    PwaProviders,
    /// Installed PWAs with stable app identity (provider registry)
    PwaApps,
    /// Full PWA status for one catalog id
    PwaStatus {
        /// stable catalog id (e.g. v271)
        id: String,
    },
    /// Install a catalog PWA through the primary provider (trusted only)
    PwaInstall {
        /// stable catalog id (e.g. v271)
        id: String,
    },
    /// Launch an installed catalog PWA in its own app window
    PwaLaunch {
        /// stable catalog id (e.g. v271)
        id: String,
    },
    /// Uninstall a catalog PWA through the provider pipeline
    PwaUninstall {
        /// stable catalog id (e.g. v271)
        id: String,
    },
    /// Force-refresh the provider table + inventory
    PwaRefresh,
    /// Activities (persistent cognitive environments)
    Activities,
    /// Switch / focus an activity's live windows
    ActivitySwitch {
        id: String,
    },
    /// Snapshot the current desktop into a new activity
    ActivityCreate {
        name: Option<String>,
    },
    /// Detect local AI agents
    Agents,
    /// YouTube playlists for the signed-in account
    YoutubePlaylists,
    /// Experimental Cast bridge status
    CastStatus,
    /// Discovered Cast devices via external Cast bridge
    CastDevices,
    /// Cast a YouTube/Shorts intent through external Cast bridge
    CastMedia {
        device_id: String,
        intent: serde_json::Value,
    },
    CastPause {
        session_id: String,
    },
    CastResume {
        session_id: String,
    },
    CastStop {
        session_id: String,
    },
    /// NAI launcher / media preferences
    Prefs,
    /// Context Capsules
    Capsules,
    /// Multimodal model gateway contract (models + capability metadata)
    GatewayModels,
    /// Qdrant-backed semantic search with offline cosine fallback
    SemanticSearch {
        /// query text
        query: String,
        /// result count
        limit: Option<usize>,
    },
    /// Shorts candidate search (YouTube Data API)
    ShortsSearch {
        /// query text
        query: String,
        /// result count
        limit: Option<usize>,
    },
    /// Enqueue a Shorts candidate with queue reason
    ShortsEnqueue {
        /// video id
        video_id: String,
        /// queue reason / provenance
        reason: Option<String>,
    },
    /// Next item of the vertical queue
    ShortsNext,
    /// Full queue state
    ShortsQueue,
    /// PiP shell-object contract
    PipContract,
    /// Mastodon home timeline
    SocialTimeline {
        /// result count
        limit: Option<usize>,
    },
    /// Mastodon notifications
    SocialNotifications {
        /// result count
        limit: Option<usize>,
    },
    /// Mastodon local (public) timeline
    SocialLocal {
        /// result count
        limit: Option<usize>,
    },
    /// Compose a Mastodon status
    SocialCompose {
        /// status text
        status: String,
    },
    /// v271 agentic chat with typed context
    V271Chat {
        /// prompt text
        prompt: String,
    },
    /// Upsert one semantic vector (mirrored to the offline snapshot)
    SemanticUpsert {
        /// logical id
        id: String,
        /// vector components
        vector: Vec<f32>,
    },
    /// Hardware + AI-residency telemetry sample (CPU/RAM/NPU/iGPU/dGPU/models)
    Telemetry,
    /// S7 HERO live probe: run one real desktop observe() capture, then publish a
    /// canned proactive opening so the flyout visibly fires on the desktop. This is
    /// the "did Hero actually work end-to-end?" verification.
    HeroProbe,
    /// N-Pilot gateway↔sidecar pipe-interface telemetry snapshot (frames in/out,
    /// errors, in-flight, turn latency) surfaced by `npilot_agent::telemetry`.
    PipeTelemetry,
    /// Infra Observatory SSH targets
    InfraTargets,
    /// Cached or freshly collected infra snapshot
    InfraSnapshot {
        target_id: String,
    },
    /// Force a remote probe refresh
    InfraRefresh {
        target_id: String,
    },
    /// Live / stale / offline status for one target
    InfraStatus {
        target_id: String,
    },
    /// Generate a redacted AI investigation prompt
    InfraPrompt {
        target_id: String,
        entity_id: String,
    },
    /// Fast/slow collector layer refresh
    InfraLayer {
        target_id: String,
        mode: String,
    },
    /// SSH ControlMaster reuse proof
    InfraTransport {
        target_id: String,
    },
    /// Voice PE detection + product/offer status snapshot
    VoicePeStatus,
    /// mDNS discovery of unconfigured Voice PE devices (LAN scan)
    VoicePeDiscover,
    /// Configure a discovered / manually entered Voice PE device
    VoicePeConfigure {
        /// json config: { name, host, port, model?, service? }
        config: String,
    },
    /// Forget the configured Voice PE device
    VoicePeForget,
    /// Build the Alza affiliate deep link for a product (explicit click only)
    VoicePeAffiliateLink {
        /// product id (e.g. home-assistant-voice-pe)
        product_id: String,
        /// json context: { source?, campaign?, surface? }
        context: Option<String>,
    },
    /// Proxy one live Voice PE operation to the external Cast contract
    /// (tdb/1 voice-pe/v1): announce/play/pause/resume/stop/volume/mute/led/
    /// calibrate/mirror/restart
    VoicePeAction {
        /// contract operation name
        action: String,
        /// device key (name / friendly name / MAC / host; empty = single)
        device: String,
        /// json body merged into { device, ... }
        body: Option<String>,
    },
}

// ===== Popups =====

/// Manage the NAI OS Popups.
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct PopupsCli {
    #[command(subcommand)]
    pub subcommand: PopupsCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum PopupsCommand {
    Create {
        /// json config
        config: String,
    },
    Update {
        /// id
        id: String,
        /// json config
        config: String,
    },
    Close {
        /// id
        id: String,
    },
    #[command(hide = true)]
    InternalSetShortcut { json: String },
}

// ===== Weg =====

/// NAI OS's dock commands
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct WegCli {
    #[command(subcommand)]
    pub subcommand: WegCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum WegCommand {
    /// Set foreground to the application which is idx-nth on the weg. If it is not started, then starts it.
    ForegroundOrRunApp {
        /// Which index should be started on weg.
        index: usize,
    },
    /// List all managed windows with stable ids
    Windows,
    /// List grouped applications with window counts
    Apps,
    /// Get one window by runtime id, logical identity, alias or title
    Get {
        /// identification token
        identification: String,
    },
    /// Fuzzy-match windows by identity / title / alias
    Find {
        /// search query
        query: String,
    },
    /// Focus a window
    Focus {
        /// identification token
        identification: String,
    },
    /// Focus and maximize a window atomically
    #[command(alias = "fm")]
    FocusMaximize {
        /// identification token
        identification: String,
    },
    /// Maximize a window
    Maximize {
        /// identification token
        identification: String,
    },
    /// Restore a window from maximized
    Restore {
        /// identification token
        identification: String,
    },
    /// Minimize a window
    Minimize {
        /// identification token
        identification: String,
    },
    /// Close a window
    Close {
        /// identification token
        identification: String,
    },
    /// Move a window to the n-th monitor (0 based)
    MoveToMonitor {
        /// identification token
        identification: String,
        /// monitor index
        monitor: u32,
    },
    /// List the manual order of an application group
    OrderList {
        /// application key
        app: String,
    },
    /// Move an identity to a position inside the manual order
    OrderMove {
        /// application key
        app: String,
        /// logical identity / alias / title
        identity: String,
        /// target position
        to: usize,
    },
    /// Recently focused windows
    Recent {
        /// max entries
        limit: Option<u32>,
    },
    /// Unified runtime state in camelCase: version, nextId, latency stats,
    /// focused / monitored / monitors and perMonitor[] grouped by index
    State,
    /// Latency metrics of the control plane (p50/p95/p99/max)
    Metrics,
    /// Dump the flight recorder trace
    Trace,
}

// ===== WindowManager =====

#[derive(Debug, Clone, Copy, Serialize, Deserialize, clap::ValueEnum)]
pub enum AllowedReservations {
    Left,
    Right,
    Top,
    Bottom,
    Stack,
    Float,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Sizing {
    Increase,
    Decrease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum StepWay {
    Next,
    Prev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Axis {
    Horizontal,
    Vertical,
    Top,
    Bottom,
    Left,
    Right,
}

/// Manage the NAI OS Window Manager.
#[derive(Debug, Serialize, Deserialize, clap::Args)]
#[command(alias = "wm")]
pub struct WindowManagerCli {
    #[command(subcommand)]
    pub subcommand: WmCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize, clap::Subcommand)]
pub enum WmCommand {
    /// Toggles the NAI OS Window Manager.
    Toggle,
    /// Reserve space for a incoming window.
    Reserve {
        /// The position of the new window.
        side: AllowedReservations,
    },
    /// Cancels the current reservation
    CancelReservation,
    /// Increases or decreases the size of the window
    Width {
        /// What to do with the width.
        action: Sizing,
    },
    /// Increases or decreases the size of the window
    Height {
        /// What to do with the height.
        action: Sizing,
    },
    /// Resets the size of the containers in current workspace to the default size.
    ResetWorkspaceSize,
    /// Toggles the floating state of the window
    ToggleFloat,
    /// Toggles workspace layout mode to monocle (single stack)
    ToggleMonocle,
    /// Cycles the foregrounf node if it is a stack
    CycleStack { way: StepWay },
    /// Focuses the window in the specified position.
    Focus {
        /// The position of the window to focus.
        side: Direction,
    },
    /// Moves the window to the specified position
    Move {
        /// Direction to move
        side: Direction,
    },
    /// Moves the window to another monitor in the specified side
    MoveToMonitor {
        /// Direction to move
        side: Direction,
    },
}

// ===== TaskSwitcher =====

#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct TaskSwitcherClient {
    #[command(subcommand)]
    pub command: TaskSwitcherCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum TaskSwitcherCommand {
    SelectNextTask {
        #[clap(long)]
        auto_confirm: bool,
    },
    SelectPreviousTask {
        #[clap(long)]
        auto_confirm: bool,
    },
}

// ===== Wallpaper =====

/// Wallpaper manager commands
#[derive(Debug, Serialize, Deserialize, clap::Args)]
pub struct WallpaperCli {
    #[command(subcommand)]
    pub command: WallpaperCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum WallpaperCommand {
    /// Cycle to the next wallpaper
    Next,
    /// Cycle to the previous wallpaper
    Prev,
}

// ===== System Tray =====

#[derive(Debug, Serialize, Deserialize, clap::Args)]
#[command(alias = "t")]
pub struct TrayCli {
    #[command(subcommand)]
    pub command: TrayCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum TrayCommand {
    /// List all known tray icons (with pinned/order info).
    ListIcons,
    /// List only currently-pinned tray icons in pinned order.
    ListPinned,
    /// Print the persisted pin state (ordered logical identities).
    GetPinState,
    /// Pin a tray icon by logical identity key.
    Pin {
        /// Logical identity key (guid:.../exe:...|uid:...)
        logical_id: String,
    },
    /// Unpin a tray icon by logical identity key.
    Unpin { logical_id: String },
    /// Replace the whole pinned order with the provided keys.
    SetOrder {
        /// Ordered logical identity keys (space separated).
        order: Vec<String>,
    },
    /// Send a native action to a tray icon.
    Send {
        logical_id: String,
        /// One of: LeftClick, RightClick, MiddleClick, LeftDoubleClick, HoverEnter, HoverLeave, HoverMove
        action: String,
    },
}

// ===== Split Component Packages =====

#[derive(Debug, Serialize, Deserialize, clap::Args)]
#[command(alias = "pkg")]
pub struct PackageCli {
    #[command(subcommand)]
    pub command: PackageCommand,
}

#[derive(Debug, Serialize, Deserialize, clap::Subcommand)]
pub enum PackageCommand {
    /// List component packages and their active/bundled/available versions.
    List,
    /// Check a remote or local packages-index.json for available updates.
    Check {
        /// Optional override index URL or local path.
        #[arg(long)]
        index_url: Option<String>,
    },
    /// Install a component package from a local .nai-pkg file or by package ID from the checked index.
    Install {
        /// Path to a .nai-pkg file or a package ID (e.g. apps-launcher).
        target: String,
    },
    /// Update all component packages that have compatible updates available.
    UpdateAll,
    /// Roll back a component package to its previous or bundled version.
    Rollback {
        /// Package ID (e.g. apps-launcher, store-catalog, fancy-toolbar).
        id: String,
    },
    /// Set or clear the persisted packages-index.json URL.
    SetIndexUrl {
        /// Index URL or empty to reset to default.
        url: Option<String>,
    },
    /// Show autonomous update orchestrator status (polling cadence, postpone, delta stats).
    Status,
    /// Trigger an immediate autonomous check & delta sync across packages, addons, and core.
    Sync,
    /// Postpone autonomous updates (`--minutes 60`, `--minutes 240`, or omit/0 for until restart).
    Postpone {
        #[arg(long)]
        minutes: Option<u32>,
    },
    /// Resume postponed updates immediately.
    Resume,
    /// Update or install a single ecosystem component/addon or split package by ID.
    InstallComponent {
        id: String,
    },
}

/**
 * Canonical TypeScript contracts for `@nai/terminal-bus` (Workstation bus SDK, MIT OR Apache-2.0).
 *
 * Mirrors `nai-desk-abi` workstation/surface/compute DTOs, FINOS FDC3 3.0
 * context/intent interop types, and host window/widget bridge abstractions
 * without depending on `@seelen-ui/lib` or `@tauri-apps/*`.
 */

// ---------------------------------------------------------------------------
// 1. `nai-desk-abi` Workstation Plane Mirror
// ---------------------------------------------------------------------------

/** Stable node identifier within a NAI-Lattice multi-machine hive. */
export type NodeId = string;

export type OsFamily =
  | "windows"
  | "linux"
  | "wsl2"
  | "macos"
  | "os2"
  | "dos"
  | "hp_ux"
  | "ibm_aix"
  | "sun_solaris"
  | "unknown";

export type NodeHealth = "healthy" | "degraded" | "offline" | "starting";

/** Hub-stamped Hybrid Logical Clock timestamp (never trusts raw retro CMOS clocks). */
export interface HlcStamp {
  wallTimeMs: number;
  logical: number;
  nodeId: NodeId;
  runtimeSequence?: number;
}

export interface NodeDescriptor {
  nodeId: NodeId;
  hostname: string;
  osFamily: OsFamily;
  arch?: string;
  abiVersion?: string;
  capabilities: string[];
  health: NodeHealth;
  isLocal?: boolean;
  endpoint?: string;
  lastSeen?: HlcStamp;
  labels?: Record<string, string>;
}

export interface Point2D {
  x: number;
  y: number;
}

export interface Size2D {
  width: number;
  height: number;
}

export interface Rect2D {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface Frame2D {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface MonitorRef {
  id: string;
  nodeId?: NodeId;
  name: string;
  rect: Rect2D;
  workArea?: Rect2D;
  scaleFactor: number;
  isPrimary: boolean;
  hdr?: boolean | null;
  hdrEnabled?: boolean;
  refreshRateHz?: number;
}

export type MonitorId = string;
export type PhysicalMonitor = MonitorRef;

export type SurfaceKind = "native" | "webview" | "stream" | "retro";

export interface SurfaceDescriptor {
  surfaceId: string;
  nodeId: NodeId;
  appId: string;
  title: string;
  pid?: number;
  hwnd?: number;
  xid?: number;
  rect: Rect2D;
  zOrder?: number;
  focused: boolean;
  visible: boolean;
  minimized?: boolean;
  kind: SurfaceKind;
  monitorId?: string;
  metadata?: Record<string, unknown>;
}

export interface FocusTelemetryEvent {
  surfaceId: string;
  nodeId: NodeId;
  appId: string;
  title?: string;
  hwnd?: number;
  ownerHwnd?: number;
  pid?: number;
  stamp: HlcStamp;
  confidence?: number;
}

export interface AppLaunchRequest {
  appId?: string;
  executable?: string;
  command?: string;
  args?: string[];
  workingDir?: string;
  targetNode?: NodeId;
  monitorId?: string;
  position?: Point2D;
  env?: Record<string, string>;
  context?: DeskContext;
}

export interface AppLaunchReceipt {
  launched: boolean;
  nodeId: NodeId;
  surfaceId?: string;
  pid?: number;
  error?: string;
  stamp?: HlcStamp;
}

// ---------------------------------------------------------------------------
// 2. FINOS FDC3 3.0-Aligned Interop Types
// ---------------------------------------------------------------------------

export type ChannelId = string;

export const LOCAL_APP_CHANNEL: ChannelId = "nai.lattice";

export interface AppIdentifier {
  appId: string;
  instanceId?: string;
  desktopAgent?: string;
}

/** FDC3 3.0 detached JWS signature metadata (opaque at the bus boundary). */
export interface DetachedSignature {
  protected: string;
  signature: string;
}

/** FDC3 3.0 anti-replay claims accompanying a detached signature. */
export interface AntiReplayClaims {
  iat: number;
  exp: number;
  jti: string;
}

/** Caller-providable subset of FDC3 3.0 ContextMetadata. */
export interface AppProvidableContextMetadata {
  traceId?: string;
  signature?: DetachedSignature;
  antiReplay?: AntiReplayClaims;
  custom?: Record<string, unknown>;
}

/** Delivered FDC3 3.0 ContextMetadata. */
export interface ContextMetadata {
  source: AppIdentifier;
  timestamp: string;
  traceId: string;
  signature?: DetachedSignature;
  antiReplay?: AntiReplayClaims;
  custom?: Record<string, unknown>;
}

export interface DeskContext {
  type: string;
  name?: string;
  id?: Record<string, string>;
  [key: string]: unknown;
}

export interface ContextWithMetadata<T extends DeskContext = DeskContext> {
  context: T;
  metadata: ContextMetadata;
}

export interface IntentRequest {
  intent: string;
  context: DeskContext;
  target?: AppIdentifier;
  source?: AppIdentifier;
  metadata?: AppProvidableContextMetadata;
}

export interface IntentResolution {
  source: AppIdentifier;
  intent: string;
  version?: string;
  getResult(): Promise<DeskContext | null>;
  getResultMetadata(): Promise<ContextMetadata | null>;
}

export interface ListenerHandle {
  unsubscribe(): void | Promise<void>;
}

export type ContextListener = (
  context: DeskContext,
  metadata?: ContextMetadata | null,
) => void;

export type IntentListener = (
  context: DeskContext,
  metadata?: ContextMetadata | null,
) => DeskContext | void | Promise<DeskContext | void>;

// ---------------------------------------------------------------------------
// 3. StreamSeat & Compute Mesh Types
// ---------------------------------------------------------------------------

export type PixelFormat =
  | "BGRA32"
  | "BGR24"
  | "RGB565"
  | "PAL8_VGA"
  | "I420";

export type StreamEncoding =
  | "SHM_LEASE"
  | "COPYRECT"
  | "XOR_LZ4"
  | "ZRLE"
  | "MJPEG"
  | "XVID"
  | "WEBRTC";

export type SeatLeaseMode =
  | "exclusive-agent"
  | "shared"
  | "operator-preempt";

export interface StreamSeatConfig {
  surfaceId: string;
  nodeId: NodeId;
  pixelFormat: PixelFormat;
  encoding: StreamEncoding;
  targetFps?: number;
  maxBitrateKbps?: number;
  leaseMode: SeatLeaseMode;
  audio?: boolean;
}

export interface StreamSeatHandle {
  streamId: string;
  surfaceId: string;
  nodeId: NodeId;
  pixelFormat: PixelFormat;
  encoding: StreamEncoding;
  leaseMode: SeatLeaseMode;
  active: boolean;
  webrtcOfferSdp?: string;
  shmKey?: string;
}

export interface SeatLeaseGrant {
  streamId: string;
  surfaceId: string;
  holder: string;
  mode: SeatLeaseMode;
  grantedAt: HlcStamp;
  expiresAtMs?: number;
}

export type ComputeAcceleratorKind = "npu" | "gpu" | "cpu";

export interface ComputeAccelerator {
  id: string;
  kind: ComputeAcceleratorKind;
  vendor: string;
  name: string;
  vramMb?: number;
  tops?: number;
  busyRatio?: number;
  backends: string[];
}

export interface ComputeInventory {
  nodeId: NodeId;
  osFamily: OsFamily;
  accelerators: ComputeAccelerator[];
  availableModels: string[];
  updatedAt: HlcStamp;
}

export interface ComputeDispatchRequest {
  model: string;
  task: "chat" | "embed" | "vision" | "ocr" | "stt" | "tts" | "custom";
  preferredNode?: NodeId;
  preferredKind?: ComputeAcceleratorKind;
  maxLatencyMs?: number;
  payload: Record<string, unknown>;
}

export interface ComputeRouteDecision {
  requestId: string;
  selectedNode: NodeId;
  acceleratorId: string;
  acceleratorKind: ComputeAcceleratorKind;
  reason: string;
  estimatedLatencyMs?: number;
  result?: unknown;
}

// ---------------------------------------------------------------------------
// 4. Open Bus Command / Event / Window / Widget Contracts
// ---------------------------------------------------------------------------

export type KnownBusCommand =
  // NAF/1 workstation, FDC3, StreamSeat, Compute & UI automation commands
  | "desk.nodes"
  | "desk.outputs"
  | "desk.windows"
  | "desk.surface.focus"
  | "desk.app.launch"
  | "fdc.broadcast"
  | "fdc.raiseIntent"
  | "fdc.findIntent"
  | "fdc.joinUserChannel"
  | "fdc.clearContext"
  | "surface.register"
  | "surface.stream.open"
  | "surface.stream.close"
  | "surface.input.lease"
  | "surface.input.preempt"
  | "compute.inventory"
  | "compute.dispatch"
  // Desktop host / Store / N-Pilot / Predictor / Updater commands
  | "get_connected_monitors"
  | "get_focused_app"
  | "get_mouse_position"
  | "get_user"
  | "get_user_folder_content"
  | "get_user_app_windows"
  | "get_start_menu_items"
  | "get_native_start_menu"
  | "get_system_languages"
  | "get_system_dark_mode"
  | "get_system_colors"
  | "state_get_settings"
  | "state_write_settings"
  | "state_get_default_settings"
  | "state_get_themes"
  | "state_get_widgets"
  | "state_get_plugins"
  | "state_get_icon_packs"
  | "state_get_performance_mode"
  | "open_file"
  | "select_file_on_explorer"
  | "run"
  | "trigger_widget"
  | "trigger_context_menu"
  | "trigger_dialog"
  | "set_current_widget_status"
  | "record_boot_stage"
  | "get_self_window_handle"
  | "set_self_position"
  | "get_media_player_bounds"
  | "request_focus"
  | "request_keyboard_focus"
  | "check_for_updates"
  | "install_last_available_update"
  | "nai_launch"
  | "nai_remember_launch"
  | "nai_open_settings"
  | "nai_store_catalog"
  | "nai_npilot_send"
  | "nai_npilot_cancel"
  | "focus_prediction_snapshot";

/** Open typed command protocol allowing known commands and custom extensions. */
export type BusCommandName = KnownBusCommand | (string & Record<never, never>);

export type BusUnsubscribe = () => void;

export interface BusEventPayload<T = unknown> {
  event: string;
  payload: T;
  windowLabel?: string;
  stamp?: HlcStamp;
  sourceNode?: NodeId;
}

export interface NafEnvelope<T = unknown> {
  kind: "request" | "response" | "event";
  requestId?: string;
  method?: string;
  event?: string;
  args?: Record<string, unknown>;
  payload?: T;
  targetNode?: NodeId;
  sourceNode?: NodeId;
  stamp?: HlcStamp;
  status?: number;
  error?: string;
}

export interface HostWebviewHandle {
  readonly label: string;
  position(): Promise<Point2D>;
  size(): Promise<Size2D>;
  setFocus(): Promise<void>;
  setZoom(zoom: number): Promise<void>;
  listen<T = unknown>(
    event: string,
    handler: (event: BusEventPayload<T>) => void,
  ): Promise<BusUnsubscribe>;
  emit(event: string, payload?: unknown): Promise<void>;
}

export interface HostWindowHandle {
  readonly label: string;
  show(): Promise<void>;
  hide(): Promise<void>;
  focus(): Promise<void>;
  setFocus(): Promise<void>;
  close(): Promise<void>;
  isVisible(): Promise<boolean>;
  setFocusable(focusable: boolean): Promise<void>;
  setResizable(resizable: boolean): Promise<void>;
  setPosition(position: Point2D | Rect2D): Promise<void>;
  setSize(size: Size2D): Promise<void>;
  innerPosition(): Promise<Point2D>;
  innerSize(): Promise<Size2D>;
  outerPosition(): Promise<Point2D>;
  outerSize(): Promise<Size2D>;
  scaleFactor(): Promise<number>;
  setAlwaysOnTop(alwaysOnTop: boolean): Promise<void>;
  setIgnoreCursorEvents(ignore: boolean): Promise<void>;
  startDragging(): Promise<void>;
  onResized(handler: (event: BusEventPayload<Size2D>) => void): Promise<BusUnsubscribe>;
  onMoved(handler: (event: BusEventPayload<Point2D>) => void): Promise<BusUnsubscribe>;
  onScaleChanged(
    handler: (event: BusEventPayload<{ scaleFactor: number; size: Size2D }>) => void,
  ): Promise<BusUnsubscribe>;
  onFocusChanged(handler: (event: BusEventPayload<boolean>) => void): Promise<BusUnsubscribe>;
}

export type WidgetAlignment = "Start" | "Center" | "End" | string;

export interface WidgetTriggerArgs {
  desiredPosition?: Point2D;
  alignX?: WidgetAlignment | null;
  alignY?: WidgetAlignment | null;
  customArgs?: Record<string, unknown> | null;
  instanceId?: string | null;
  monitorId?: string | null;
}

export interface WidgetInitOptions {
  closeOnHide?: boolean;
  normalizeDevicePixelRatio?: boolean;
  autoSizeByContent?: boolean | string | object;
  autoSizeFitOnScreen?: boolean;
  strictMeasureRoot?: boolean;
  saveAndRestoreLastRect?: boolean;
  hideOnFocusLoss?: boolean;
  useThemes?: boolean;
  disableCssAnimations?: boolean;
}

export interface WidgetReadyOptions {
  show?: boolean;
}

export interface WidgetDecodedInfo {
  label: string;
  monitorId: string | null;
  instanceId: string | null;
  params: Record<string, string>;
}

export interface WidgetHostBridge {
  readonly id: string;
  readonly windowId: number;
  readonly size: Size2D;
  readonly position: Point2D;
  readonly window: HostWindowHandle;
  readonly webview: HostWebviewHandle;
  readonly decoded: WidgetDecodedInfo;
  readonly isReady: boolean;
  init(options?: WidgetInitOptions): Promise<void>;
  ready(options?: WidgetReadyOptions): Promise<void>;
  show(): Promise<void>;
  hide(): Promise<void>;
  close(): Promise<void>;
  focus(): Promise<void>;
  focusEditor(): Promise<void>;
  setPosition(rect: Rect2D): Promise<void>;
  onTrigger(handler: (args: WidgetTriggerArgs) => void | Promise<void>): BusUnsubscribe;
  onDismiss(handler: (reason: string) => void): BusUnsubscribe;
  onHide(handler: () => void): BusUnsubscribe;
  onResized(handler: (size: Size2D) => void): BusUnsubscribe;
  onMoved(handler: (position: Point2D) => void): BusUnsubscribe;
  getDefaultConfig(): Record<string, unknown>;
}

export interface SettingsRecord {
  language?: string;
  byWidget?: Record<string, Record<string, unknown>>;
  monitorsV3?: Record<string, { byWidget?: Record<string, Record<string, unknown>> }>;
  [key: string]: unknown;
}

// ---------------------------------------------------------------------------
// 5. Shell-Agnostic Resource, Launcher, Media, Audio, Bluetooth & Predictor DTOs
// ---------------------------------------------------------------------------

export type ResourceId = string & { readonly __brand?: "ResourceId" };
export type WidgetId = ResourceId;
export type ResourceText = string | Record<string, string>;

export enum Alignment {
  Start = "Start",
  Center = "Center",
  End = "End",
}

export enum FolderType {
  Recent = "Recent",
  Desktop = "Desktop",
  Downloads = "Downloads",
  Documents = "Documents",
  Music = "Music",
  Pictures = "Pictures",
  Videos = "Videos",
}

export interface StartMenuItem {
  path: string;
  umid: string | null;
  toast_activator: string | null;
  target: string | null;
  display_name: string;
}

export type StartMenuLayoutItem =
  | { destopAppId: string }
  | { desktopAppId?: string; packagedAppId?: string; desktopAppLink?: string; secondaryTile?: string };

export interface StartMenuLayout {
  pinnedList: StartMenuLayoutItem[];
}

export interface User {
  name: string;
  domain: string;
  profileHomePath: string;
  email: string | null;
  oneDrivePath: string | null;
  profilePicturePath: string | null;
  xboxGamertag: string | null;
}

export interface ProcessInformation {
  id: number;
  path: string | null;
}

export enum WindowAttention {
  None = "None",
  Flashing = "Flashing",
  Highlighted = "Highlighted",
}

export type RelaunchArguments = Array<string> | string;

export interface Relaunch {
  command: string;
  args: RelaunchArguments | null;
  workingDir: string | null;
  icon: string | null;
}

export interface UserAppWindow {
  hwnd: number;
  monitor: MonitorId;
  title: string;
  appName: string;
  isZoomed: boolean;
  isIconic: boolean;
  isFullscreen: boolean;
  umid: string | null;
  process: ProcessInformation;
  preventPinning: boolean;
  relaunch: Relaunch | null;
  rect: Rect2D | null;
  lastForegroundAt: number;
  attention: WindowAttention;
  isPip: boolean;
  tabName: string;
  logicalId: string;
  appKey: string;
}

export interface FocusedApp {
  hwnd: number;
  ownerHwnd: number;
  monitor: MonitorId;
  title: string;
  class: string;
  name: string;
  exe: string | null;
  umid: string | null;
  isMaximized: boolean;
  isFullscreened: boolean;
  rect: Rect2D | null;
}

export type ContextMenuItem =
  | { type: "Separator" }
  | {
    type: "Item";
    key: string;
    value?: unknown | null;
    icon?: string | null;
    label: string;
    callbackEvent: string;
    checked?: boolean | null;
    disabled?: boolean | null;
    danger?: boolean | null;
  }
  | {
    type: "Submenu";
    identifier: string;
    icon?: string | null;
    label: ResourceText;
    items: Array<ContextMenuItem>;
  };

export interface ContextMenu {
  identifier: string;
  meta?: unknown | null;
  items: Array<ContextMenuItem>;
  alignX?: Alignment | null;
  alignY?: Alignment | null;
  hideOnFocusLoss?: boolean | null;
}

export interface ContextMenuCallbackPayload {
  key: string;
  value?: unknown | null;
  checked?: boolean | null;
  meta?: unknown | null;
}

export enum MediaDeviceType {
  input = "input",
  output = "output",
}

export interface MediaDeviceSession {
  id: string;
  instanceId: string;
  appId: string;
  processId: number;
  name: string;
  iconPath: string | null;
  isSystem: boolean;
  volume: number;
  muted: boolean;
}

export interface MediaDevice {
  id: string;
  name: string;
  type: MediaDeviceType;
  isDefaultMultimedia: boolean;
  isDefaultCommunications: boolean;
  sessions: Array<MediaDeviceSession>;
  volume: number;
  muted: boolean;
  formFactor: number | null;
  manufacturer: string | null;
  interfaceFriendlyName: string | null;
  enumerator: string | null;
  deviceDesc: string | null;
  logicalKind: string;
  family: string | null;
  familyLabel: string;
  classificationConfidence: number;
  classificationEvidence: Array<string>;
}

export interface MediaPlayerOwner {
  name: string;
}

export interface MediaPlayerTimeline {
  start: number;
  end: number;
  position: number;
  minSeek: number;
  maxSeek: number;
  lastUpdatedTime: number;
}

export interface MediaPlayer {
  umid: string;
  title: string;
  author: string;
  thumbnail: string | null;
  owner: MediaPlayerOwner;
  timeline: MediaPlayerTimeline;
  playing: boolean;
  default: boolean;
}

export interface MediaPlayerOverlayState {
  visible: boolean;
  source: string | null;
  bounds: Rect2D | null;
  workArea: Rect2D | null;
}

export interface AudioHardwareEndpoint {
  id: string;
  flow: string;
  state: string;
  name: string;
  volume: number | null;
  muted: boolean | null;
  isDefaultMultimedia: boolean;
  isDefaultCommunications: boolean;
}

export interface AudioHardwareFlags {
  pinned: boolean;
  defaultRender: boolean;
  defaultCapture: boolean;
}

export interface AudioCapability {
  id: string;
  label: string;
  state: string;
  supported: boolean;
  writable: boolean;
  provider: string;
  evidence: string;
  reason: string | null;
}

export interface AudioHardwareProfile {
  hardwareId: string;
  vendor: string;
  verifiedModel: string | null;
  identityConfidence: number;
  evidence: Array<string>;
  endpoints: Array<AudioHardwareEndpoint>;
  connection: string;
  lastSeenAt: number | null;
  heroAssetId: string | null;
  heroAssetPath: string | null;
  flags: AudioHardwareFlags;
  capabilities: Array<AudioCapability>;
}

export interface AudioEffectEntry {
  id: string;
  name: string;
  enabled: boolean;
  canSetState: boolean;
  evidence: string;
  reason: string | null;
}

export interface EndpointProcessingSnapshot {
  endpointId: string;
  enhancementsEnabled: boolean;
  enhancementsEvidence: string;
  effects: Array<AudioEffectEntry>;
  revision: string;
}

export interface SpatialFormat {
  id: string;
  name: string;
  requiresEntitlement: boolean;
  activatable: boolean;
  managedBy: "spatial-api" | "oem-apo" | string;
  reason?: string | null;
}

export interface DtsApoInfo {
  present: boolean;
  endpointGuid?: string | null;
  operatingMode?: string | null;
  speakerType?: string | null;
  availableModes?: Array<string>;
  stereoMode?: string | null;
  i3daEnabled?: boolean | null;
  tbhdxEnabled?: boolean | null;
  geqEnabled?: boolean | null;
  fxSupportAppLauncher?: string | null;
  fxClsidHints?: Array<string>;
}

export interface SpatialVendorEntitlement {
  vendor: string;
  appName: string;
  installed: boolean;
  spatialApiEntitled: boolean;
  version: string | null;
  appUserModelId: string | null;
  launchable: boolean;
}

export interface SpatialConfiguration {
  endpointAqsId: string;
  spatialSupported: boolean;
  maxDynamicObjects: number;
  offloadCapable: boolean;
  supportedObjectFormats: Array<string>;
  staticObjectMask: string;
  streamEffects: Array<AudioEffectEntry>;
  entitlements: Array<SpatialVendorEntitlement>;
  dtsApo?: DtsApoInfo | null;
  dtsApoMode?: string | null;
  dtsApoSpeakerType?: string | null;
}

export interface SpatialParameters {
  activePreset: string;
  virtualizationMode: string;
  dynamicRangeMode: string;
  dialogueClarityDb: number;
  bassBoostDb: number;
  surroundGainDb: number;
  loudnessEqualization: boolean;
  channelLayout: string;
  source: string;
  dtsApoMode?: string | null;
  dtsApoSpeakerType?: string | null;
}

export interface SpatialPreset {
  id: string;
  name: string;
  engine: string;
  formatId: string;
  description: string;
  parameters: SpatialParameters;
}

export interface SpatialConfigPatch {
  formatId?: string;
  preset?: string;
  activePreset?: string;
  virtualizationMode?: string;
  dynamicRangeMode?: string;
  dialogueClarityDb?: number;
  bassBoostDb?: number;
  surroundGainDb?: number;
  loudnessEqualization?: boolean;
  channelLayout?: string;
  applyFormat?: boolean;
  expectedRevision?: string;
}

export interface SpatialFormatsSnapshot {
  endpointId: string;
  current: string;
  available: Array<SpatialFormat>;
  verified: boolean;
  revision: string;
  configuration?: SpatialConfiguration | null;
  presets?: Array<SpatialPreset> | null;
  parameters?: SpatialParameters | null;
  lastReceipt?: OperationReceipt | null;
}

export interface OperationReceipt {
  operationId: string;
  endpointId: string;
  requested: string;
  observed: string;
  success: boolean;
  provider: string;
  timeMs: number;
  error: string | null;
  rollback: string | null;
}

export interface VendorAppInfo {
  vendor: string;
  installed: boolean;
  appUserModelId: string | null;
  displayName: string | null;
  executablePath: string | null;
  version: string | null;
  evidence: string;
}

export interface RmeOscStatus {
  hardwareId: string;
  link: string;
  totalmixRunning: boolean | null;
  incomingPort: number | null;
  outgoingPort: number | null;
  lastStatusMs: number | null;
  live: boolean;
  error: string | null;
}

export interface RmeCommand {
  kind: string;
  bank: string;
  channel: number | null;
  value: number | null;
}

export interface BluetoothDevice {
  id: string;
  name: string;
  address: number;
  majorServiceClasses: Array<string>;
  class: { major: string; minor: unknown; subminor?: unknown };
  appearance: { category: string; subcategory: unknown } | null;
  connected: boolean;
  paired: boolean;
  canPair: boolean;
  canDisconnect: boolean;
  canConnect: boolean;
  isLowEnergy: boolean;
  classRaw: number | null;
  appearanceRaw: number | null;
  batteryLevel: number | null;
}

export interface DevicePairingAnswer {
  accept: boolean;
  pin: string | null;
  username: string | null;
  password: string | null;
  address: string | null;
}

export type DevicePairingNeededAction =
  | { needs: "None" }
  | { needs: "ConfirmOnly" }
  | { needs: "DisplayPin"; pin: string }
  | { needs: "ProvidePin" }
  | { needs: "ConfirmPinMatch"; pin: string }
  | { needs: "ProvidePasswordCredential" }
  | { needs: "ProvideAddress" };

export enum PredictiveDockLocalAiVariant {
  AdaptiveRouter = "AdaptiveRouter",
  PatternEngine = "PatternEngine",
  MultiHopNeural = "MultiHopNeural",
  LusiLocalSemantic = "LusiLocalSemantic",
}

export interface FocusPrediction {
  predictionId: string;
  targetAppId: string;
  targetDisplayName: string | null;
  targetDisplayDetail: string | null;
  targetWindowSemanticId: string | null;
  currentMonitorId: string | null;
  reasonTag: string | null;
  nextProbability: number;
  calibratedProbability: number | null;
  activationConfidence: number;
  expectedSwitchMs: number | null;
  etaUncertaintyMs: number | null;
  switchWithin1s: number;
  switchWithin2s: number;
  switchWithin3s: number;
  switchWithin5s: number;
  anticipationScore: number;
  modelId: string;
  modelVersion: string;
  predictedAtMs: number;
  predictionAgeMs: number;
}

export interface FocusPredictionState {
  predictions: Array<FocusPrediction>;
  highlightedAppId: string | null;
  highlightStrength: number;
  warmedUp: boolean;
  transitionCount: number;
  activeProfile: string;
  modelId: string;
  calibrationReady: boolean;
  updatedAtMs: number;
}

export interface WorkflowAccuracy {
  category: string;
  evaluated: number;
  top1: number;
  top3: number;
}

export interface FocusPredictionDiagnostics {
  transitionCount: number;
  vocabularySize: number;
  activeModel: string;
  activeModelVersion: string;
  shadowModel: string;
  shadowModelVersion: string;
  shadowStatus: string;
  shadowReason: string;
  shadowDevice: string;
  shadowEtaEnabled: boolean;
  shadowTrainedAtMs: number;
  shadowDatasetEvents: number;
  shadowDatasetSamples: number;
  shadowModelBytes: number;
  datasetFreshnessMs: number;
  rollingTop1: number;
  rollingTop3: number;
  rollingTop5: number;
  rollingMrr: number;
  evaluatedPredictions: number;
  shadowTop1: number;
  shadowTop3: number;
  shadowTop5: number;
  shadowMrr: number;
  multiHopScopedTop1: number;
  shadowSelectiveTop1: number;
  shadowSelectiveTop3: number;
  productionTop1: number;
  productionAppTop1: number;
  shadowUnseenAppRate: number;
  multiHop1hopTop1: number;
  multiHop1hopTop3: number;
  baselinePreviousTop1: number;
  baselineMruTop1: number;
  baselineMarkovTop1: number;
  baselineVarorderTop1: number;
  baselinePreviousAppTop1: number;
  baselineMruAppTop1: number;
  baselineMarkovAppTop1: number;
  baselineVarorderAppTop1: number;
  expertWeights: [number, number, number];
  expertRouting: string;
  expertContribution: [number, number, number];
  gateTop1: number;
  gateRouterTop1: number;
  gateSampled: number;
  gateReturnRouteShare: number;
  gateWeights: [number, number, number];
  gateContribution: [number, number, number];
  gateExpertTop1: [number, number, number];
  crossMonitorRelocations: number;
  crossMonitorPredictionHits: number;
  localAiVariant: string;
  privacyLocalOnly: boolean;
  conformalThreshold: number;
  conformalCoverageEstimate: number;
  conformalSetSizeMean: number;
  banditTop1: number;
  banditWeights: [number, number, number, number];
  banditBestArm: string;
  semanticFallbackHits: number;
  temporalGatingActive: boolean;
  brier: number;
  ece: number;
  calibrationSamples: number;
  calibrationReady: boolean;
  coverage: number;
  abstention: number;
  anticipationLeadMsMedian: number;
  anticipationLeadMsP95: number;
  highlightsEmitted: number;
  falseHighlights: number;
  falseHighlightRate: number;
  autoFocusAttempts: number;
  falseAutoFocus: number;
  falseAutoFocusRate: number;
  autoFocusSuspended: boolean;
  graphNodesMean: number;
  graphNodesMax: number;
  hopWeights: [number, number, number];
  inferLatencyUsMean: number;
  inferLatencyUsP95: number;
  etaErrorMedianMs: number;
  etaErrorP95Ms: number;
  byCategory: Array<WorkflowAccuracy>;
  warmedUp: boolean;
}

export interface PredictiveDockModelInfo {
  id: string;
  version: string;
  builtin: boolean;
  bytes: number;
  etaHead: boolean;
  hierarchical: boolean;
  createdAtMs: number;
}

export interface PredictiveDockOfflineMetrics {
  source: string;
  evaluated: number;
  acc1: number;
  acc3: number;
  acc5: number;
  mrr: number;
  brier: number;
  ece: number;
  coverage: number;
  walkForwardAcc1: number;
  note: string;
}

export interface PredictiveDockTrainingEnvironment {
  available: boolean;
  reason: string;
}

export interface PredictiveDockTrainingStatus {
  state: string;
  reason: string;
  startedAtMs: number;
  finishedAtMs: number;
  modelId: string;
  pid: number;
  logPath: string;
  datasetEvents: number;
  datasetSamples: number;
}

export interface PredictiveDockModelStatus {
  status: string;
  reason: string;
  activeId: string;
  activeVersion: string;
  activeSource: string;
  device: string;
  etaHead: boolean;
  modelBytes: number;
  trainedAtMs: number;
  datasetEvents: number;
  datasetSamples: number;
  previousId: string | null;
  models: Array<PredictiveDockModelInfo>;
  training: PredictiveDockTrainingStatus | null;
  offline: PredictiveDockOfflineMetrics | null;
}

export type JsonValue =
  | number
  | string
  | boolean
  | Array<JsonValue>
  | { [key in string]: JsonValue }
  | null;

export type NaiAuthState = "anonymous" | "signed_in" | "offline" | "expired" | "revoked";

export interface NaiAccountUser {
  id: string;
  email: string;
  name: string | null;
  avatarUrl: string | null;
  emailVerified: boolean;
  passkeyCount: number;
}

export interface NaiAccountWallet {
  availableCredits: number;
  reservedCredits: number;
  pendingPaymentCredits: number;
  purchasedCredits: number;
  promotionalCredits: number;
  consumedCredits: number;
  disputedCredits: number;
  outstandingLiabilityCredits: number;
  currency: string;
  status: string;
}

export interface NaiAccountSupporter {
  active: boolean;
  tierSlug: string | null;
  status: string | null;
  currentPeriodEnd: string | null;
}

export interface NaiAccountSnapshot {
  authState: NaiAuthState;
  user: NaiAccountUser | null;
  wallet: NaiAccountWallet | null;
  supporter: NaiAccountSupporter | null;
  activeComputeCount: number;
  allocations: JsonValue[];
  lastSyncedAt: string | null;
  lastError: string | null;
  baseUrl: string;
  merchant?: JsonValue | null;
  commercialConfig?: JsonValue | null;
}

export interface NaiLicenseDeviceStatus {
  installed: boolean;
  hardwareBackedTpm?: boolean;
  machineId?: string | null;
  status?: string;
  tier?: string | null;
  [key: string]: unknown;
}

// ---------------------------------------------------------------------------
// 6. TerminalCommand / TerminalEvent & SeelenCommand / SeelenEvent Aliases
// ---------------------------------------------------------------------------

export enum TerminalCommand {
  // NAF/1 workstation, FDC3, StreamSeat & Compute Mesh
  DeskListNodes = "desk.nodes",
  DeskListMonitors = "desk.outputs",
  DeskListSurfaces = "desk.windows",
  DeskFocusSurface = "desk.surface.focus",
  DeskLaunchApp = "desk.app.launch",
  FdcBroadcast = "fdc.broadcast",
  FdcRaiseIntent = "fdc.raiseIntent",
  FdcFindIntent = "fdc.findIntent",
  FdcJoinUserChannel = "fdc.joinUserChannel",
  FdcClearContext = "fdc.clearContext",
  FdcGetContext = "fdc.getCurrentContext",
  SurfaceRegister = "surface.register",
  SurfaceStreamOpen = "surface.stream.open",
  SurfaceStreamClose = "surface.stream.close",
  SurfaceInputLease = "surface.input.lease",
  SurfaceInputPreempt = "surface.input.preempt",
  ComputeGetInventory = "compute.inventory",
  ComputeDispatch = "compute.dispatch",

  // Desktop Shell / Host Commands
  StateGetVirtualDesktops = "get_virtual_desktops",
  SwitchWorkspace = "switch_workspace",
  CreateWorkspace = "create_workspace",
  CreateWorkspaceRow = "create_workspace_row",
  DestroyWorkspace = "destroy_workspace",
  RenameWorkspace = "rename_workspace",
  MoveWindowToWorkspace = "move_window_to_workspace",
  WallpaperNext = "wallpaper_next",
  WallpaperPrev = "wallpaper_prev",
  WallpaperSaveThumbnail = "wallpaper_save_thumbnail",
  SetAsWallpaper = "set_as_wallpaper",
  LogFromWebview = "log_from_webview",
  OpenFile = "open_file",
  SelectFileOnExplorer = "select_file_on_explorer",
  Run = "run",
  IsDevMode = "is_dev_mode",
  IsAppxPackage = "is_appx_package",
  HasFixedRuntime = "has_fixed_runtime",
  GetRuntimeExePath = "get_runtime_exe_path",
  OpenLatticeDashboard = "open_lattice_dashboard",
  GetFocusedApp = "get_focused_app",
  GetMousePosition = "get_mouse_position",
  GetKeyState = "get_key_state",
  GetUserEnvs = "get_user_envs",
  ShowStartMenu = "show_start_menu",
  GetIcon = "get_icon",
  ShowDesktop = "show_desktop",
  RequestToUserInputShortcut = "request_to_user_input_shortcut",
  CheckForUpdates = "check_for_updates",
  InstallLastAvailableUpdate = "install_last_available_update",
  SystemGetMonitors = "get_connected_monitors",
  SetMonitorHdr = "set_monitor_hdr",
  SystemGetColors = "get_system_colors",
  SystemSetAccentColor = "set_system_accent_color",
  SystemGetDarkMode = "get_system_dark_mode",
  SystemSetDarkMode = "set_system_dark_mode",
  SystemGetNightLightSettings = "get_system_night_light_settings",
  SystemGetNightLightEnabled = "get_system_night_light_enabled",
  SystemSetNightLightEnabled = "set_system_night_light_enabled",
  SystemSetNightLightColorTemperature = "set_system_night_light_color_temperature",
  SystemGetLanguages = "get_system_languages",
  SystemSetKeyboardLayout = "set_system_keyboard_layout",
  SystemGetImeState = "get_ime_state",
  RegisterAppBar = "register_app_bar",
  SetWorkArea = "set_work_area",
  UnregisterAppBar = "unregister_app_bar",
  StateGetDefaultSettings = "state_get_default_settings",
  StateGetDefaultMonitorSettings = "state_get_default_monitor_settings",
  StateGetDefaultWallpaperSettings = "state_get_default_wallpaper_settings",
  SetAutoStart = "set_auto_start",
  GetAutoStartStatus = "get_auto_start_status",
  RemoveResource = "remove_resource",
  StateGetWegItems = "state_get_weg_items",
  StateWriteWegItems = "state_write_weg_items",
  StateGetToolbarItems = "state_get_toolbar_items",
  StateWriteToolbarItems = "state_write_toolbar_items",
  StateGetSettings = "state_get_settings",
  StateWriteSettings = "state_write_settings",
  StateGetSettingsByApp = "state_get_settings_by_app",
  StateGetThemes = "state_get_themes",
  StateGetPlugins = "state_get_plugins",
  StateGetWidgets = "state_get_widgets",
  StateGetIconPacks = "state_get_icon_packs",
  StateGetWallpapers = "state_get_wallpapers",
  StateGetSystemShortcuts = "state_get_system_shortcuts",
  StateSetCustomIconPack = "state_add_icon_to_custom_icon_pack",
  StateDeleteCachedIcons = "state_delete_cached_icons",
  RegisterUserCustomAppIcon = "register_user_custom_app_icon",
  DeleteUserCustomAppIcon = "delete_user_custom_app_icon",
  StateRequestWallpaperAddition = "state_request_wallpaper_addition",
  StateGetPerformanceMode = "state_get_performance_mode",
  DebugGetWidgetsStatuses = "debug_get_widgets_statuses",
  DebugOpenDevTools = "debug_open_dev_tools",
  TriggerWidget = "trigger_widget",
  TriggerContextMenu = "trigger_context_menu",
  TriggerDialog = "trigger_dialog",
  SetCurrentWidgetStatus = "set_current_widget_status",
  RecordBootStage = "record_boot_stage",
  GetSelfWindowId = "get_self_window_handle",
  SetSelfPosition = "set_self_position",
  SetSelfZOrder = "set_self_z_order",
  GetMediaPlayerBounds = "get_media_player_bounds",
  WriteFile = "write_data_file",
  ReadFile = "read_data_file",
  GetNativeShellWallpaper = "get_native_shell_wallpaper",
  SetNativeShellWallpaper = "set_native_shell_wallpaper",
  GetUser = "get_user",
  GetUserFolderContent = "get_user_folder_content",
  GetUserAppWindows = "get_user_app_windows",
  GetUserAppWindowsPreviews = "get_user_app_windows_previews",
  GetUserAppWindowsColors = "get_user_app_windows_colors",
  GetMediaDevices = "get_media_devices",
  GetMediaSessions = "get_media_sessions",
  MediaPrev = "media_prev",
  MediaTogglePlayPause = "media_toggle_play_pause",
  MediaNext = "media_next",
  MediaSeek = "media_seek",
  SetVolumeLevel = "set_volume_level",
  MediaToggleMute = "media_toggle_mute",
  MediaSetDefaultDevice = "media_set_default_device",
  GetMediaWaveform = "get_media_waveform",
  AudioHardwareProfiles = "get_audio_hardware_profiles",
  AudioEndpointProcessing = "get_audio_endpoint_processing",
  AudioSetEnhancements = "audio_set_enhancements",
  AudioSetEffect = "audio_set_effect",
  AudioSpatialFormats = "get_audio_spatial_formats",
  AudioSetSpatialFormat = "audio_set_spatial_format",
  AudioSetSpatialConfig = "audio_set_spatial_config",
  AudioLaunchSpatialVendor = "audio_launch_spatial_vendor",
  AudioVendorAppInfo = "get_audio_vendor_app_info",
  AudioLaunchVendorApp = "audio_launch_vendor_app",
  AudioRmeStatus = "get_audio_rme_status",
  AudioRmeCommand = "audio_rme_command",
  AudioTogglePin = "audio_toggle_pin",
  GetFfmpeg = "get_ffmpeg",
  GetDemucs = "get_demucs",
  GetAllMonitorsBrightness = "get_all_monitors_brightness",
  SetMonitorBrightness = "set_monitor_brightness",
  GetPowerStatus = "get_power_status",
  GetPowerMode = "get_power_mode",
  GetBatteries = "get_batteries",
  LogOut = "log_out",
  Suspend = "suspend",
  Hibernate = "hibernate",
  HasPendingOsUpdates = "has_pending_os_updates",
  Restart = "restart",
  Shutdown = "shutdown",
  Lock = "lock",
  WegCloseApp = "weg_close_app",
  WegKillApp = "weg_kill_app",
  WegToggleWindowState = "weg_toggle_window_state",
  WegRunOnMonitor = "weg_run_on_monitor",
  WegPinItem = "weg_pin_item",
  WegOpenFilesWithApp = "weg_open_files_with_app",
  WegImportPinnedTaskbarItems = "weg_import_pinned_taskbar_items",
  WegGetWindowEntries = "weg_get_window_entries",
  WegGetWindow = "weg_get_window",
  WegFindWindows = "weg_find_windows",
  WegFocusWindow = "weg_focus_window",
  WegMaximizeWindow = "weg_maximize_window",
  WegRestoreWindow = "weg_restore_window",
  WegMinimizeWindow = "weg_minimize_window",
  WegFocusAndMaximizeWindow = "weg_focus_and_maximize_window",
  WegGetWindowOrder = "weg_get_window_order",
  WegSetWindowOrder = "weg_set_window_order",
  WegSetWindowAlias = "weg_set_window_alias",
  WegGetRecentWindows = "weg_get_recent_windows",
  WegReportPreviewLatency = "weg_report_preview_latency",
  WegGetAutomationMetrics = "weg_get_automation_metrics",
  WegGetTrace = "weg_get_trace",
  GetFocusPrediction = "get_focus_prediction",
  GetFocusPredictionDiagnostics = "get_focus_prediction_diagnostics",
  SetFocusPredictionEnabled = "set_focus_prediction_enabled",
  SetPredictiveDockLocalVariant = "set_predictive_dock_local_variant",
  GetPredictiveDockProfiles = "get_predictive_dock_profiles",
  ApplyPredictiveDockProfile = "apply_predictive_dock_profile",
  SavePredictiveDockProfile = "save_predictive_dock_profile",
  DeletePredictiveDockProfile = "delete_predictive_dock_profile",
  DuplicatePredictiveDockProfile = "duplicate_predictive_dock_profile",
  ImportPredictiveDockProfiles = "import_predictive_dock_profiles",
  ExportPredictiveDockProfiles = "export_predictive_dock_profiles",
  ResetPredictiveDockProfiles = "reset_predictive_dock_profiles",
  GetPredictiveDockModelStatus = "get_predictive_dock_model_status",
  GetPredictiveDockTrainingEnvironment = "get_predictive_dock_training_environment",
  TrainPredictiveDockModel = "train_predictive_dock_model",
  PromotePredictiveDockModel = "promote_predictive_dock_model",
  RollbackPredictiveDockModel = "rollback_predictive_dock_model",
  ToggleFocusPredictionInspector = "toggle_focus_prediction_inspector",
  WegHidePreview = "weg_hide_preview",
  WegRefreshPreviews = "weg_refresh_previews",
  WegForceRefreshPreviews = "weg_force_refresh_previews",
  WegSyncPreviewThumbnails = "weg_sync_preview_thumbnails",
  WegClearPreviewThumbnails = "weg_clear_preview_thumbnails",
  WegDebugPreviewState = "weg_debug_preview_state",
  WegDebugPreviewForceShow = "weg_debug_preview_force_show",
  WegDebugPreviewReload = "weg_debug_preview_reload",
  WegDebugPreviewReady = "weg_debug_preview_ready",
  WegDebugPreviewDestroy = "weg_debug_preview_destroy",
  NaiGraph = "nai_graph",
  NaiCapabilities = "nai_capabilities",
  NaiCapability = "nai_capability",
  NaiCapabilitiesHealth = "nai_capabilities_health",
  NaiLusiAutostartStatus = "nai_lusi_autostart_status",
  NaiLusiAutostartEnsure = "nai_lusi_autostart_ensure",
  NaiActivate = "nai_activate",
  NaiNode = "nai_node",
  NaiUndoLast = "nai_undo_last",
  NaiApps = "nai_apps",
  NaiLaunch = "nai_launch",
  NaiOpenTrackingStatus = "nai_open_tracking_status",
  NaiOpenTrackingRecord = "nai_open_record",
  NaiOpenTrackingUnrecord = "nai_open_unrecord",
  NaiCatalog = "nai_catalog",
  NaiCatalogEntry = "nai_catalog_entry",
  NaiInstall = "nai_install",
  NaiUpdate = "nai_update",
  NaiUninstall = "nai_uninstall",
  NaiStoreLaunch = "nai_store_launch",
  NaiAppStatus = "nai_app_status",
  TheSelfieGetState = "theselfie_get_state",
  TheSelfieTrigger = "theselfie_trigger",
  NaiStoreDetectionSnapshot = "nai_store_detection_snapshot",
  NaiMediaSessionCreate = "nai_media_session_create",
  NaiMediaSessionUpdateState = "nai_media_session_update_state",
  NaiMediaSessionSetVolume = "nai_media_session_set_volume",
  NaiMediaSessionTransfer = "nai_media_session_transfer",
  NaiMediaSessionClose = "nai_media_session_close",
  NaiMediaSessionQuery = "nai_media_session_query",
  NaiPipShow = "nai_pip_show",
  NaiPipHide = "nai_pip_hide",
  NaiPipToggle = "nai_pip_toggle",
  NaiPipQuery = "nai_pip_query",
  NaiPipDragStart = "nai_pip_drag_start",
  NaiStoreJobs = "nai_store_jobs",
  NaiStoreCancel = "nai_store_cancel",
  NaiPwaStatus = "nai_pwa_status",
  NaiPwaInstall = "nai_pwa_install",
  NaiPwaLaunch = "nai_pwa_launch",
  NaiPwaUninstall = "nai_pwa_uninstall",
  NaiPwaRefresh = "nai_pwa_refresh",
  NaiOpenSettings = "nai_open_settings",
  NaiActivities = "nai_activities",
  NaiActivitySwitch = "nai_activity_switch",
  NaiActivityCreate = "nai_activity_create",
  NaiActivityBind = "nai_activity_bind",
  NaiActivityRestore = "nai_activity_restore",
  NaiActivitySetScratchpad = "nai_activity_set_scratchpad",
  NaiPinsResolve = "nai_pins_resolve",
  NaiPinSet = "nai_pin_set",
  NaiPinRemove = "nai_pin_remove",
  NaiPrefsGet = "nai_prefs_get",
  NaiPrefsSet = "nai_prefs_set",
  NaiFilesDialogsSync = "nai_files_dialogs_sync",
  NaiTogglePin = "nai_toggle_pin",
  NaiAgents = "nai_agents",
  NaiAgentFocus = "nai_agent_focus",
  NaiAgentStart = "nai_agent_start",
  NaiAgentStop = "nai_agent_stop",
  NaiAgentLogs = "nai_agent_logs",
  NaiYoutubePlaylists = "nai_youtube_playlists",
  NaiYoutubeShelf = "nai_youtube_shelf",
  NaiYoutubePlaylistDetail = "nai_youtube_playlist_detail",
  NaiYoutubeResolve = "nai_youtube_resolve",
  NaiGetDrives = "nai_get_drives",
  NaiGetKnownFolders = "nai_get_known_folders",
  NaiOpenPath = "nai_open_path",
  NaiOpenProgramLocation = "nai_open_program_location",
  NaiYoutubeOauthStart = "nai_youtube_oauth_start",
  NaiYoutubeOauthStatus = "nai_youtube_oauth_status",
  NaiYoutubeSignOut = "nai_youtube_sign_out",
  NaiClubStatus = "nai_club_status",
  NaiClubRegister = "nai_club_register",
  NaiClubConnect = "nai_club_connect",
  NaiClubDisconnect = "nai_club_disconnect",
  NaiClubSetInstance = "nai_club_set_instance",
  NaiCapabilitiesInventory = "nai_capabilities_inventory",
  NaiCastStatus = "nai_cast_status",
  NaiCastCapabilities = "nai_cast_capabilities",
  NaiCastDevices = "nai_cast_devices",
  NaiCastRefresh = "nai_cast_refresh",
  NaiCastMedia = "nai_cast_media",
  NaiCastPlay = "nai_cast_play",
  NaiCastPause = "nai_cast_pause",
  NaiCastSeek = "nai_cast_seek",
  NaiCastStop = "nai_cast_stop",
  NaiCastVolume = "nai_cast_volume",
  NaiCastDisconnect = "nai_cast_disconnect",
  NaiCastSession = "nai_cast_session",
  NaiCastEvents = "nai_cast_events",
  NaiCastReconnect = "nai_cast_reconnect",
  NaiCastStartExperimental = "nai_cast_start_experimental",
  NaiCastInstallDirect = "nai_cast_install_direct",
  NaiVisionModels = "nai_vision_models",
  NaiModelServerModels = "nai_model_server_models",
  NaiModelApiKeyStatus = "nai_model_api_key_status",
  NaiModelApiKeySet = "nai_model_api_key_set",
  ProvisioningStatus = "provisioning_status",
  ProvisioningPlan = "provisioning_plan",
  ProvisioningApply = "provisioning_apply",
  ProvisioningCancel = "provisioning_cancel",
  ProvisioningLogs = "provisioning_logs",
  ProvisioningOpenUrl = "provisioning_open_url",
  NaiVisionAnalyze = "nai_vision_analyze",
  NaiVisionCancel = "nai_vision_cancel",
  NaiKelvinStatus = "nai_kelvin_status",
  NaiKelvinPair = "nai_kelvin_pair",
  NaiKelvinUnpair = "nai_kelvin_unpair",
  NaiAiRequest = "nai_ai_request",
  NaiNpilotState = "nai_npilot_state",
  NaiNpilotAsk = "nai_npilot_ask",
  NaiNpilotAskStream = "nai_npilot_ask_stream",
  NaiNpilotSuggest = "nai_npilot_suggest",
  NaiNpilotCapture = "nai_npilot_capture",
  NaiNpilotVisionTargets = "nai_npilot_vision_targets",
  NaiNpilotCaptureTarget = "nai_npilot_capture_target",
  NaiNpilotVisionDescribe = "nai_npilot_vision_describe",
  NaiNpilotDescribeAttachment = "nai_npilot_describe_attachment",
  NaiNpilotContext = "nai_npilot_context",
  NaiNpilotCapabilityMatrix = "nai_npilot_capability_matrix",
  NaiNpilotNamespace = "nai_npilot_namespace",
  NaiNpilotPersona = "nai_npilot_persona",
  NaiNpilotEpisodes = "nai_npilot_episodes",
  NaiNpilotMemoryDelete = "nai_npilot_memory_delete",
  NaiNpilotMemoryClear = "nai_npilot_memory_clear",
  NaiNpilotMemoryClearAll = "nai_npilot_memory_clear_all",
  NaiNpilotDeleteThread = "nai_npilot_delete_thread",
  NaiNpilotRuntimeCatalog = "nai_npilot_runtime_catalog",
  NaiNpilotOcr = "nai_npilot_ocr",
  NaiNpilotDeictic = "nai_npilot_deictic",
  NaiNpilotActivity = "nai_npilot_activity",
  NaiNpilotSetActivity = "nai_npilot_set_activity",
  NaiNpilotTranscribe = "nai_npilot_transcribe",
  NaiDictationTarget = "nai_dictation_target",
  NaiDictationClaim = "nai_dictation_claim",
  NaiDictationRelease = "nai_dictation_release",
  NaiDictationDeliver = "nai_dictation_deliver",
  NaiNpilotSetBackend = "nai_npilot_set_backend",
  NaiNpilotBackendProbe = "nai_npilot_backend_probe",
  NaiNpilotAcquireFocusLease = "nai_npilot_acquire_focus_lease",
  NaiNpilotReleaseFocusLease = "nai_npilot_release_focus_lease",
  NaiNpilotWindowAction = "nai_npilot_window_action",
  NaiNpilotFocusSnapshot = "nai_npilot_focus_snapshot",
  NaiNpilotNotifyEditorFocus = "nai_npilot_notify_editor_focus",
  NaiNpilotAgentState = "nai_npilot_agent_state",
  NaiNpilotAgentCapabilities = "nai_npilot_agent_capabilities",
  NaiNpilotAgentSetEnabled = "nai_npilot_agent_set_enabled",
  NaiNpilotAgentSubmit = "nai_npilot_agent_submit",
  NaiNpilotAgentCancel = "nai_npilot_agent_cancel",
  NaiNpilotAgentDiagnostics = "nai_npilot_agent_diagnostics",
  NaiNpilotLatticeImportConversations = "nai_npilot_lattice_import_conversations",
  NaiNpilotLatticePublishContext = "nai_npilot_lattice_publish_context",
  NaiNpilotLatticeResearch = "nai_npilot_lattice_research",
  NaiNpilotLatticeBridgeState = "nai_npilot_lattice_bridge_state",
  NaiNpilotTraceSetEnabled = "nai_npilot_trace_set_enabled",
  NaiNpilotTraceStatus = "nai_npilot_trace_status",
  NaiNpilotSessionOpen = "nai_npilot_session_open",
  NaiNpilotSessionBind = "nai_npilot_session_bind",
  NaiNpilotSessionSnapshot = "nai_npilot_session_snapshot",
  NaiNpilotSessionAttach = "nai_npilot_session_attach",
  NaiNpilotSessionAck = "nai_npilot_session_ack",
  NaiNpilotSessionDetach = "nai_npilot_session_detach",
  NaiNpilotSessionList = "nai_npilot_session_list",
  NaiNpilotSessionReattach = "nai_npilot_session_reattach",
  NaiNpilotProactivePending = "nai_npilot_proactive_pending",
  NaiNpilotNotifyCommit = "nai_npilot_notify_commit",
  NaiLaneStatus = "nai_lane_status",
  NaiSemanticIndex = "nai_semantic_index",
  NaiSemanticCancel = "nai_semantic_cancel",
  NaiWebSearch = "nai_web_search",
  NaiRememberLaunch = "nai_remember_launch",
  NaiRememberNativeLaunch = "nai_remember_native_launch",
  NaiCastPairDirect = "nai_cast_pair_direct",
  NaiAppHealth = "nai_app_health",
  NaiBackupExport = "nai_backup_export",
  NaiBackupImport = "nai_backup_import",
  NaiOnboardingComplete = "nai_onboarding_complete",
  NaiCapsules = "nai_capsules",
  NaiGatewayModels = "nai_gateway_models",
  NaiLusiReadiness = "nai_lusi_readiness",
  NaiLusiOrchestratorOverview = "nai_lusi_orchestrator_overview",
  NaiLusiRelocateWorkload = "nai_lusi_relocate_workload",
  NaiLusiQuarantineDevice = "nai_lusi_quarantine_device",
  NaiLusiBootstrapCatalog = "nai_lusi_bootstrap_catalog",
  NaiLusiProvisionModel = "nai_lusi_provision_model",
  NaiLusiProvisionRuntime = "nai_lusi_provision_runtime",
  NaiAllianceStatus = "nai_alliance_status",
  NaiAllianceSetPreferred = "nai_alliance_set_preferred",
  NaiNpilotCloudAskStream = "nai_npilot_cloud_ask_stream",
  NaiNpilotSkillsList = "nai_npilot_skills_list",
  NaiSemanticSearch = "nai_semantic_search",
  NaiLocalIndex = "nai_local_index",
  NaiLocalSearch = "nai_local_search",
  NaiLocalScore = "nai_local_score",
  NaiShortsSearch = "nai_shorts_search",
  NaiShortsEnqueue = "nai_shorts_enqueue",
  NaiShortsNext = "nai_shorts_next",
  NaiShortsQueue = "nai_shorts_queue",
  NaiPipContract = "nai_pip_contract",
  NaiSocialTimeline = "nai_social_timeline",
  NaiSocialNotifications = "nai_social_notifications",
  NaiSocialLocal = "nai_social_local",
  NaiSocialCompose = "nai_social_compose",
  NaiV271Chat = "nai_v271_chat",
  NaiSemanticUpsert = "nai_semantic_upsert",
  NaiTelemetry = "nai_telemetry",
  NaiLatticeWidgetSnapshot = "nai_lattice_widget_snapshot",
  NaiLatticeWidgetCatalog = "nai_lattice_widget_catalog",
  NaiVoicePeStatus = "nai_voice_pe_status",
  NaiVoicePeDiscover = "nai_voice_pe_discover",
  NaiVoicePeConfigure = "nai_voice_pe_configure",
  NaiVoicePeForget = "nai_voice_pe_forget",
  NaiVoicePeAffiliateLink = "nai_voice_pe_affiliate_link",
  NaiVoicePeTrack = "nai_voice_pe_track",
  NaiVoicePeAction = "nai_voice_pe_action",
  NaiInfraGetTargets = "nai_infra_get_targets",
  NaiInfraGetSnapshot = "nai_infra_get_snapshot",
  NaiInfraRefreshSnapshot = "nai_infra_refresh_snapshot",
  NaiInfraRefreshLayer = "nai_infra_refresh_layer",
  NaiInfraGetGraph = "nai_infra_get_graph",
  NaiInfraGetStatus = "nai_infra_get_status",
  NaiInfraTransportProbe = "nai_infra_transport_probe",
  NaiInfraPreviewAction = "nai_infra_preview_action",
  NaiInfraTransportProof = "nai_infra_transport_proof",
  NaiInfraStartService = "nai_infra_start_service",
  NaiInfraStopService = "nai_infra_stop_service",
  NaiInfraRestartService = "nai_infra_restart_service",
  NaiInfraUpdateService = "nai_infra_update_service",
  NaiInfraRestartTunnel = "nai_infra_restart_tunnel",
  NaiInfraUpdateTunnel = "nai_infra_update_tunnel",
  NaiInfraGenerateAgentPrompt = "nai_infra_generate_agent_prompt",
  NaiInfraGetAction = "nai_infra_get_action",
  NaiInfraGetConfig = "nai_infra_get_config",
  NaiInfraSetDockerMode = "nai_infra_set_docker_mode",
  NaiInfraSetTarget = "nai_infra_set_target",
  NaiInfraLocalDocker = "nai_infra_local_docker",
  NaiInfraSshPing = "nai_infra_ssh_ping",
  NaiAgenticOverview = "nai_agentic_overview",
  NaiAgenticDetail = "nai_agentic_detail",
  NaiAgenticInstallApp = "nai_agentic_install_app",
  NaiAgenticUpdateApp = "nai_agentic_update_app",
  NaiAgenticLaunchApp = "nai_agentic_launch_app",
  NaiAgenticInstallMcp = "nai_agentic_install_mcp",
  NaiAgenticMcpStart = "nai_agentic_mcp_start",
  NaiAgenticMcpStop = "nai_agentic_mcp_stop",
  NaiAgenticMcpRestart = "nai_agentic_mcp_restart",
  NaiAgenticProvision = "nai_agentic_provision",
  NaiAgenticOpenV271 = "nai_agentic_open_v271",
  NaiAgenticRepair = "nai_agentic_repair",
  NaiAgenticArchive = "nai_agentic_archive",
  NaiAgenticInstallEnable = "nai_agentic_install_enable",
  NaiAgenticEnhancerOpen = "nai_agentic_enhancer_open",
  NaiAgenticEnhancerTarget = "nai_agentic_enhancer_target",
  NaiAgenticEnhancerPickFolder = "nai_agentic_enhancer_pick_folder",
  NaiAgenticDiscover = "nai_agentic_discover",
  NaiAgenticInspect = "nai_agentic_inspect",
  NaiAgenticCheckUpdate = "nai_agentic_check_update",
  NaiAgenticUpdate = "nai_agentic_update",
  NaiAgenticReconcile = "nai_agentic_reconcile",
  NaiAgenticProbe = "nai_agentic_probe",
  NaiAgenticHandoff = "nai_agentic_handoff",
  NaiAgenticRunHandoff = "nai_agentic_run_handoff",
  NaiAgenticInstance = "nai_agentic_instance",
  NaiAgenticRecord = "nai_agentic_record",
  NaiAgenticOpenHandoff = "nai_agentic_open_handoff",
  NaiAgenticQueueList = "nai_agentic_queue_list",
  NaiAgenticQueueEnqueue = "nai_agentic_queue_enqueue",
  NaiAgenticQueueCancel = "nai_agentic_queue_cancel",
  NaiAgenticQueueClearHistory = "nai_agentic_queue_clear_history",
  WmGetRenderTree = "wm_get_render_tree",
  SetAppWindowsPositions = "set_app_windows_positions",
  RequestFocus = "request_focus",
  RequestKeyboardFocus = "request_keyboard_focus",
  WmSetStackActiveWindow = "wm_set_stack_active_window",
  WlanScan = "wlan_scan",
  WlanConnect = "wlan_connect",
  WlanDisconnect = "wlan_disconnect",
  WlanForget = "wlan_forget",
  GetNetworkDefaultLocalIp = "get_network_default_local_ip",
  GetNetworkAdapters = "get_network_adapters",
  GetNetworkInternetConnection = "get_network_internet_connection",
  GetNetworkHotspot = "get_network_hotspot",
  SetNetworkHotspotState = "set_network_hotspot_state",
  GetSystemTrayIcons = "get_system_tray_icons",
  SendSystemTrayIconAction = "send_system_tray_icon_action",
  ListTrayIcons = "list_tray_icons",
  ListPinnedTrayIcons = "list_pinned_tray_icons",
  GetTrayPinState = "get_tray_pin_state",
  PinTrayIcon = "pin_tray_icon",
  UnpinTrayIcon = "unpin_tray_icon",
  SetTrayPinOrder = "set_tray_pin_order",
  SendTrayAction = "send_tray_action",
  GetNotifications = "get_notifications",
  NotificationsClose = "notifications_close",
  NotificationsCloseAll = "notifications_close_all",
  ActivateNotification = "activate_notification",
  GetRadios = "get_radios",
  SetRadioState = "set_radios_state",
  GetSystemDisks = "get_system_disks",
  GetSystemNetwork = "get_system_network",
  GetSystemMemory = "get_system_memory",
  GetSystemCores = "get_system_cores",
  GetBluetoothDevices = "get_bluetooth_devices",
  StartBluetoothScanning = "start_bluetooth_scanning",
  StopBluetoothScanning = "stop_bluetooth_scanning",
  RequestPairBluetoothDevice = "request_pair_bluetooth_device",
  ConfirmBluetoothDevicePairing = "confirm_bluetooth_device_pairing",
  DisconnectBluetoothDevice = "disconnect_bluetooth_device",
  ConnectBluetoothDevice = "connect_bluetooth_device",
  ForgetBluetoothDevice = "forget_bluetooth_device",
  GetStartMenuItems = "get_start_menu_items",
  GetNativeStartMenu = "get_native_start_menu",
  GetTrashBinInfo = "get_trash_bin_info",
  TrashBinEmpty = "trash_bin_empty",
  GetSeelenSession = "get_seelen_session",
  SeelenLogin = "seelen_login",
  SeelenLogout = "seelen_logout",
  GetNaiAccountSnapshot = "nai_account_snapshot",
  NaiAccountLogin = "nai_account_login",
  NaiAccountLogout = "nai_account_logout",
  NaiAccountRefresh = "nai_account_refresh",
  NaiAccountOpenUrl = "nai_account_open_url",
  NaiComputeApi = "nai_compute_api",
  NaiMerchantDisclosure = "nai_merchant_disclosure",
  NaiCommercialConfig = "nai_commercial_config",
  NaiLicenseDeviceStatus = "nai_license_device_status",
  GetBackupStatus = "get_backup_status",
  ClipboardGetData = "clipboard_get_data",
  ClipboardDeleteEntry = "clipboard_delete_entry",
  ClipboardClearHistory = "clipboard_clear_history",
  ClipboardSetContent = "clipboard_set_content",
  ClipboardPaste = "clipboard_paste",
  ClipboardPinEntry = "clipboard_pin_entry",
  ClipboardUnpinEntry = "clipboard_unpin_entry",
  GetFonts = "get_fonts",
  GetFocusAssist = "get_focus_assist",
  SetFocusAssist = "set_focus_assist",
  GetNotificationsMode = "get_notifications_mode",
  SetNotificationsMode = "set_notifications_mode",
  NaiPackagesList = "nai_packages_list",
  NaiPackagesCheck = "nai_packages_check",
  NaiPackagesInstall = "nai_packages_install",
  NaiPackagesInstallLocal = "nai_packages_install_local",
  NaiPackagesRollback = "nai_packages_rollback",
  NaiPackagesUpdateAll = "nai_packages_update_all",
  NaiPackagesSetIndexUrl = "nai_packages_set_index_url",
  NaiUnifiedQueueList = "nai_unified_queue_list",
  NaiUnifiedQueueClearDone = "nai_unified_queue_clear_done",
  NaiStoreUpdateAll = "nai_store_update_all",
  NaiAgenticUpdateAll = "nai_agentic_update_all",
  NaiThePlayerCommand = "nai_the_player_command",
  NaiUpdatesStatus = "nai_updates_status",
  NaiUpdatesCheckNow = "nai_updates_check_now",
  NaiUpdatesPostpone = "nai_updates_postpone",
  NaiUpdatesResume = "nai_updates_resume",
  NaiUpdatesInstallComponent = "nai_updates_install_component",
  NaiLusiWidgetsState = "nai_lusi_widgets_state",
  NaiLusiWidgetsTts = "nai_lusi_widgets_tts",
  NaiSttLiveStatus = "nai_stt_live_status",
  NaiSttLiveStart = "nai_stt_live_start",
  NaiSttLivePush = "nai_stt_live_push",
  NaiSttLiveStop = "nai_stt_live_stop",
  NaiTtsSpeak = "nai_tts_speak",
  NaiTtsSpeechTimestamps = "nai_tts_speech_timestamps",
  NaiTtsDspGet = "nai_tts_dsp_get",
  NaiTtsDspSet = "nai_tts_dsp_set",
  NaiVoicePeVisualizer = "nai_voice_pe_visualizer",
  NaiVoicePeModesGet = "nai_voice_pe_modes_get",
  NaiVoicePeModesSet = "nai_voice_pe_modes_set",
  NaiVoicePeLedEffects = "nai_voice_pe_led_effects",
  NaiVoicePeLedSet = "nai_voice_pe_led_set",
  NaiVoicePeBargeIn = "nai_voice_pe_barge_in",
  NaiVoicePeDiagnostics = "nai_voice_pe_diagnostics",
  NaiVoicePeLogs = "nai_voice_pe_logs",
  NaiVoicePeDeviceConfig = "nai_voice_pe_device_config",
  NaiCombosList = "nai_combos_list",
  NaiCombosCatalog = "nai_combos_catalog",
  NaiCombosSave = "nai_combos_save",
  NaiCombosResolve = "nai_combos_resolve",
  NaiCombosRun = "nai_combos_run",
  NaiCombosSpeech = "nai_combos_speech",
  NaiCombosSpeechCancel = "nai_combos_speech_cancel",
  NaiRuntimeServices = "nai_runtime_services",
  NaiRuntimeServiceAction = "nai_runtime_service_action",
  NaiRuntimeRescan = "nai_runtime_rescan",
  NaiMediaModels = "nai_media_models",
}

export const SeelenCommand = TerminalCommand;
export type SeelenCommand = TerminalCommand;

export enum TerminalEvent {
  VirtualDesktopsChanged = "virtual-desktops::changed",
  GlobalFocusChanged = "global-focus-changed",
  GlobalMouseMove = "global-mouse-move",
  FocusPredictionChanged = "focus-prediction::changed",
  FocusPredictionDiagnosticsChanged = "focus-prediction::diagnostics-changed",
  SystemMonitorsChanged = "system::monitors-changed",
  SystemLanguagesChanged = "system::languages-changed",
  SystemImeStateChanged = "system::ime-state-changed",
  SystemMonitorsBrightnessChanged = "system::monitors-brightness-changed",
  UserChanged = "user-changed",
  UserFolderChanged = "user::known-folder-changed",
  UserAppWindowsChanged = "user::windows-changed",
  UserAppWindowsPreviewsChanged = "user::windows-previews-changed",
  UserAppWindowsColorsChanged = "user::windows-colors-changed",
  MediaSessions = "media-sessions",
  MediaDevices = "media::devices",
  MediaInputs = "media-inputs",
  MediaOutputs = "media-outputs",
  MediaWaveform = "media::waveform",
  AudioHardwareProfilesChanged = "media::audio-hardware-profiles",
  NetworkDefaultLocalIp = "network-default-local-ip",
  NetworkAdapters = "network-adapters",
  NetworkInternetConnection = "network-internet-connection",
  NetworkWlanScanned = "wlan-scanned",
  NetworkHotspotChanged = "network-hotspot-changed",
  PowerStatus = "power-status",
  PowerMode = "power-mode",
  BatteriesStatus = "batteries-status",
  ColorsChanged = "colors-changed",
  DarkModeChanged = "dark-mode-changed",
  SystemFontsChanged = "system::fonts-changed",
  WMSetReservation = "wm::set-reservation",
  WMForceRetiling = "wm::force-retiling",
  WMTreeChanged = "wm::tree-changed",
  StateSettingsChanged = "settings-changed",
  StateThemesChanged = "themes",
  StateIconPacksChanged = "icon-packs",
  StatePluginsChanged = "plugins-changed",
  StateWidgetsChanged = "widgets-changed",
  StateWallpapersChanged = "UserResources::wallpapers-changed",
  SystemTrayChanged = "system-tray::changed",
  StatePerformanceModeChanged = "state::performance-mode-changed",
  WidgetTriggered = "widget::triggered",
  WidgetDismissed = "widget::dismissed",
  RadiosChanged = "radio::changed",
  SystemDisksChanged = "system::disks-changed",
  SystemNetworkChanged = "system::network-changed",
  SystemMemoryChanged = "system::memory-changed",
  SystemCoresChanged = "system::cores-changed",
  BluetoothDevicesChanged = "bluetooth-devices-changed",
  StartMenuItemsChanged = "start-menu::items-changed",
  WegAddItem = "weg::add-item",
  WegItemsChanged = "weg::items-changed",
  TrashBinChanged = "trash-bin::changed",
  SeelenSessionChanged = "session::changed",
  NaiAccountChanged = "nai::account-changed",
  SeelenBackupStatusChanged = "backup::status-changed",
  ClipboardDataChanged = "clipboard::data-changed",
  FocusAssistChanged = "focus-assist::changed",
  NotificationsModeChanged = "notifications::mode-changed",
  Notifications = "notifications",
  PluginEnabled = "plugin::enabled",
  ShortcutsPaused = "shortcuts::paused",
  WidgetDebugInfoChanged = "widget::debug-info-changed",
  NaiPrefsChanged = "nai::prefs-changed",
  NaiKelvinChanged = "nai::kelvin-changed",
  NaiLusiChanged = "nai::lusi-changed",
  NaiLusiOrchestratorChanged = "nai::lusi-orchestrator-changed",
  NaiNpilotDelta = "nai::npilot-delta",
  NaiNpilotActivityChanged = "nai::npilot-activity",
  NaiNpilotEditorFocusReady = "nai::npilot-editor-focus-ready",
  NaiNpilotCommitAck = "nai::npilot-commit-ack",
  NaiAgenticEnhancerChanged = "nai::agentic-enhancer-changed",
  NaiAgenticQueueChanged = "nai::agentic-queue-changed",
  NaiActivitiesChanged = "nai::activities-changed",
  NaiAgentsChanged = "nai::agents-changed",
  NaiCastChanged = "nai::cast-changed",
  NaiMediaSessionChanged = "nai::media-session-changed",
  NaiYoutubeChanged = "nai::youtube-changed",
  NaiClubChanged = "nai::club-changed",
  NaiInfraSnapshotChanged = "nai::infra-snapshot-changed",
  NaiInfraStatusChanged = "nai::infra-status-changed",
  NaiInfraConfigChanged = "nai::infra-config-changed",
  NaiVoicePeChanged = "nai::voice-pe-changed",
  NaiPwaChanged = "nai::pwa-changed",
  NaiOpenTrackingChanged = "nai::open-tracking-changed",
  NaiNpilotAgentStateChanged = "nai::npilot-agent-state-changed",
  NaiNpilotAgentEvent = "nai::npilot-agent-event",
  NaiNpilotAgentToolReceipt = "nai::npilot-agent-tool-receipt",
  NaiNpilotAgentRunTerminal = "nai::npilot-agent-run-terminal",
  NaiNpilotAgentTelemetry = "nai::npilot-agent-telemetry",
  NaiNpilotProactiveOpening = "nai::npilot-proactive-opening",
  TheSelfieStateChanged = "theselfie::state-changed",
  NaiPackagesChanged = "nai::packages-changed",
  NaiUnifiedQueueChanged = "nai::unified-queue-changed",
  NaiLusiWidgetsEvent = "nai::lusi-widgets-event",
}

export const SeelenEvent = TerminalEvent;
export type SeelenEvent = TerminalEvent;

export interface BusCommandResultMap {
  [TerminalCommand.DeskListNodes]: NodeDescriptor[];
  [TerminalCommand.DeskListMonitors]: MonitorRef[];
  [TerminalCommand.DeskListSurfaces]: SurfaceDescriptor[];
  [TerminalCommand.DeskFocusSurface]: boolean;
  [TerminalCommand.DeskLaunchApp]: AppLaunchReceipt;
  [TerminalCommand.ComputeGetInventory]: ComputeInventory[];
  [TerminalCommand.ComputeDispatch]: ComputeRouteDecision;
  [TerminalCommand.FdcGetContext]: ContextWithMetadata | null;
  [TerminalCommand.SystemGetMonitors]: PhysicalMonitor[];
  [TerminalCommand.GetFocusedApp]: FocusedApp;
  [TerminalCommand.GetUser]: User;
  [TerminalCommand.GetUserFolderContent]: string[];
  [TerminalCommand.GetUserAppWindows]: UserAppWindow[];
  [TerminalCommand.GetStartMenuItems]: StartMenuItem[];
  [TerminalCommand.GetNativeStartMenu]: StartMenuLayout;
  [TerminalCommand.GetMediaSessions]: MediaPlayer[];
  [TerminalCommand.GetMediaDevices]: [MediaDevice[], MediaDevice[]];
  [TerminalCommand.GetMediaPlayerBounds]: MediaPlayerOverlayState;
  [TerminalCommand.GetBluetoothDevices]: BluetoothDevice[];
  [TerminalCommand.RequestPairBluetoothDevice]: DevicePairingNeededAction;
  [TerminalCommand.GetFocusPrediction]: FocusPredictionState;
  [TerminalCommand.GetFocusPredictionDiagnostics]: FocusPredictionDiagnostics;
  [TerminalCommand.SetPredictiveDockLocalVariant]: FocusPredictionDiagnostics;
  [TerminalCommand.GetPredictiveDockModelStatus]: PredictiveDockModelStatus;
  [TerminalCommand.GetPredictiveDockTrainingEnvironment]: PredictiveDockTrainingEnvironment;
  [TerminalCommand.TrainPredictiveDockModel]: PredictiveDockTrainingStatus;
  [TerminalCommand.PromotePredictiveDockModel]: PredictiveDockModelStatus;
  [TerminalCommand.RollbackPredictiveDockModel]: PredictiveDockModelStatus;
  [TerminalCommand.AudioHardwareProfiles]: AudioHardwareProfile[];
  [TerminalCommand.AudioTogglePin]: boolean;
  [TerminalCommand.AudioEndpointProcessing]: EndpointProcessingSnapshot;
  [TerminalCommand.AudioSetEnhancements]: OperationReceipt;
  [TerminalCommand.AudioSetEffect]: OperationReceipt;
  [TerminalCommand.AudioSpatialFormats]: SpatialFormatsSnapshot;
  [TerminalCommand.AudioSetSpatialFormat]: OperationReceipt;
  [TerminalCommand.AudioSetSpatialConfig]: SpatialFormatsSnapshot;
  [TerminalCommand.AudioLaunchSpatialVendor]: OperationReceipt;
  [TerminalCommand.AudioVendorAppInfo]: VendorAppInfo;
  [TerminalCommand.AudioLaunchVendorApp]: OperationReceipt;
  [TerminalCommand.AudioRmeStatus]: RmeOscStatus;
  [TerminalCommand.AudioRmeCommand]: OperationReceipt;
  [TerminalCommand.StateGetSettings]: SettingsRecord;
  [TerminalCommand.StateGetDefaultSettings]: SettingsRecord;
  // Dynamic JSON endpoints
  [TerminalCommand.NaiApps]: Array<Record<string, unknown>>;
  [TerminalCommand.NaiCatalog]: Record<string, unknown> | null;
  [TerminalCommand.NaiActivities]: Array<Record<string, unknown>>;
  [TerminalCommand.NaiCapsules]: Record<string, unknown> | null;
  [TerminalCommand.NaiPrefsGet]: Record<string, unknown>;
  [TerminalCommand.NaiPrefsSet]: Record<string, unknown>;
  [TerminalCommand.NaiAgents]: Record<string, unknown> | null;
  [TerminalCommand.NaiYoutubePlaylists]: Record<string, unknown> | null;
  [TerminalCommand.NaiLocalScore]: number[];
  [TerminalCommand.GetNaiAccountSnapshot]: NaiAccountSnapshot;
  [TerminalCommand.NaiAccountLogin]: void;
  [TerminalCommand.NaiAccountLogout]: NaiAccountSnapshot;
  [TerminalCommand.NaiAccountRefresh]: NaiAccountSnapshot;
  [TerminalCommand.NaiAccountOpenUrl]: void;
  [TerminalCommand.NaiComputeApi]: JsonValue;
  [TerminalCommand.NaiMerchantDisclosure]: JsonValue;
  [TerminalCommand.NaiCommercialConfig]: JsonValue;
  [TerminalCommand.NaiLicenseDeviceStatus]: NaiLicenseDeviceStatus;
}

export interface BusEventPayloadMap {
  [TerminalEvent.GlobalFocusChanged]: FocusedApp;
  [TerminalEvent.SystemMonitorsChanged]: PhysicalMonitor[];
  [TerminalEvent.UserChanged]: User;
  [TerminalEvent.UserFolderChanged]: { ofFolder: FolderType; content: string[] };
  [TerminalEvent.UserAppWindowsChanged]: UserAppWindow[];
  [TerminalEvent.StartMenuItemsChanged]: StartMenuItem[];
  [TerminalEvent.MediaSessions]: MediaPlayer[];
  [TerminalEvent.MediaDevices]: [MediaDevice[], MediaDevice[]];
  [TerminalEvent.AudioHardwareProfilesChanged]: AudioHardwareProfile[];
  [TerminalEvent.BluetoothDevicesChanged]: BluetoothDevice[];
  [TerminalEvent.FocusPredictionChanged]: FocusPredictionState;
  [TerminalEvent.FocusPredictionDiagnosticsChanged]: FocusPredictionDiagnostics;
  [TerminalEvent.StateSettingsChanged]: SettingsRecord;
  [TerminalEvent.WidgetTriggered]: WidgetTriggerArgs;
  [TerminalEvent.WidgetDismissed]: string;
  [TerminalEvent.NaiAccountChanged]: NaiAccountSnapshot;
  [TerminalEvent.NaiLusiWidgetsEvent]: Record<string, unknown>;
}

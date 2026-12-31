import type { ScreenControlMode, VideoQuality, FrameRate, TouchPreferences } from "./preferences";

export interface DesktopChoice {
  standby_supported?: boolean;
  setup?: "required" | "pending" | "declined" | "failed" | "restart_required" | "console_required" | "no_output";
  shared_session?: boolean;
  mode: string;
  label: string;
  available: boolean;
  reason?: string;
}

export interface DesktopOutput {
  name: string;
  width: number;
  height: number;
  scale?: number;
  x?: number;
  y?: number;
  description?: string;
}

export interface ControlState {
  ready: boolean;
  standby?: boolean;
  toggleStandby?: () => void;
  authorizationPending?: boolean;
  protectedDesktop?: boolean;
  reconnectPortal?: () => void;
  clipboardLocked?: boolean;
  upload?: import("./uploads").UploadTarget;
  fileSession?: string;
  remoteClipboardUnavailable?: boolean;
  windowsInputRestricted?: boolean;
  requestSecurityOptions?: () => void;
  switchApp?: () => void;
  sendCommandSpace?: () => void;
  sendInputSourceShortcut?: () => void;
  inputSourceShortcut?: "windows" | "macos";
  switchAppShortcut?: string;
  waitingForFrame?: boolean;
  retainedFrame?: boolean;
  recovery?: { showAfter: number; retryAt: number; retry: () => void };
  wanted: boolean;
  audioAvailable: boolean;
  legacyWindowsAudio?: boolean;
  retryMacAudio?: () => void;
  audioEnabled: boolean;
  resizeAvailable: boolean;
  desktopMode: string;
  switchingDesktop: boolean;
  refreshingDesktops: boolean;
  virtualDisplayNotice?: string;
  choices: DesktopChoice[];
  outputs: DesktopOutput[];
}


export interface SessionView {
  mode: "fit" | "original" | "manual";
  fullscreen: boolean;
  quality: VideoQuality;
  fps: FrameRate;
  presetFallback?: string;
  width: number;
  height: number;
  keyboardCaptured: boolean;
  remoteInput?: boolean;
  macCursor?: "always" | "system";
  version: string;
  output: string;
}

export interface ConnectionReading {
  idle?: boolean;
  fps?: number;
  hz?: number;
  rtt?: number;
}
export type MeterListeners = Record<"overlay" | "details", Set<(sample: ConnectionReading) => void>>;

export interface ClientOptions {
  meters?: MeterListeners;
  opening?: { started: number; socket?: WebSocket };
  lightBook?: boolean;
  touch?: () => TouchPreferences;
  screenControl?: ScreenControlMode;
  onLandscape?: (active: boolean) => void;
  onStatus?: (id: "state" | "performance" | "video-details" | "message" | "desktop-status", text: string) => void;
  onSessionView?: (view: SessionView) => void;
  translate?: (text: string) => string;
  onControls?: (state: ControlState) => void;
  onClipboardState?: (state: import("./clipboard-relay").ClipboardState) => void;
  onSecurityNotice?: (text: string) => void;
  onOwnership?: (state: "busy" | "replaced" | "unavailable" | null) => void;
  onToolsOpen?: (open: boolean, focus: boolean) => void;
  isToolsOpen?: () => boolean;
  dismissMobilePanel?: () => boolean;
}

export interface Elements {
  desktop: HTMLCanvasElement;
  "remote-cursor": HTMLImageElement;
  "mobile-input": HTMLTextAreaElement;
  "mobile-shortcuts": HTMLElement;
  "landscape-keyboard": HTMLButtonElement;
  "mobile-fullscreen-exit": HTMLButtonElement;
  "mobile-fullscreen-rotate": HTMLButtonElement;
  viewport: HTMLElement;
  width: HTMLInputElement;
  height: HTMLInputElement;
  "video-codec": HTMLSelectElement;
  "video-quality": HTMLSelectElement;
  "frame-rate": HTMLSelectElement;
  "desktop-source": HTMLSelectElement;
  "monitor-source": HTMLSelectElement;
  "apply-size": HTMLButtonElement;
  "keyboard-capture": HTMLButtonElement;
  audio: HTMLButtonElement;
  connection: HTMLButtonElement;
  "takeover-connection": HTMLButtonElement;
  "mode-fit": HTMLButtonElement;
  "mode-actual": HTMLButtonElement;
  fullscreen: HTMLButtonElement;
  "tools-toggle": HTMLButtonElement;
  "clipboard-toggle": HTMLButtonElement;
  "settings-toggle": HTMLButtonElement;
  tools: HTMLElement;
  "tool-panel": HTMLElement;
  resize: HTMLFormElement;
  "desktop-controls": HTMLElement;
  "monitor-controls": HTMLElement;
  "desktop-status": HTMLElement;
  "keyboard-state": HTMLElement;
  "video-details": HTMLElement;
  "encoder-backend": HTMLSelectElement;
  "encoder-status": HTMLElement;
  performance: HTMLElement;
  message: HTMLElement;
  state: HTMLElement;
  "software-version": HTMLElement;
  "display-mode": HTMLElement;
}

declare global {
  interface Navigator {
    audioSession?: { type: string };
    keyboard?: { lock: (keyCodes?: string[]) => Promise<void>; unlock: () => void };
  }
  interface Window {
    webkitAudioContext?: typeof AudioContext;
  }
}

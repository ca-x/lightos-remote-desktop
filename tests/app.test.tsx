import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../web/src/App";
import { createClient } from "../web/src/client";
import i18n from "../web/src/i18n";

vi.mock("../web/src/client", () => ({ createClient: vi.fn() }));
const destroy = vi.fn();
const refreshLanguage = vi.fn();
const prepareTools = vi.fn();
const toggleLandscape = vi.fn();
const showSystemKeyboard = vi.fn();
const setRemoteInput = vi.fn();

beforeEach(async () => {
  vi.clearAllMocks();
  localStorage.clear();
  await i18n.changeLanguage("en");
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  vi.mocked(createClient).mockImplementation((options) => {
    let landscape = false;
    toggleLandscape.mockImplementation(() => options?.onLandscape?.(landscape = !landscape));
    expect(document.getElementById("tools-toggle")).not.toBeNull();
    expect(document.getElementById("tool-panel")).not.toBeNull();
    setRemoteInput.mockImplementation(value => options?.onSessionView?.({
      mode: "fit", fullscreen: false, strategy: "auto", transport: "auto", width: 1280, height: 720,
      keyboardCaptured: false, remoteInput: value, version: "", output: "",
    }));
    return { destroy, disconnect: vi.fn(), refreshLanguage, prepareTools, refreshDesktops: async () => {}, setLightBook: vi.fn(), setRemoteInput, setClipboardSync() {}, setMacCursor() {}, setScreenControl() {}, toggleLandscape, switchLightBookPanel() {}, showSystemKeyboard, layoutMobile() {} };
  });
});

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe("React shell and settings drawer", () => {
  it("waits for persistent client controls and creates exactly one client during effect replay", async () => {
    const view = render(<StrictMode><App /></StrictMode>);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    expect(within(drawer).getAllByRole("tab").map(tab => tab.textContent)).toEqual(["Display", "General"]);
    expect(within(drawer).getByRole("tab", { name: "Display", selected: true })).toBeDefined();
    expect(within(drawer).getByRole("switch", { name: "Fit picture to screen", checked: false })).toBeDefined();
    expect(within(drawer).getByRole("switch", { name: "Play remote audio" })).toBeDefined();
    view.unmount();
    expect(destroy).toHaveBeenCalledTimes(1);
  });

  it("cancels initialization when unmounted before the next frame", async () => {
    const view = render(<App />);
    view.unmount();
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(createClient).not.toHaveBeenCalled();
  });

  it("changes language without exposing a theme selector or restarting the remote client", async () => {
    localStorage.setItem("lightos-desktop-theme", "light");
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(drawer).getByRole("tab", { name: "General" }));
    fireEvent.change(document.getElementById("language")!, { target: { value: "zh" } });
    await waitFor(() => expect(document.documentElement.lang).toBe("zh-CN"));
    expect(screen.getByRole("dialog", { name: "设置" })).toBe(drawer);
    expect(within(drawer).getByRole("tab", { name: "通用", selected: true })).toBeDefined();
    expect(screen.queryByRole("button", { name: "主题" })).toBeNull();
    expect(localStorage.getItem("lightos-desktop-language")).toBe("zh");
    expect(localStorage.getItem("lightos-desktop-theme")).toBe("light");
    expect(createClient).toHaveBeenCalledTimes(1);
    expect(destroy).not.toHaveBeenCalled();
  });
  it("keeps client controls mounted while settings are closed and preserves values across tabs", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    for (const id of ["video-codec", "encoder-backend", "width", "height", "shortcut-key"]) expect(document.getElementById(id)).not.toBeNull();
    const width = document.getElementById("width") as HTMLInputElement;
    width.value = "1920";
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(drawer).getByRole("tab", { name: "General" }));
    expect(within(drawer).getByRole("tab", { name: "General", selected: true })).toBeDefined();
    fireEvent.click(within(drawer).getByRole("tab", { name: "Display" }));
    expect(document.getElementById("width")).toBe(width);
    expect(width.value).toBe("1920");
    fireEvent.click(within(drawer).getByRole("button", { name: "Close desktop tools" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull());
    expect(document.getElementById("width")).toBe(width);
    expect(createClient).toHaveBeenCalledTimes(1);
  });

  it("switches mobile to the same drawer without rebinding session controls", async () => {
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Android", platform: "Linux", languages: ["en-US"] });
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    const dock = document.getElementById("mobile-shortcuts")!;
    const handle = document.getElementById("tools-toggle");
    const width = document.getElementById("width") as HTMLInputElement;
    const codec = document.getElementById("video-codec");
    const clipboard = document.getElementById("text") as HTMLTextAreaElement;
    expect(screen.queryByRole("button", { name: "Open desktop tools" })).toBeNull();
    width.value = "1920";
    clipboard.value = "draft";
    fireEvent.click(document.getElementById("tab-settings")!);
    const mobilePicker = within(dock).getByRole("group", { name: "Controls" });
    expect(within(mobilePicker).getByRole("button", { name: "Mobile", pressed: true })).toBeDefined();
    fireEvent.click(within(mobilePicker).getByRole("button", { name: "PC", pressed: false }));
    expect(toggleLandscape).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Open desktop tools" })).toBe(handle);
    fireEvent.click(handle!);
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    expect(within(drawer).getAllByRole("tab").map(tab => tab.textContent)).toEqual(["Display", "General"]);
    const picker = within(drawer).getByRole("group", { name: "Controls" });
    const keyboard = within(drawer).getByRole("button", { name: "Open system keyboard" });
    expect(within(picker).getByRole("button", { name: "PC", pressed: true })).toBeDefined();
    expect(picker.className).toBe(mobilePicker.className);
    expect(picker.parentElement?.nextElementSibling).toBe(keyboard);
    expect(keyboard.parentElement?.classList.contains("desktop-drawer-rows")).toBe(true);
    expect(keyboard.classList.contains("desktop-drawer-row")).toBe(true);
    expect(keyboard.closest("section")?.nextElementSibling).toBe(within(drawer).getByRole("region", { name: "Picture" }));
    expect(within(drawer).getByRole("switch", { name: "Fit picture to screen" })).toBeDefined();
    expect(document.querySelector(".remote-toolbar, .session-menubar, .settings-tabs")).toBeNull();
    fireEvent.click(within(drawer).getByRole("tab", { name: "General" }));
    expect(within(drawer).getByRole("button", { name: "Shortcut toolbar settings" })).toBeDefined();
    expect(within(drawer).queryByRole("textbox", { name: "Text input / clipboard" })).toBeNull();
    expect(clipboard.value).toBe("draft");
    fireEvent.click(within(drawer).getByRole("tab", { name: "Display" }));
    expect(document.getElementById("width")).toBe(width);
    expect(width.value).toBe("1920");
    expect(document.getElementById("video-codec")).toBe(codec);
    fireEvent.click(within(picker).getByRole("button", { name: "PC", pressed: true }));
    expect(toggleLandscape).toHaveBeenCalledTimes(1);
    fireEvent.click(within(picker).getByRole("button", { name: "Mobile", pressed: false }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull());
    expect(toggleLandscape).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("button", { name: "Open desktop tools" })).toBeNull();
    expect(document.getElementById("width")).toBe(width);
    expect(document.getElementById("text")).toBe(clipboard);
    expect(createClient).toHaveBeenCalledTimes(1);
  });

  it("hands the keyboard row's tap to the system keyboard after closing the mobile PC drawer", async () => {
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "iPhone", platform: "iPhone", languages: ["en-US"] });
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    const session = vi.mocked(createClient).mock.calls[0][0]!;
    fireEvent.click(document.getElementById("tab-settings")!);
    fireEvent.click(screen.getByRole("button", { name: "PC" }));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    const keyboard = within(drawer).getByRole<HTMLButtonElement>("button", { name: "Open system keyboard" });
    expect(keyboard.disabled).toBe(true);
    act(() => session.onControls?.({ ready: true, wanted: true, audioAvailable: false, audioEnabled: false,
      resizeAvailable: true, desktopMode: "virtual", switchingDesktop: false, refreshingDesktops: false, choices: [], outputs: [] }));
    expect(keyboard.disabled).toBe(false);
    fireEvent.click(within(drawer).getByRole("tab", { name: "General" }));
    const inputMode = within(drawer).getByRole("switch", { name: "Use remote input method", checked: true });
    fireEvent.click(inputMode);
    expect(setRemoteInput).toHaveBeenLastCalledWith(false);
    expect(within(drawer).getByRole("switch", { name: "Use remote input method", checked: false })).toBe(inputMode);
    fireEvent.click(inputMode);
    expect(setRemoteInput).toHaveBeenLastCalledWith(true);
    fireEvent.click(within(drawer).getByRole("tab", { name: "Display" }));
    showSystemKeyboard.mockImplementationOnce(() => expect(session.isToolsOpen?.()).toBe(false));
    fireEvent.click(keyboard);
    expect(showSystemKeyboard).toHaveBeenCalledOnce();
    expect(toggleLandscape).toHaveBeenCalledOnce();
    expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull();
  });

  it("dismisses the portalled list when closing the drawer", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(drawer).getByRole("button", { name: "Streaming strategy" }));
    await screen.findByRole("listbox");
    fireEvent.click(within(drawer).getByRole("button", { name: "Close desktop tools" }));
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(within(drawer).getByRole("button", { name: "Streaming strategy" }).getAttribute("aria-expanded")).toBe("false");
  });

  it("keeps the mobile-only controls out of the PC drawer, even on a touchscreen PC", async () => {
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Windows NT 10.0", platform: "Win32", languages: ["en-US"] });
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    expect(within(drawer).queryByRole("group", { name: "Controls" })).toBeNull();
    expect(within(drawer).queryByRole("button", { name: "Open system keyboard" })).toBeNull();
    expect(within(drawer).queryByRole("switch", { name: "Shortcut toolbar" })).toBeNull();
    expect(within(drawer).getByRole("button", { name: "Fullscreen" })).toBeTruthy();
    expect(within(drawer).getByRole("button", { name: "Video transport" })).toBeTruthy();
    fireEvent.click(within(drawer).getByRole("tab", { name: "General" }));
    const files = within(drawer).getByRole("region", { name: "Files" });
    expect(within(files).queryByRole("button", { name: "Upload folder" })).toBeNull();
    for (const name of ["Upload files", "Download files"]) {
      expect(within(files).getByRole("button", { name })).toBeDefined();
    }
    expect(within(drawer).getByRole("switch", { name: "Use remote input method" })).toBeDefined();
    expect(within(drawer).getByRole("switch", { name: "Automatically sync clipboard across devices" })).toBeDefined();
    expect(within(drawer).queryByRole("button", { name: "Shortcut toolbar settings" })).toBeNull();
    expect(document.getElementById("text")).toBeNull();
    expect(screen.getAllByRole("dialog")).toEqual([drawer]);
    expect(within(drawer).getByRole("heading", { name: "LightOS Remote Desktop" })).toBeTruthy();
    expect(within(drawer).getByRole("link", { name: "Source code" }).getAttribute("href")).toBe("https://github.com/ca-x/lightos-remote-desktop");
    expect(within(drawer).getByRole("link", { name: "Release notes" }).getAttribute("href")).toContain("/releases");
    expect(within(drawer).getByText("PolyForm Noncommercial License 1.0.0")).toBeTruthy();
  });

});

it("lets a phone choose the full keyboard without leaving the settings panel", async () => {
  vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Android", platform: "Linux", languages: ["en-US"], language: "en-US" });
  vi.stubGlobal("innerWidth", 390);
  render(<App />);
  await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
  const dock = document.getElementById("mobile-shortcuts")!;
  expect(within(dock).getAllByRole("tab").map(tab => tab.id)).toEqual(["tab-trackpad", "tab-keyboard", "tab-settings"]);
  expect(dock.dataset.panel).toBe("trackpad");
  expect(document.activeElement).not.toBe(document.getElementById("mobile-input"));
  fireEvent.click(document.getElementById("tab-settings")!);
  expect(within(dock).getByRole("button", {name:"System keyboard"}).getAttribute("aria-pressed")).toBe("true");
  fireEvent.click(within(dock).getByRole("button", {name:"Full keyboard"}));
  expect(localStorage.getItem("lightos-desktop-lightbook")).toBe("on");
  expect(dock.dataset.panel).toBe("settings");
  fireEvent.click(document.getElementById("tab-keyboard")!);
  expect(within(document.querySelector(".lightbook-deck") as HTMLElement).getAllByRole("button",{name:"Super"})).toHaveLength(2);
});

it("sends the Android app switch action once, without treating the click as Shift", async () => {
  vi.stubGlobal("navigator", {maxTouchPoints:5,userAgent:"Android",platform:"Linux",languages:["en-US"],language:"en-US"});
  render(<App/>);
  await waitFor(()=>expect(createClient).toHaveBeenCalledTimes(1));
  const callbacks=vi.mocked(createClient).mock.calls[0][0]!;
  const switchApp=vi.fn();
  const state={ready:true,wanted:true,audioAvailable:false,audioEnabled:false,resizeAvailable:false,desktopMode:"physical",
    switchingDesktop:false,refreshingDesktops:false,choices:[],outputs:[],switchApp,switchAppShortcut:"Ctrl+Alt+Tab"};
  await act(async()=>callbacks.onControls?.(state));
  fireEvent.click(document.getElementById("tab-settings")!);
  const action=screen.getByRole("button",{name:/^Switch remote app\s*Ctrl\+Alt\+Tab$/});
  fireEvent.click(action);
  expect(switchApp.mock.calls).toEqual([[]]);
  await act(async()=>callbacks.onControls?.({...state,switchingDesktop:true}));
  fireEvent.click(action);
  expect(switchApp).toHaveBeenCalledTimes(1);
});

it("retains the selected panel when replacing tabs with shortcuts and synchronizes audio", async () => {
  vi.stubGlobal("navigator", { maxTouchPoints:5,userAgent:"Android",platform:"Linux",languages:["en-US"],language:"en-US" });
  render(<App/>);await waitFor(()=>expect(createClient).toHaveBeenCalledTimes(1));
  const dock = document.getElementById("mobile-shortcuts")!;
  const toggle = dock.querySelector(".dock-toggle")!;
  fireEvent.click(document.getElementById("tab-settings")!);
  fireEvent.click(toggle);
  expect(dock.dataset.keys).toBe("true");
  expect(dock.dataset.panel).toBe("settings");
  fireEvent.click(toggle);
  expect(dock.dataset.keys).toBe("false");
  const sound = dock.querySelector<HTMLInputElement>(".touch-option input[role=switch]")!;
  expect(sound.disabled).toBe(true);
  const callbacks=vi.mocked(createClient).mock.calls[0][0]!;
  await act(async()=>callbacks.onControls?.({ready:true,wanted:true,audioAvailable:true,audioEnabled:true,resizeAvailable:true,desktopMode:"virtual",switchingDesktop:false,refreshingDesktops:false,choices:[],outputs:[]}));
  expect(sound.disabled).toBe(false);
  expect(sound.checked).toBe(true);
});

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
const rotateMobile = vi.fn();
const showSystemKeyboard = vi.fn();
const setRemoteInput = vi.fn();

beforeEach(async () => {
  vi.clearAllMocks();
  localStorage.clear();
  await i18n.changeLanguage("en");
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  vi.mocked(createClient).mockImplementation((options) => {
    expect(document.getElementById("tools-toggle")).not.toBeNull();
    expect(document.getElementById("tool-panel")).not.toBeNull();
    setRemoteInput.mockImplementation(value => options?.onSessionView?.({
      mode: "fit", fullscreen: false, quality: "auto", fps: "60", width: 1280, height: 720,
      keyboardCaptured: false, remoteInput: value, version: "", output: "",
    }));
    return { destroy, disconnect: vi.fn(), refreshLanguage, prepareTools, refreshDesktops: async () => {}, setLightBook: vi.fn(), setRemoteInput, rotateMobile, toggleLandscape() {}, selectCustomResolution() {}, setClipboardSync() {}, setMacCursor() {}, setScreenControl() {}, switchLightBookPanel() {}, showSystemKeyboard, layoutMobile() {} };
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
    expect(within(drawer).getByRole("button", { name: "Fit window", pressed: false })).toBeDefined();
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

  it("follows browser language changes in place without exposing a language or theme selector", async () => {
    localStorage.setItem("lightos-desktop-theme", "light");
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(drawer).getByRole("tab", { name: "General" }));
    expect(document.getElementById("language")).toBeNull();
    vi.stubGlobal("navigator", { languages: ["zh-CN"], language: "zh-CN", userAgent: "", platform: "" });
    fireEvent(window, new Event("languagechange"));
    await waitFor(() => expect(document.documentElement.lang).toBe("zh-CN"));
    expect(screen.getByRole("dialog", { name: "设置" })).toBe(drawer);
    expect(within(drawer).getByRole("tab", { name: "通用", selected: true })).toBeDefined();
    expect(screen.queryByRole("button", { name: "主题" })).toBeNull();
    expect(localStorage.getItem("lightos-desktop-language")).toBeNull();
    expect(localStorage.getItem("lightos-desktop-theme")).toBe("light");
    expect(createClient).toHaveBeenCalledTimes(1);
    expect(destroy).not.toHaveBeenCalled();
  });
  it("keeps client controls mounted while settings are closed and preserves values across tabs", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    for (const id of ["video-codec", "encoder-backend", "width", "height", "video-quality", "frame-rate"]) expect(document.getElementById(id)).not.toBeNull();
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

  it("keeps mobile controls on rotation without rebinding session controls", async () => {
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Android", platform: "Linux", languages: ["en-US"] });
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    const dock = document.getElementById("mobile-shortcuts")!;
    const width = document.getElementById("width") as HTMLInputElement;
    const codec = document.getElementById("video-codec");
    width.value = "1920";
    const actions = document.getElementById("tab-settings")!;
    fireEvent.click(actions);
    expect(within(dock).queryByRole("group", { name: "Controls" })).toBeNull();
    expect(within(dock).getByRole("group", { name: "Resolution" })).toBeDefined();
    fireEvent.click(actions);
    fireEvent.click(within(dock).getByRole("button", { name: "Rotate screen" }));
    expect(rotateMobile).toHaveBeenCalledOnce();
    expect(dock.dataset.panel).toBe("closed");
    expect(screen.queryByRole("button", { name: "Open desktop tools" })).toBeNull();
    fireEvent.click(actions);
    expect(within(dock).getByRole("button", { name: "Shortcut toolbar settings" })).toBeDefined();
    expect(document.getElementById("width")).toBe(width);
    expect(width.value).toBe("1920");
    expect(document.getElementById("video-codec")).toBe(codec);
    expect(document.getElementById("text")).toBeNull();
    expect(createClient).toHaveBeenCalledTimes(1);
  });

  it("hands the keyboard row's tap to the system keyboard after closing the mobile PC drawer", async () => {
    vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "iPhone", platform: "iPhone", languages: ["en-US"] });
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    const session = vi.mocked(createClient).mock.calls[0][0]!;
    act(() => session.onLandscape?.(true));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    expect(within(drawer).queryByRole("group", { name: "Controls" })).toBeNull();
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
    expect(rotateMobile).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull();
  });

  it("dismisses the portalled list when closing the drawer", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const drawer = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(drawer).getByRole("button", { name: "Video quality" }));
    await screen.findByRole("listbox");
    fireEvent.click(within(drawer).getByRole("button", { name: "Close desktop tools" }));
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(within(drawer).getByRole("button", { name: "Video quality" }).getAttribute("aria-expanded")).toBe("false");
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
    expect(within(drawer).queryByRole("button", { name: "Video transport" })).toBeNull();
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

it("opens mobile input from the rail and switches tabs without reopening settings", async () => {
  vi.stubGlobal("navigator", { maxTouchPoints: 5, userAgent: "Android", platform: "Linux", languages: ["en-US"], language: "en-US" });
  vi.stubGlobal("innerWidth", 390);
  render(<App />);
  await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
  const dock = document.getElementById("mobile-shortcuts")!;
  const callbacks = vi.mocked(createClient).mock.calls[0][0]!;
  await act(async()=>callbacks.onControls?.({ready:true,wanted:true,audioAvailable:true,audioEnabled:false,resizeAvailable:true,desktopMode:"virtual",switchingDesktop:false,refreshingDesktops:false,choices:[],outputs:[]}));
  expect(dock.dataset.panel).toBe("closed");
  expect(within(dock).queryByRole("tab")).toBeNull();
  expect(document.activeElement).not.toBe(document.getElementById("mobile-input"));
  expect(within(dock).getAllByRole("button").map(b=>b.textContent)).toEqual(["Rotate screen","Sound","Keyboard","Actions"]);
  fireEvent.click(document.getElementById("open-keyboard")!);
  expect(showSystemKeyboard).toHaveBeenCalled();
  expect(within(dock).getAllByRole("tab").map(tab=>tab.id)).toEqual(["tab-keyboard","tab-trackpad","tab-pc"]);
  fireEvent.click(document.getElementById("tab-trackpad")!);
  expect(dock.dataset.panel).toBe("trackpad");
  fireEvent.click(document.getElementById("tab-pc")!);
  expect(dock.dataset.panel).toBe("pc");
  expect(within(document.querySelector(".lightbook-deck") as HTMLElement).getAllByRole("button",{name:"Command"})).toHaveLength(2);
  fireEvent.click(within(dock).getByRole("button",{name:"Hide"}));
  expect(dock.dataset.panel).toBe("closed");
});

it("offers resolution presets, clipboard sync and collapsed session details in mobile settings", async () => {
  vi.stubGlobal("navigator", {maxTouchPoints:5,userAgent:"Android",platform:"Linux",languages:["en-US"],language:"en-US"});
  render(<App/>);
  await waitFor(()=>expect(createClient).toHaveBeenCalledTimes(1));
  fireEvent.click(document.getElementById("tab-settings")!);
  const dock=within(document.getElementById("mobile-shortcuts")!);
  expect(dock.queryByRole("heading",{name:"Input"})).toBeNull();
  expect(dock.queryByRole("button",{name:/Switch remote app/})).toBeNull();
  expect(dock.getByRole("switch",{name:"Automatically sync clipboard across devices"})).toBeDefined();
  expect(dock.getByText("Connection information").closest("details")?.open).toBe(false);
  const scale = dock.getByRole("group",{name:"Resolution"});
  const custom = within(scale).getByRole("button",{name:"Custom"});
  expect(custom.getAttribute("aria-expanded")).toBe("false");
  expect(dock.queryByRole("combobox",{name:"Resolution"})).toBeNull();
  const callbacks = vi.mocked(createClient).mock.calls[0][0]!;
  await act(async()=>callbacks.onSessionView?.({
    mode:"manual", fullscreen:false, quality:"auto", fps:"60", width:1920, height:1080,
    keyboardCaptured:false, version:"", output:"",
  }));
  expect(custom.getAttribute("aria-expanded")).toBe("true");
  const presets = dock.getByRole("combobox",{name:"Resolution"}) as HTMLSelectElement;
  expect(presets.value).toBe("1920×1080");
  expect(Array.from(presets.options).filter(item=>!item.disabled).map(item=>item.value))
    .toEqual(["1280×720","1600×900","1920×1080","2560×1440","3840×2160","1080×1920"]);
  expect(dock.queryByRole("spinbutton")).toBeNull();
  expect(dock.queryByRole("button",{name:"Apply resolution"})).toBeNull();
});

it("keeps the actions sheet open when toggling shortcuts and synchronizes sound with the rail", async () => {
  vi.stubGlobal("navigator", { maxTouchPoints:5,userAgent:"Android",platform:"Linux",languages:["en-US"],language:"en-US" });
  render(<App/>);await waitFor(()=>expect(createClient).toHaveBeenCalledTimes(1));
  const dock = document.getElementById("mobile-shortcuts")!;
  fireEvent.click(document.getElementById("tab-settings")!);
  expect(within(dock).getByRole("link",{name:"Return home"})).toBeTruthy();
  const toggle = within(dock).getByRole("switch",{name:"Shortcut toolbar"});
  fireEvent.click(toggle);
  expect(dock.dataset.keys).toBe("true");
  expect(dock.dataset.panel).toBe("settings");
  fireEvent.click(toggle);
  expect(dock.dataset.keys).toBe("false");
  const sound = within(dock).getByRole("switch",{name:"Sound"}) as HTMLInputElement;
  expect(sound.disabled).toBe(true);
  const callbacks=vi.mocked(createClient).mock.calls[0][0]!;
  await act(async()=>callbacks.onControls?.({ready:true,wanted:true,audioAvailable:true,audioEnabled:true,resizeAvailable:true,desktopMode:"virtual",switchingDesktop:false,refreshingDesktops:false,choices:[],outputs:[]}));
  expect(sound.disabled).toBe(false);
  expect(sound.checked).toBe(true);
  expect(within(dock).getByRole("button",{name:"Sound",pressed:true})).toBeTruthy();
});

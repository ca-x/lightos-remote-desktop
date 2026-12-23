import { StrictMode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../web/src/App";
import { createClient } from "../web/src/client";
import i18n from "../web/src/i18n";

vi.mock("../web/src/client", () => ({ createClient: vi.fn() }));
const destroy = vi.fn();
const refreshLanguage = vi.fn();
const layoutTools = vi.fn();

beforeEach(async () => {
  vi.clearAllMocks();
  localStorage.clear();
  await i18n.changeLanguage("en");
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
  vi.mocked(createClient).mockImplementation(() => {
    expect(document.getElementById("tools-toggle")).not.toBeNull();
    expect(document.getElementById("tool-panel")).not.toBeNull();
    return { destroy, disconnect: vi.fn(), refreshLanguage, layoutTools, refreshDesktops: async () => {}, setLightBook: vi.fn(), setRemoteInput() {}, setMacCursor() {}, setScreenControl() {}, toggleLandscape() {}, switchLightBookPanel() {}, showSystemKeyboard() {}, layoutMobile() {} };
  });
});

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe("React shell, menus and dialog lifecycle", () => {
  it("waits for persistent client controls and creates exactly one client during effect replay", async () => {
    const view = render(<StrictMode><App /></StrictMode>);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    expect(screen.queryByRole("menuitemcheckbox", { name: "Fit window" })).toBeNull();
    fireEvent.pointerDown(screen.getByRole("menuitem", { name: "Display" }), { button: 0, ctrlKey: false });
    expect(await screen.findByRole("menuitemcheckbox", { name: "Fit window", checked: false })).toBeDefined();
    expect(screen.getByRole("menuitemcheckbox", { name: "Actual size", checked: false })).toBeDefined();
    expect(screen.queryByText("Show entire desktop")).toBeNull();
    view.unmount();
    expect(destroy).toHaveBeenCalledTimes(1);
  });

  it("cancels initialization when unmounted before the next frame", async () => {
    const view = render(<App />);
    view.unmount();
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(createClient).not.toHaveBeenCalled();
  });

  it("changes language and theme without restarting the remote client", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(settings).getByRole("tab", { name: "Appearance & language" }));
    fireEvent.change(document.getElementById("language")!, { target: { value: "zh" } });
    await waitFor(() => expect(document.documentElement.lang).toBe("zh-CN"));
    expect(screen.getByRole("dialog", { name: "设置" })).toBeDefined();
    fireEvent.change(document.getElementById("theme")!, { target: { value: "dark" } });
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(localStorage.getItem("lightos-desktop-language")).toBe("zh");
    expect(localStorage.getItem("lightos-desktop-theme")).toBe("dark");
    expect(createClient).toHaveBeenCalledTimes(1);
    expect(destroy).not.toHaveBeenCalled();
  });
  it("keeps client controls mounted while settings are closed and preserves values across tabs", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    for (const id of ["video-codec", "encoder-backend", "width", "height", "text", "shortcut-key"]) expect(document.getElementById(id)).not.toBeNull();
    const width = document.getElementById("width") as HTMLInputElement;
    width.value = "1920";
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(within(settings).getByRole("tab", { name: "Appearance & language" }));
    fireEvent.click(within(settings).getByRole("tab", { name: "Display" }));
    expect(document.getElementById("width")).toBe(width);
    expect(width.value).toBe("1920");
    fireEvent.click(within(settings).getByRole("button", { name: "Close settings" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Settings" })).toBeNull());
    expect(document.getElementById("width")).toBe(width);
    expect(createClient).toHaveBeenCalledTimes(1);
  });

  it("navigates the menu strip with arrows and Home", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    const toolbar = screen.getByRole("toolbar", { name: "Session toolbar" });
    const clipboard = within(toolbar).getByRole("menuitem", { name: "Clipboard" });
    clipboard.focus();
    fireEvent.keyDown(clipboard, { key: "ArrowRight" });
    await waitFor(() => expect(document.activeElement).toBe(within(toolbar).getByRole("menuitem", { name: "Connection information" })));
    fireEvent.keyDown(document.activeElement!, { key: "Home" });
    await waitFor(() => expect(document.activeElement).toBe(within(toolbar).getByRole("menuitem", { name: "Display" })));
  });

  it("dismisses portalled menus when collapsing the parent toolbar", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    fireEvent.pointerDown(screen.getByRole("menuitem", { name: "Display" }), { button: 0, ctrlKey: false });
    await screen.findByRole("menu", { name: "Display" });
    fireEvent.click(document.getElementById("tools-toggle")!);
    await waitFor(() => expect(screen.queryByRole("menu", { name: "Display" })).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    expect(screen.queryByRole("menu", { name: "Display" })).toBeNull();
    expect(screen.getByRole("menuitem", { name: "Display" }).getAttribute("aria-expanded")).toBe("false");
  });

  it.each([
    ["top", "right"], ["bottom", "right"],
    ["left", "right"], ["right", "left"],
  ] as const)("keeps the same directional trigger mounted when toggling at the %s edge", async (edge, expand) => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    act(() => {
      vi.mocked(createClient).mock.calls[0][0]?.onToolbarDock?.(edge);
      vi.mocked(createClient).mock.calls[0][0]?.onToolbarDirection?.(expand);
    });
    const toggle = screen.getByRole("button", { name: "Open desktop tools" });
    expect(toggle.querySelector(".lucide-chevron-right")).not.toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.querySelector(".lucide-chevron-right")).not.toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(document.getElementById("tools-close")).toBeNull();
    fireEvent.click(toggle);
    expect(toggle.querySelector(".lucide-chevron-right")).not.toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(createClient).toHaveBeenCalledTimes(1);
  });

  it("keeps fullscreen directly accessible and About last in Settings with a compact logo", async () => {
    render(<App />);
    await waitFor(() => expect(createClient).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole("button", { name: "Open desktop tools" }));
    expect(screen.getByRole("button", { name: "Fullscreen" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    const tabs = within(settings).getAllByRole("tab");
    expect(tabs.map(tab => tab.textContent)).toEqual(["Display", "Appearance & language", "About"]);
    fireEvent.click(tabs.at(-1)!);
    expect(within(settings).getByRole("heading", { name: "LightOS Remote Desktop" })).toBeTruthy();
    const image = settings.querySelector(".about-brand img")!;
    expect(image.getAttribute("width")).toBe("48");
    expect(image.getAttribute("height")).toBe("48");
    expect(within(settings).getByRole("link", { name: "Release notes" }).getAttribute("href")).toContain("/releases");
    expect(within(settings).getByText("PolyForm Noncommercial License 1.0.0")).toBeTruthy();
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

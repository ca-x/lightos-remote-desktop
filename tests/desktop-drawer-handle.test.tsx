import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { DesktopDrawerHandle } from "../web/src/DesktopDrawerHandle";
import "../web/src/i18n";

const positionKey = "lightos-desktop-drawer-handle-position";

afterEach(() => { cleanup(); localStorage.clear(); });

function setup() {
  const open = vi.fn();
  const view = render(<><canvas id="desktop" tabIndex={0} /><DesktopDrawerHandle enabled open={false} onOpen={open} /></>);
  const picture = view.container.querySelector("canvas")!;
  const handle = view.container.querySelector<HTMLButtonElement>("#tools-toggle")!;
  const rail = handle.parentElement!;
  Object.defineProperty(rail, "clientHeight", { value: 400 });
  Object.defineProperty(handle, "offsetHeight", { value: 48 });
  rail.getBoundingClientRect = () => new DOMRect(600, 0, 34, 400);
  handle.getBoundingClientRect = () => new DOMRect(600, Number(handle.style.getPropertyValue("--drawer-handle-position")) * 352, 34, 48);
  return { open, picture, handle };
}

function pointer(target: HTMLElement | Window, type: string, y: number, buttons: number) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: 612, clientY: y, button: 0, buttons });
  Object.defineProperties(event, { pointerId: { value: 1 }, pointerType: { value: "mouse" }, isPrimary: { value: true } });
  fireEvent(target, event);
}

function pressFromPicture(picture: HTMLCanvasElement, handle: HTMLButtonElement, y: number) {
  picture.focus();
  pointer(handle, "pointerdown", y, 1);
  // The browser's default focus transfer on press blurs the picture, not the window.
  handle.focus();
}

it("opens on the first click when the remote picture had focus", () => {
  const { open, picture, handle } = setup();
  pressFromPicture(picture, handle, 192);
  pointer(handle, "pointerup", 192, 0);
  fireEvent.click(handle, { detail: 1 });
  expect(open).toHaveBeenCalledOnce();
});

it("drags on the first press after using the remote picture without opening on release", () => {
  const { open, picture, handle } = setup();
  pressFromPicture(picture, handle, 192);
  pointer(window, "pointermove", 104, 1);
  expect(handle.getBoundingClientRect().top).toBe(88);
  pointer(handle, "pointerup", 104, 0);
  fireEvent.click(handle, { detail: 1 });
  expect(localStorage.getItem(positionKey)).toBe("0.25");
  expect(open).not.toHaveBeenCalled();
  pressFromPicture(picture, handle, 104);
  pointer(handle, "pointerup", 104, 0);
  fireEvent.click(handle, { detail: 1 });
  expect(open).toHaveBeenCalledOnce();
});

it("ends a pending press if the window itself loses focus", () => {
  const { open, picture, handle } = setup();
  pressFromPicture(picture, handle, 192);
  fireEvent.blur(window);
  pointer(window, "pointermove", 104, 1);
  pointer(handle, "pointerup", 104, 0);
  fireEvent.click(handle, { detail: 1 });
  expect(handle.getBoundingClientRect().top).toBe(176);
  expect(open).not.toHaveBeenCalled();
});

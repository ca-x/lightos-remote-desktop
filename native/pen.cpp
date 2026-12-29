#define WINVER 0x0A00
#define _WIN32_WINNT 0x0A00
#include "pen.h"
#include <windows.h>

static auto createPen =
    reinterpret_cast<decltype(&CreateSyntheticPointerDevice)>(GetProcAddress(
        GetModuleHandleW(L"user32.dll"), "CreateSyntheticPointerDevice"));
static auto injectPen =
    reinterpret_cast<decltype(&InjectSyntheticPointerInput)>(GetProcAddress(
        GetModuleHandleW(L"user32.dll"), "InjectSyntheticPointerInput"));
static auto destroyPen =
    reinterpret_cast<decltype(&DestroySyntheticPointerDevice)>(GetProcAddress(
        GetModuleHandleW(L"user32.dll"), "DestroySyntheticPointerDevice"));

int lrd_pen_supported() { return createPen && injectPen && destroyPen; }
int lrd_pen_send(uintptr_t *device, const LrdPoint *last, const LrdPoint *p) {
  if (!lrd_pen_supported())
    return 0;
  if (!*device)
    *device = reinterpret_cast<uintptr_t>(
        createPen(PT_PEN, 1, POINTER_FEEDBACK_NONE));
  if (!*device)
    return 0;
  POINTER_TYPE_INFO info = {};
  info.type = PT_PEN;
  auto &pen = info.penInfo;
  auto &ptr = pen.pointerInfo;
  ptr.pointerType = PT_PEN;
  ptr.pointerId = 1;
  ptr.ptPixelLocation = {p->x, p->y};
  ptr.pointerFlags = p->contact != last->contact
                         ? (p->contact ? POINTER_FLAG_DOWN : POINTER_FLAG_UP)
                         : POINTER_FLAG_UPDATE;
  if (p->in_range)
    ptr.pointerFlags |= POINTER_FLAG_INRANGE;
  if (p->contact)
    ptr.pointerFlags |= POINTER_FLAG_INCONTACT | POINTER_FLAG_FIRSTBUTTON;
  if (p->eraser)
    pen.penFlags |= PEN_FLAG_INVERTED | PEN_FLAG_ERASER;
  if (p->barrel)
    pen.penFlags |= PEN_FLAG_BARREL;
  pen.penMask = PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y;
  pen.pressure = p->pressure;
  pen.tiltX = p->tilt_x;
  pen.tiltY = p->tilt_y;
  return injectPen(reinterpret_cast<HSYNTHETICPOINTERDEVICE>(*device), &info,
                   1);
}
void lrd_pen_close(uintptr_t device) {
  destroyPen(reinterpret_cast<HSYNTHETICPOINTERDEVICE>(device));
}

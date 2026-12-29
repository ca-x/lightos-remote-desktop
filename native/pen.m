#include "pen.h"
#import <ApplicationServices/ApplicationServices.h>

int lrd_pen_supported(void) { return AXIsProcessTrusted(); }
void lrd_pen_close(uintptr_t device) { (void)device; }
int lrd_pen_send(uintptr_t *device, const LrdPoint *last, const LrdPoint *p) {
  (void)device;
  const CGPoint position = CGPointMake(p->x, p->y);
  if (last->in_range != p->in_range) {
    CGEventRef proximity = CGEventCreate(NULL);
    if (!proximity)
      return 0;
    CGEventSetType(proximity, kCGEventTabletProximity);
    CGEventSetLocation(proximity, position);
    CGEventSetIntegerValueField(proximity, kCGTabletProximityEventDeviceID, 1);
    CGEventSetIntegerValueField(proximity,
                                kCGTabletProximityEventSystemTabletID, 1);
    CGEventSetIntegerValueField(proximity, kCGTabletProximityEventPointerID, 1);
    CGEventSetIntegerValueField(proximity, kCGTabletProximityEventPointerType,
                                p->eraser ? 3 : 1);
    CGEventSetIntegerValueField(
        proximity, kCGTabletProximityEventEnterProximity, p->in_range);
    CGEventPost(kCGHIDEventTap, proximity);
    CFRelease(proximity);
    if (!p->in_range)
      return 1;
  }
  CGEventType type =
      last->contact != p->contact
          ? (p->contact ? kCGEventLeftMouseDown : kCGEventLeftMouseUp)
          : (p->contact ? kCGEventLeftMouseDragged : kCGEventMouseMoved);
  CGEventRef point =
      CGEventCreateMouseEvent(NULL, type, position, kCGMouseButtonLeft);
  if (!point)
    return 0;
  CGEventSetIntegerValueField(point, kCGMouseEventSubtype,
                              kCGEventMouseSubtypeTabletPoint);
  CGEventSetIntegerValueField(point, kCGTabletEventDeviceID, 1);
  CGEventSetIntegerValueField(point, kCGTabletEventPointX, p->x);
  CGEventSetIntegerValueField(point, kCGTabletEventPointY, p->y);
  CGEventSetIntegerValueField(point, kCGTabletEventPointButtons,
                              p->contact | (p->barrel << 1));
  CGEventSetDoubleValueField(point, kCGTabletEventPointPressure,
                             p->pressure / 1024.);
  CGEventSetDoubleValueField(point, kCGMouseEventPressure, p->pressure / 1024.);
  CGEventSetDoubleValueField(point, kCGTabletEventTiltX, p->tilt_x / 90.);
  CGEventSetDoubleValueField(point, kCGTabletEventTiltY, -p->tilt_y / 90.);
  CGEventPost(kCGHIDEventTap, point);
  CFRelease(point);
  return 1;
}

#import <ApplicationServices/ApplicationServices.h>
#import <Foundation/Foundation.h>

static id attribute(AXUIElementRef element, CFStringRef key) {
  CFTypeRef value = NULL;
  if (AXUIElementCopyAttributeValue(element, key, &value) != kAXErrorSuccess)
    return nil;
  return CFBridgingRelease(value);
}

// Never request AXValue, selected text or an accessibility label.
int lrd_text_focus(int *rect) {
  @autoreleasepool {
    if (!AXIsProcessTrusted())
      return 0;
    AXUIElementRef system = AXUIElementCreateSystemWide();
    AXUIElementSetMessagingTimeout(system, 0.25f);
    id item = attribute(system, kAXFocusedUIElementAttribute);
    CFRelease(system);
    if (!item ||
        CFGetTypeID((__bridge CFTypeRef)item) != AXUIElementGetTypeID())
      return 0;
    AXUIElementRef field = (__bridge AXUIElementRef)item;
    AXUIElementSetMessagingTimeout(field, 0.25f);
    NSString *role = attribute(field, kAXRoleAttribute);
    BOOL secure =
        [attribute(field, kAXSubroleAttribute) isEqual:@"AXSecureTextField"];
    if (!secure && ![@[ @"AXTextField", @"AXTextArea", @"AXComboBox" ]
                       containsObject:role])
      return 0;
    if ([attribute(field, kAXEnabledAttribute) isEqual:@NO] ||
        [attribute(field, CFSTR("AXEditable")) isEqual:@NO])
      return 0;
    id pos = attribute(field, kAXPositionAttribute);
    id size = attribute(field, kAXSizeAttribute);
    CGPoint p;
    CGSize s;
    if (pos && size &&
        CFGetTypeID((__bridge CFTypeRef)pos) == AXValueGetTypeID() &&
        CFGetTypeID((__bridge CFTypeRef)size) == AXValueGetTypeID() &&
        AXValueGetValue((__bridge AXValueRef)pos, kAXValueCGPointType, &p) &&
        AXValueGetValue((__bridge AXValueRef)size, kAXValueCGSizeType, &s)) {
      rect[0] = p.x;
      rect[1] = p.y;
      rect[2] = s.width;
      rect[3] = s.height;
    }
    return secure ? 2 : 1;
  }
}

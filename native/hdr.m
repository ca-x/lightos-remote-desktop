#import <AppKit/AppKit.h>
bool lrd_hdr_display(CGDirectDisplayID display) {
  @autoreleasepool {
    if (@available(macOS 15.0, *)) {
      for (NSScreen *screen in NSScreen.screens) {
        if ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] ==
            display)
          return screen
                     .maximumPotentialExtendedDynamicRangeColorComponentValue >
                 1.0;
      }
    }
    return false;
  }
}

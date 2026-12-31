#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#include <stdbool.h>
#include <dlfcn.h>
#include <stdatomic.h>

// After the first display mode query, WindowServer mode lists for newly
// attached displays can stay empty until AppKit processes display events.
// A CFRunLoop alone does not drain those events. Keep AppKit on the main
// thread, without a window or Dock entry. Never wait on the capture thread.
static BOOL servicingDisplays;

bool lrd_prepare_display_events(void) {
  @autoreleasepool {
    if (![NSThread isMainThread])
      return false;
    CFDictionaryRef session = CGSessionCopyCurrentDictionary();
    if (!session)
      return false;
    CFRelease(session);
    [NSApplication sharedApplication];
    [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
    [NSApp finishLaunching];
    servicingDisplays = YES;
    return true;
  }
}

void lrd_run_display_events(void) {
  while (servicingDisplays) {
    @autoreleasepool {
      NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny
                                          untilDate:[NSDate distantFuture]
                                             inMode:NSDefaultRunLoopMode
                                            dequeue:YES];
      if (event && servicingDisplays)
        [NSApp sendEvent:event];
    }
  }
}

void lrd_stop_display_events(void) {
  dispatch_async(dispatch_get_main_queue(), ^{
    servicingDisplays = NO;
    // Wake nextEvent even if no displays change while shutting down.
    [NSApp postEvent:[NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                       location:NSZeroPoint
                                  modifierFlags:0
                                      timestamp:0
                                   windowNumber:0
                                        context:nil
                                        subtype:0
                                          data1:0
                                          data2:0]
             atStart:YES];
  });
}

// These runtime classes are optional. An OS without this SPI must still be
// able to share physical displays. Ownership is limited to one controller.
@protocol DisplaySpec
@property(nonatomic, copy) NSString *name;
@property(nonatomic) unsigned int maxPixelsWide, maxPixelsHigh, vendorID,
    productID, serialNum;
@property(nonatomic) CGSize sizeInMillimeters;
@property(nonatomic, strong) dispatch_queue_t queue;
@end
@protocol DisplayModeSpec
- (instancetype)initWithWidth:(unsigned int)w
                       height:(unsigned int)h
                  refreshRate:(double)hz;
@end
@protocol DisplayConfig
@property(nonatomic, copy) NSArray *modes;
@property(nonatomic) unsigned int hiDPI;
@end
@protocol DisplayHandle
- (instancetype)initWithDescriptor:(id)descriptor;
- (BOOL)applySettings:(id)settings;
- (CGDirectDisplayID)displayID;
@end

static id<DisplayHandle> retained;
static BOOL supported(void) {
  return [NSClassFromString(@"CGVirtualDisplay")
             instancesRespondToSelector:@selector(initWithDescriptor:)] &&
         [NSClassFromString(@"CGVirtualDisplay")
             instancesRespondToSelector:@selector(applySettings:)] &&
         NSClassFromString(@"CGVirtualDisplayDescriptor") &&
         NSClassFromString(@"CGVirtualDisplaySettings") &&
         [NSClassFromString(@"CGVirtualDisplayMode")
             instancesRespondToSelector:@selector(
                                            initWithWidth:height:refreshRate:)];
}

// Mirror an attached monitor from the virtual source. With no monitor the
// virtual source must itself become the primary, never an empty extension.
static CGDirectDisplayID physical;
static CGDisplayModeRef original;
static CGDisplayModeRef applied;
static BOOL virtualPrimary;
static BOOL exclusivePrimary;
static BOOL restoreStandby;
static IOPMAssertionID layoutActivity = kIOPMNullAssertionID;
static IOPMAssertionID idleSleepAssertion = kIOPMNullAssertionID;
// Only this session's disconnected outputs may be re-enabled on release.
static CGDirectDisplayID detached[64];
static atomic_uint detachedCount;
static unsigned primaryHz;
static unsigned mirrorHz;
static BOOL setCanvas(unsigned width, unsigned height, double scale);

// Do not classify an ordinary monitor with an unknown manufacturer as
// headless. Match the complete WindowServer placeholder or our own IDs.
static BOOL virtualOutput(CGDirectDisplayID display) {
  uint32_t vendor = CGDisplayVendorNumber(display);
  uint32_t model = CGDisplayModelNumber(display);
  return (vendor == 0x4c5a && model == 0x4352) ||
         (vendor == 0x756e6b6e && model == 0x76697274); // 'unkn' / 'virt'
}

// During reconfiguration CoreGraphics may return UINT32_MAX for a stale
// display ID, including from its boolean queries.
static BOOL isOnline(CGDirectDisplayID display) {
  return display && display != UINT32_MAX && CGDisplayIsOnline(display) == 1;
}

static BOOL physicalOutput(CGDirectDisplayID display) {
  return isOnline(display) && !virtualOutput(display) &&
         (CGDisplayIsActive(display) == 1 ||
          CGDisplayIsInMirrorSet(display) == 1 ||
          CGDisplayIsAsleep(display) == 1);
}

bool lrd_virtual_output(const char *name) {
  CGDirectDisplayID display = 0;
  return sscanf(name, "display-%u", &display) == 1 && virtualOutput(display);
}

int lrd_virtual_status(void) {
  @autoreleasepool {
    CGDirectDisplayID online[64];
    uint32_t count = 0;
    if (CGGetOnlineDisplayList(64, online, &count) != kCGErrorSuccess)
      return -1;
    int flags = (supported() ? 1 : 0) | (atomic_load(&detachedCount) ? 4 : 0);
    // Mirror sinks are online even though only the source is captured.
    for (uint32_t i = 0; i < count; ++i)
      if (physicalOutput(online[i]))
        return flags | 2;
    return flags;
  }
}

// Like CGVirtualDisplay, this optional WindowServer API is resolved at
// runtime. Never switch off the sole working output or save a permanent
// layout. An app-scoped transaction also rolls back if the process exits.
typedef CGError (*DisplayEnable)(CGDisplayConfigRef, CGDirectDisplayID, bool);
static DisplayEnable displayEnable(void) {
  return (DisplayEnable)dlsym(RTLD_DEFAULT, "CGSConfigureDisplayEnabled");
}

// A display-sleep request applies to the whole console. Never blank an
// awake second monitor or a display whose original state was unknown.
static BOOL monitorsAsleep(void) {
  CGDirectDisplayID ids[64];
  uint32_t count = 0;
  if (CGGetOnlineDisplayList(64, ids, &count) != kCGErrorSuccess)
    return NO;
  BOOL found = NO;
  for (unsigned i = 0; i < count; ++i) {
    if (!physicalOutput(ids[i]))
      continue;
    if (CGDisplayIsAsleep(ids[i]) != 1)
      return NO;
    found = YES;
  }
  return found;
}

static BOOL sleepRestoredMonitors(void) {
  if (monitorsAsleep())
    return YES;
  // Only the display should sleep. Do not change power preferences or
  // schedule a delayed command that could affect the following session.
  @autoreleasepool {
    NSTask *task = [NSTask new];
    task.executableURL = [NSURL fileURLWithPath:@"/usr/bin/pmset"];
    task.arguments = @[ @"displaysleepnow" ];
    task.standardOutput = [NSFileHandle fileHandleWithNullDevice];
    if (![task launchAndReturnError:nil])
      return NO;
    [task waitUntilExit];
    if (task.terminationStatus != 0)
      return NO;
    for (unsigned i = 0; i < 40; ++i) {
      if (monitorsAsleep())
        return YES;
      [NSThread sleepForTimeInterval:.05];
    }
    return NO;
  }
}

static BOOL changeOutputs(const CGDirectDisplayID *ids, unsigned count,
                          BOOL enabled, CGDirectDisplayID primary) {
  DisplayEnable change = displayEnable();
  CGDisplayConfigRef config = NULL;
  if (!change || CGBeginDisplayConfiguration(&config) != kCGErrorSuccess)
    return NO;
  for (unsigned i = 0; i < count; ++i) {
    if (change(config, ids[i], enabled) != kCGErrorSuccess) {
      CGCancelDisplayConfiguration(config);
      return NO;
    }
  }
  if (primary && CGConfigureDisplayOrigin(config, primary, 0, 0) != kCGErrorSuccess) {
    CGCancelDisplayConfiguration(config);
    return NO;
  }
  // WindowServer can block both disabling and re-enabling outputs while
  // the console is asleep. Let the transaction try first; wake only if
  // it stalls. Re-enabling may need to wake a sleeping virtual primary
  // even when the physical monitor was awake before standby.
  if (enabled || (restoreStandby && monitorsAsleep())) {
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    dispatch_group_t group = dispatch_group_create();
    __block IOPMAssertionID recoveryActivity = kIOPMNullAssertionID;
    dispatch_group_async(group, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
      if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC)) &&
          (enabled || monitorsAsleep())) {
        if (enabled)
          IOPMAssertionDeclareUserActivity(CFSTR("Lazycat Remote Restore"),
                                          kIOPMUserActiveLocal, &recoveryActivity);
        else
          IOPMAssertionDeclareUserActivity(CFSTR("Lazycat Remote"),
                                          kIOPMUserActiveRemote, &layoutActivity);
      }
    });
    // A re-enable must survive the virtual display and its app-only
    // layout going away. Do not change the user's saved display settings.
    CGError error = CGCompleteDisplayConfiguration(
        config, enabled ? kCGConfigureForSession : kCGConfigureForAppOnly);
    dispatch_semaphore_signal(done);
    dispatch_group_wait(group, DISPATCH_TIME_FOREVER);
    if (recoveryActivity != kIOPMNullAssertionID)
      IOPMAssertionRelease(recoveryActivity);
    return error == kCGErrorSuccess;
  }
  return CGCompleteDisplayConfiguration(config, kCGConfigureForAppOnly) == kCGErrorSuccess;
}

static BOOL useVirtualOnly(CGDirectDisplayID source) {
  if (!isOnline(source) || CGDisplayIsActive(source) != 1 ||
      CGDisplayIsInMirrorSet(source) || source != retained.displayID)
    return NO;
  CGDirectDisplayID online[64];
  uint32_t count = 0;
  if (CGGetOnlineDisplayList(64, online, &count) != kCGErrorSuccess)
    return NO;
  unsigned n = 0;
  for (uint32_t i = 0; i < count; ++i) {
    if (online[i] != source && physicalOutput(online[i])) {
      if (atomic_load(&detachedCount))
        return NO; // Do not take over a newly attached display.
      detached[n++] = online[i];
    }
  }
  if (!n)
    return CGMainDisplayID() == source;
  if (!changeOutputs(detached, n, NO, source))
    return NO;
  atomic_store(&detachedCount, n);
  return YES;
}

static BOOL outputsRestored(const CGDirectDisplayID *ids, unsigned count) {
  for (unsigned i = 0; i < count; ++i)
    if (!physicalOutput(ids[i]))
      return NO;
  return YES;
}

static BOOL restoreOutputs(void) {
  unsigned n = atomic_load(&detachedCount);
  if (!n)
    return YES;
  if (!outputsRestored(detached, n) && !changeOutputs(detached, n, YES, physical)) {
    // A detached cable must not prevent the remaining outputs recovering.
    for (unsigned i = 0; i < n; ++i)
      if (!physicalOutput(detached[i]))
        changeOutputs(&detached[i], 1, YES, 0);
  }
  // A successful commit can precede HDMI link recovery. Keep the IDs of
  // missing outputs so teardown can retry after removing the virtual primary.
  for (unsigned i = 0; i < 10 && !outputsRestored(detached, n); ++i)
    [NSThread sleepForTimeInterval:.05];
  unsigned missing = 0;
  for (unsigned i = 0; i < n; ++i)
    if (!physicalOutput(detached[i]))
      detached[missing++] = detached[i];
  atomic_store(&detachedCount, missing);
  return missing == 0;
}

static BOOL mirror(CGDirectDisplayID display, CGDirectDisplayID source) {
  CGDisplayConfigRef config = NULL;
  if (CGBeginDisplayConfiguration(&config) != kCGErrorSuccess)
    return NO;
  if (CGConfigureDisplayMirrorOfDisplay(config, display, source) !=
      kCGErrorSuccess) {
    CGCancelDisplayConfiguration(config);
    return NO;
  }
  return CGCompleteDisplayConfiguration(config, kCGConfigureForSession) ==
         kCGErrorSuccess;
}

int lrd_viewport_reset(void) {
  @autoreleasepool {
    @try {
      if (virtualPrimary)
        return setCanvas(1600, 1000, 1) ? 0 : -1;
      if (retained && isOnline(physical) &&
          CGDisplayMirrorsDisplay(physical) == retained.displayID)
        mirror(physical, kCGNullDirectDisplay);
      retained = nil;
      if (original && applied && isOnline(physical)) {
        CGDisplayModeRef current = CGDisplayCopyDisplayMode(physical);
        BOOL unchanged = current && CFEqual(current, applied);
        if (current)
          CGDisplayModeRelease(current);
        if (unchanged && CGDisplaySetDisplayMode(physical, original, NULL) !=
                             kCGErrorSuccess)
          return -1;
      }
      if (original)
        CGDisplayModeRelease(original);
      if (applied)
        CGDisplayModeRelease(applied);
      applied = original = NULL;
      mirrorHz = 0;
      physical = 0;
      return 0;
    } @catch (NSException *exception) {
      retained = nil;
      return -1;
    }
  }
}

// applySettings publishes a set of modes asynchronously. It does not
// guarantee which mode WindowServer chooses, especially after mirroring.
static CGDisplayModeRef copyCanvasMode(CGDirectDisplayID display, unsigned w,
                                       unsigned h, unsigned density) {
  NSDictionary *options = @{
    (__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes : @YES
  };
  CFArrayRef list = CGDisplayCopyAllDisplayModes(
      display, (__bridge CFDictionaryRef)options);
  if (!list)
    return NULL;
  CGDisplayModeRef found = NULL;
  for (CFIndex i = 0; i < CFArrayGetCount(list); ++i) {
    CGDisplayModeRef mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(list, i);
    if (CGDisplayModeGetWidth(mode) == w && CGDisplayModeGetHeight(mode) == h &&
        CGDisplayModeGetPixelWidth(mode) == w * density &&
        CGDisplayModeGetPixelHeight(mode) == h * density) {
      found = CGDisplayModeRetain(mode);
      break;
    }
  }
  CFRelease(list);
  return found;
}

static BOOL canvasMatches(CGDirectDisplayID source, unsigned w, unsigned h,
                          unsigned density) {
  if (CGDisplayIsActive(source) != 1)
    return NO;
  CGSize size = CGDisplayBounds(source).size;
  if (fabs(size.width - w) > 1 || fabs(size.height - h) > 1)
    return NO;
  CGDisplayModeRef mode = CGDisplayCopyDisplayMode(source);
  if (!mode)
    return density == 1; // Some virtual displays only publish bounds.
  BOOL matches = CGDisplayModeGetPixelWidth(mode) == w * density &&
                 CGDisplayModeGetPixelHeight(mode) == h * density;
  CGDisplayModeRelease(mode);
  return matches;
}

static BOOL activateCanvas(id<DisplayHandle> display, unsigned w, unsigned h,
                           unsigned density) {
  CFAbsoluteTime end = CFAbsoluteTimeGetCurrent() + 1.8;
  unsigned stable = 0, attempts = 0;
  while (CFAbsoluteTimeGetCurrent() < end) {
    CGDirectDisplayID source = display.displayID;
    if (isOnline(source)) {
      CGDirectDisplayID parent = CGDisplayMirrorsDisplay(source);
      if (parent == UINT32_MAX) {
        stable = 0;
      } else if (parent) {
        // Never take over a different physical monitor's mirror group.
        stable = 0;
        if (parent != physical || !mirror(source, kCGNullDirectDisplay))
          return NO;
      } else if (!canvasMatches(source, w, h, density)) {
        stable = 0;
        CGDisplayModeRef mode = copyCanvasMode(source, w, h, density);
        if (mode) {
          CGError result = CGDisplaySetDisplayMode(source, mode, NULL);
          CGDisplayModeRelease(mode);
          if (result == kCGErrorSuccess && ++attempts >= 4)
            return NO;
        }
      } else if (exclusivePrimary) {
        if (!atomic_load(&detachedCount)) {
          if (!useVirtualOnly(source))
            return NO;
        }
        int flags = lrd_virtual_status();
        if (flags >= 0 && !(flags & 2) && CGMainDisplayID() == source &&
            CGDisplayIsActive(source) == 1) {
          if (++stable >= 3)
            return YES;
        } else {
          stable = 0;
        }
      } else if (virtualPrimary && !isOnline(physical)) {
        // A headless source has no sink to mirror. Only report success
        // after it has become the actual desktop, never an empty extension.
        CGDirectDisplayID main = CGMainDisplayID();
        physical = 0;
        if (main == source) {
          if (++stable >= 3)
            return YES;
        } else {
          stable = 0;
          if (physicalOutput(main))
            physical = main;
        }
      } else if (CGDisplayMirrorsDisplay(physical) != source) {
        stable = 0;
        if (CGDisplayIsInMirrorSet(physical) || !mirror(physical, source))
          return NO;
      } else if (virtualPrimary && CGMainDisplayID() != source) {
        stable = 0;
      } else if (++stable >= 3) {
        // Mirroring can replace the mode a moment after the call succeeds.
        return YES;
      }
    } else {
      stable = 0;
    }
    [NSThread sleepForTimeInterval:.05];
  }
  return NO;
}

// Sample the selected physical mode before attaching the mirror. A
// ProMotion mode can report zero, in which case ask its own NSScreen.
static unsigned physicalRefresh(CGDirectDisplayID id) {
  CGDisplayModeRef mode = CGDisplayCopyDisplayMode(id);
  double hz = mode ? CGDisplayModeGetRefreshRate(mode) : 0;
  if (mode)
    CGDisplayModeRelease(mode);
  if (hz > 0 && hz <= 1000)
    return MAX(60u, (unsigned)lround(hz));
  if (@available(macOS 12.0, *)) {
    for (NSScreen *screen in NSScreen.screens) {
      if ([screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue] == id)
        return MAX(60u, (unsigned)screen.maximumFramesPerSecond);
    }
  }
  return 60;
}

static BOOL setCanvas(unsigned width, unsigned height, double scale) {
  if (!supported())
    return NO;
  unsigned density = scale >= 2 ? 2 : 1;
  unsigned w = width / density, h = height / density;
  id<DisplayHandle> display = retained;
  if (!display) {
    id<DisplaySpec> desc =
        [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
    desc.name = @"Lazycat Remote";
    desc.queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
    desc.maxPixelsWide = 3840;
    desc.maxPixelsHigh = 3840;
    desc.sizeInMillimeters = CGSizeMake(w * 25.4 / 96, h * 25.4 / 96);
    desc.vendorID = 0x4c5a;
    desc.productID = 0x4352;
    desc.serialNum = virtualPrimary ? 3 : 2;
    display = [[NSClassFromString(@"CGVirtualDisplay") alloc]
        initWithDescriptor:desc];
    if (!display)
      return NO;
  }
  // The mirror also drives the physical cursor. Keep its source at
  // the monitor's cadence independently of the viewer's encode rate.
  if (!virtualPrimary && !mirrorHz)
    mirrorHz = physicalRefresh(physical);
  unsigned preferred = virtualPrimary ? primaryHz : mirrorHz;
  const unsigned rates[] = { preferred, 144, 120, 90, 60 };
  for (size_t i = 0; i < sizeof(rates) / sizeof(rates[0]); ++i) {
    unsigned hz = rates[i];
    if (i && hz >= preferred)
      continue;
    @try {
      id<DisplayConfig> settings =
          [NSClassFromString(@"CGVirtualDisplaySettings") new];
      settings.hiDPI = density == 2;
      id mode = [[NSClassFromString(@"CGVirtualDisplayMode") alloc]
          initWithWidth:w
                 height:h
            refreshRate:hz];
      if (!mode)
        continue;
      settings.modes = @[ mode ];
      if (![display applySettings:settings])
        continue;
    } @catch (NSException *exception) {
      if (hz == 60)
        @throw;
      continue;
    }
    retained = display;
    if (activateCanvas(display, w, h, density))
      return YES;
  }
  return NO;
}

int lrd_virtual_stop(void) {
  BOOL sleepAgain = restoreStandby && (lrd_virtual_status() & 3) == 1 &&
                    atomic_load(&detachedCount) != 0;
  restoreStandby = NO;
  if (layoutActivity != kIOPMNullAssertionID) {
    IOPMAssertionRelease(layoutActivity);
    layoutActivity = kIOPMNullAssertionID;
  }
  BOOL restored = restoreOutputs();
  exclusivePrimary = NO;
  virtualPrimary = NO;
  primaryHz = 0;
  BOOL released = lrd_viewport_reset() == 0;
  if (!restored)
    restored = restoreOutputs();
  if (sleepAgain && restored && released)
    restored = sleepRestoredMonitors();
  if (idleSleepAssertion != kIOPMNullAssertionID) {
    IOPMAssertionRelease(idleSleepAssertion);
    idleSleepAssertion = kIOPMNullAssertionID;
  }
  return released && restored ? 0 : -1;
}

int lrd_virtual_start(char *target, size_t length, unsigned width,
                      unsigned height, double scale, unsigned maxHz,
                      bool standby) {
  @autoreleasepool {
    if (retained || physical || virtualPrimary || !supported() || length < 32)
      return -1;
    if (!restoreOutputs())
      return -5;
    int error = -2;
    @try {
      CGDirectDisplayID main = CGMainDisplayID();
      // WindowServer's headless placeholder disappears as soon as our
      // display becomes primary. It must never be used as a mirror sink.
      physical = physicalOutput(main) ? main : 0;
      primaryHz = MAX(60u, maxHz);
      if (@available(macOS 12.0, *)) {
        for (NSScreen *screen in NSScreen.screens)
          primaryHz = MAX(primaryHz, (unsigned)screen.maximumFramesPerSecond);
      }
      virtualPrimary = YES;
      exclusivePrimary = standby;
      restoreStandby = standby && monitorsAsleep();
      // The controller may already know its backing size when switching
      // desktops. Start there so WindowServer only has to move windows once.
      if ((width && height && setCanvas(width, height, scale)) ||
          setCanvas(1600, 1000, 1)) {
        if (standby &&
            IOPMAssertionCreateWithName(kIOPMAssertionTypePreventUserIdleSystemSleep,
                                        kIOPMAssertionLevelOn, CFSTR("Lazycat Remote"),
                                        &idleSleepAssertion) != kIOReturnSuccess)
          idleSleepAssertion = kIOPMNullAssertionID;
        snprintf(target, length, "display-%u", retained.displayID);
        return 0;
      }
      if (retained)
        error = standby ? -5 : -3;
    } @catch (NSException *exception) {
      // Restore the original console even when the optional SPI throws.
      error = -4;
    }
    lrd_virtual_stop();
    return error;
  }
}

// Some systems refuse virtual sources. Use a real supported mode on the same
// output if it has the requested orientation. Never stretch pixels.
static BOOL nativeMode(unsigned width, unsigned height, double scale) {
  if (!original)
    original = CGDisplayCopyDisplayMode(physical);
  if (!original)
    return NO;
  CFArrayRef list = CGDisplayCopyAllDisplayModes(physical, NULL);
  if (!list)
    return NO;
  CGDisplayModeRef best = NULL;
  double score = INFINITY;
  for (CFIndex i = 0; i < CFArrayGetCount(list); ++i) {
    CGDisplayModeRef mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(list, i);
    size_t w = CGDisplayModeGetWidth(mode), h = CGDisplayModeGetHeight(mode);
    if (!w || !h || (w < h) != (width < height) ||
        !CGDisplayModeIsUsableForDesktopGUI(mode))
      continue;
    double x = log(w * scale / width), y = log(h * scale / height);
    // A mode below the target makes every icon and control larger.
    double cost =
        6 * fabs(x - y) + (x < 0 ? -2 * x : x) + (y < 0 ? -2 * y : y);
    if (cost < score) {
      best = mode;
      score = cost;
    }
  }
  BOOL ok =
      best && CGDisplaySetDisplayMode(physical, best, NULL) == kCGErrorSuccess;
  CFRelease(list);
  if (ok) {
    if (applied)
      CGDisplayModeRelease(applied);
    applied = CGDisplayCopyDisplayMode(physical);
  }
  return ok;
}

int lrd_viewport_apply(const char *name, unsigned width, unsigned height,
                       double scale, char *target, size_t length) {
  @autoreleasepool {
    @try {
      CGDirectDisplayID id = 0;
      if (virtualPrimary) {
        if (sscanf(name, "display-%u", &id) != 1 || !retained ||
            id != retained.displayID || !isOnline(id))
          return -1;
        if (!setCanvas(width, height, scale) &&
            !(scale == 2 && setCanvas(width / 2, height / 2, 1)))
          return -3;
        snprintf(target, length, "display-%u", retained.displayID);
        return 0;
      }
      if (sscanf(name, "display-%u", &id) != 1 || !physicalOutput(id) ||
          (physical && physical != id))
        return -1;
      if (CGDisplayIsInMirrorSet(id) &&
          (!retained || CGDisplayMirrorsDisplay(id) != retained.displayID))
        return -2;
      // A previous fallback to a real mode must not pin later resizes to
      // that mode. Restore our own change before trying a new aspect.
      if (original && applied) {
        CGDisplayModeRef current = CGDisplayCopyDisplayMode(id);
        BOOL unchanged = current && CFEqual(current, applied);
        if (current)
          CGDisplayModeRelease(current);
        if (!unchanged || lrd_viewport_reset() != 0)
          return -2;
      }
      physical = id;
      // Prefer the same workspace at 1x to an ill-fitting physical mode
      // when mirroring at Retina density is unavailable.
      if (!original &&
          (setCanvas(width, height, scale) ||
           (scale == 2 && setCanvas(width / 2, height / 2, 1)))) {
        snprintf(target, length, "display-%u", retained.displayID);
        return 0;
      }
      if (retained) {
        if (lrd_viewport_reset() != 0)
          return -3;
        physical = id;
      }
      if (!nativeMode(width, height, scale))
        return -3;
      snprintf(target, length, "display-%u", physical);
      return 0;
    } @catch (NSException *exception) {
      return -4;
    }
  }
}

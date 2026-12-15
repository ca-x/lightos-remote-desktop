#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>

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

// A virtual source and the original display form one mirrored desktop. An
// unattached extended desktop is never exposed as a successful resize.
static CGDirectDisplayID physical;
static CGDisplayModeRef original;
static CGDisplayModeRef applied;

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
      if (retained && CGDisplayMirrorsDisplay(physical) == retained.displayID)
        mirror(physical, kCGNullDirectDisplay);
      retained = nil;
      if (original && applied && CGDisplayIsOnline(physical)) {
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
  if (!CGDisplayIsActive(source))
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
    if (source && CGDisplayIsOnline(source)) {
      CGDirectDisplayID parent = CGDisplayMirrorsDisplay(source);
      // Never take over a different physical monitor's mirror group.
      if (parent && parent != physical)
        return NO;
      if (parent) {
        if (!mirror(source, kCGNullDirectDisplay))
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
      } else if (CGDisplayMirrorsDisplay(physical) != source) {
        stable = 0;
        if (CGDisplayIsInMirrorSet(physical) || !mirror(physical, source))
          return NO;
      } else if (++stable >= 3) {
        // Mirroring can replace the mode a moment after the call succeeds.
        return YES;
      }
    }
    [NSThread sleepForTimeInterval:.05];
  }
  return NO;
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
    desc.serialNum = 2;
    display = [[NSClassFromString(@"CGVirtualDisplay") alloc]
        initWithDescriptor:desc];
    if (!display)
      return NO;
  }
  id<DisplayConfig> settings =
      [NSClassFromString(@"CGVirtualDisplaySettings") new];
  settings.hiDPI = density == 2;
  id mode = [[NSClassFromString(@"CGVirtualDisplayMode") alloc]
      initWithWidth:w
             height:h
        refreshRate:60.0];
  if (!mode)
    return NO;
  settings.modes = @[ mode ];
  if (![display applySettings:settings])
    return NO;
  retained = display;
  return activateCanvas(display, w, h, density);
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
      if (sscanf(name, "display-%u", &id) != 1 || !id ||
          !CGDisplayIsOnline(id) || (physical && physical != id))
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

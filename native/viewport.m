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

static BOOL setCanvas(unsigned width, unsigned height, double scale) {
  if (!supported())
    return NO;
  id<DisplayHandle> display = retained;
  if (!display) {
    id<DisplaySpec> desc =
        [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
    desc.name = @"Lazycat Remote";
    desc.queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
    desc.maxPixelsWide = 3840;
    desc.maxPixelsHigh = 3840;
    desc.sizeInMillimeters = CGSizeMake(530, 298);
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
  unsigned density = scale >= 2 ? 2 : 1;
  settings.hiDPI = density == 2;
  id mode = [[NSClassFromString(@"CGVirtualDisplayMode") alloc]
      initWithWidth:width / density
             height:height / density
        refreshRate:60.0];
  if (!mode)
    return NO;
  settings.modes = @[ mode ];
  if (![display applySettings:settings])
    return NO;
  retained = display;
  CGDirectDisplayID source = display.displayID;
  for (unsigned i = 0; i < 20 && !CGDisplayIsOnline(source); ++i)
    [NSThread sleepForTimeInterval:.025];
  if (!source || !CGDisplayIsOnline(source))
    return NO;
  if (CGDisplayMirrorsDisplay(physical) != source && !mirror(physical, source))
    return NO;
  for (unsigned i = 0; i < 30; ++i) {
    if (CGDisplayMirrorsDisplay(physical) == source &&
        CGDisplayIsActive(source)) {
      CGSize size = CGDisplayBounds(source).size;
      if (fabs(size.width - width / density) <= 1 &&
          fabs(size.height - height / density) <= 1)
        return YES;
    }
    [NSThread sleepForTimeInterval:.025];
  }
  return NO;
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
    double cost = 4 * fabs(x - y) + fabs(x) + fabs(y);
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
      physical = id;
      if (!original && setCanvas(width, height, scale)) {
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

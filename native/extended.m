#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>

// These runtime classes are optional. An OS without this SPI must still be
// able to share physical displays. Keep ownership until explicit removal.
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

// Serialized by the host. 0 queries, 1 creates and 2 releases our own display.
int lrd_extended(int action, char *name, size_t length) {
  @autoreleasepool {
    @try {
      if (!supported())
        return -1;
      if (action == 2) {
        retained = nil;
        return 0;
      }
      if (retained && (CGDisplayIsOnline(retained.displayID) != 1 ||
                       CGRectIsEmpty(CGDisplayBounds(retained.displayID))))
        retained = nil;
      if (action == 1 && !retained) {
        id<DisplaySpec> desc =
            [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
        desc.name = @"Lazycat Remote";
        desc.queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
        desc.maxPixelsWide = 3840;
        desc.maxPixelsHigh = 2160;
        desc.sizeInMillimeters = CGSizeMake(530, 298);
        desc.vendorID = 0x4c5a;
        desc.productID = 0x4352;
        desc.serialNum = 1;
        id<DisplayHandle> display = [[NSClassFromString(@"CGVirtualDisplay")
            alloc] initWithDescriptor:desc];
        if (!display)
          return -2;
        id<DisplayConfig> settings =
            [NSClassFromString(@"CGVirtualDisplaySettings") new];
        settings.hiDPI = 1;
        NSMutableArray *modes = [NSMutableArray new];
        for (NSNumber *size in @[ @1920, @1600, @1280 ]) {
          unsigned int w = size.unsignedIntValue;
          id mode = [[NSClassFromString(@"CGVirtualDisplayMode") alloc]
              initWithWidth:w
                     height:w * 9 / 16
                refreshRate:60.0];
          if (mode)
            [modes addObject:mode];
        }
        settings.modes = modes;
        if (!modes.count || ![display applySettings:settings])
          return -2;
        retained = display;
      }
      if (!retained)
        return 0;
      if (CGDisplayIsInMirrorSet(retained.displayID)) {
        retained = nil;
        return -3;
      }
      snprintf(name, length, "display-%u", retained.displayID);
      return 1;
    } @catch (NSException *error) {
      return -2;
    }
  }
}

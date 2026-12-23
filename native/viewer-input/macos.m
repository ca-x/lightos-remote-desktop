#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <IOKit/hid/IOHIDManager.h>
#import <IOKit/hid/IOHIDUsageTables.h>
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>
#include "mac-keymap.h"
static pid_t owner;
static AXUIElementRef window;
static NSString *title;
static CFAbsoluteTime pulse;
static bool held[256];
static bool commandSpaceDown;
static IOHIDManagerRef capsMonitor;
static IOHIDDeviceRef capsDevice;
static CFAbsoluteTime lastPhysicalCaps;
static CFAbsoluteTime capsFallbackAt;
static bool currentWindow(void) {
    AXUIElementRef app = AXUIElementCreateApplication(owner);
    CFTypeRef active = NULL;
    AXError result = AXUIElementCopyAttributeValue(app, kAXFocusedWindowAttribute, &active);
    CFRelease(app);
    bool same = result == kAXErrorSuccess && active && CFEqual(active, window);
    if (active) CFRelease(active);
    return same;
}
static bool focused(void){
    if(NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier!=owner || !currentWindow())return false;
    CFTypeRef t=NULL,p=NULL,s=NULL;
    if(AXUIElementCopyAttributeValue(window,kAXTitleAttribute,&t)||AXUIElementCopyAttributeValue(window,kAXPositionAttribute,&p)||AXUIElementCopyAttributeValue(window,kAXSizeAttribute,&s)){if(t)CFRelease(t);if(p)CFRelease(p);if(s)CFRelease(s);return false;}
    CGPoint point;CGSize size;bool ok=AXValueGetValue(p,kAXValueCGPointType,&point)&&AXValueGetValue(s,kAXValueCGSizeType,&size)&&[title isEqualToString:(__bridge NSString*)t];
    CGEventRef e=CGEventCreate(NULL);CGPoint cursor=CGEventGetLocation(e);CFRelease(e);
    ok=ok&&CGRectContainsPoint(CGRectMake(point.x,point.y,size.width,size.height),cursor);CFRelease(t);CFRelease(p);CFRelease(s);return ok;
}
static void emit(unsigned code,bool down){char b[96];int n=snprintf(b,sizeof(b),"{\"type\":\"key\",\"code\":%u,\"pressed\":%s}\n",code,down?"true":"false");if(write(1,b,n)!=n)_exit(0);}
static void tapCaps(void) { emit(58, true); emit(58, false); }

// Quartz applies macOS's Caps Lock behavior before reporting a modifier
// change. Read only the physical Caps usage to retain its down/up timing.
// Never ask for new Input Monitoring permission in the middle of a session.
static void physicalCaps(void *context, IOReturn status, void *sender, IOHIDValueRef value) {
    if (status != kIOReturnSuccess || !focused()) return;
    IOHIDElementRef element = IOHIDValueGetElement(value);
    IOHIDDeviceRef device = IOHIDElementGetDevice(element);
    if (!device) return;
    const bool down = IOHIDValueGetIntegerValue(value) != 0;
    if ((down && capsDevice) || (!down && device != capsDevice)) return;
    lastPhysicalCaps = CFAbsoluteTimeGetCurrent();
    capsFallbackAt = 0;
    capsDevice = down ? device : NULL;
    emit(58, down);
}

static void capsDeviceRemoved(void *context, IOReturn status, void *sender, IOHIDDeviceRef device) {
    if (device != capsDevice) return;
    // An unplug isn't a key-up: discard the unfinished gesture with the lease.
    puts("{\"type\":\"released\",\"reason\":\"device_removed\"}");
    CFRunLoopStop(CFRunLoopGetMain());
}

static void startCapsMonitor(void) {
    if (!CGPreflightListenEventAccess()) return;
    capsMonitor = IOHIDManagerCreate(kCFAllocatorDefault, kIOHIDOptionsTypeNone);
    if (!capsMonitor) return;
    NSDictionary *keyboard = @{ @kIOHIDDeviceUsagePageKey: @(kHIDPage_GenericDesktop),
                                @kIOHIDDeviceUsageKey: @(kHIDUsage_GD_Keyboard) };
    NSDictionary *caps = @{ @kIOHIDElementUsagePageKey: @(kHIDPage_KeyboardOrKeypad),
                            @kIOHIDElementUsageKey: @(kHIDUsage_KeyboardCapsLock) };
    IOHIDManagerSetDeviceMatching(capsMonitor, (__bridge CFDictionaryRef)keyboard);
    IOHIDManagerSetInputValueMatching(capsMonitor, (__bridge CFDictionaryRef)caps);
    IOHIDManagerRegisterInputValueCallback(capsMonitor, physicalCaps, NULL);
    IOHIDManagerRegisterDeviceRemovalCallback(capsMonitor, capsDeviceRemoved, NULL);
    if (IOHIDManagerOpen(capsMonitor, kIOHIDOptionsTypeNone) != kIOReturnSuccess) {
        CFRelease(capsMonitor);
        capsMonitor = NULL;
        return;
    }
    IOHIDManagerScheduleWithRunLoop(capsMonitor, CFRunLoopGetMain(), kCFRunLoopCommonModes);
}

// A remapped keyboard may post Space with the Command flag but no physical
// Command transition. Handle only that chord, within the active viewer lease.
// Do not replay other events posted by applications or change system hotkeys.
static bool commandSpace(CGEventType type, CGEventRef e, unsigned key) {
    if (key != 49 || (type != kCGEventKeyDown && type != kCGEventKeyUp)) return false;
    if (commandSpaceDown) {
        if (type == kCGEventKeyUp) commandSpaceDown = false;
        return true;
    }
    const CGEventFlags modifiers = kCGEventFlagMaskCommand | kCGEventFlagMaskControl |
        kCGEventFlagMaskAlternate | kCGEventFlagMaskShift | kCGEventFlagMaskSecondaryFn;
    const unsigned space = mac_keys[49], left = mac_keys[55], right = mac_keys[54];
    if (type != kCGEventKeyDown || held[space] ||
        (CGEventGetFlags(e) & modifiers) != kCGEventFlagMaskCommand ||
        CGEventGetIntegerValueField(e, kCGKeyboardEventAutorepeat)) return false;
    commandSpaceDown = true;
    const bool supplyCommand = !held[left] && !held[right];
    if (supplyCommand) emit(left, true);
    emit(space, true);
    emit(space, false);
    if (supplyCommand) emit(left, false);
    return true;
}
static CGEventRef event(CGEventTapProxy proxy,CGEventType type,CGEventRef e,void *ctx){
    if(type==kCGEventTapDisabledByTimeout||type==kCGEventTapDisabledByUserInput){CFRunLoopStop(CFRunLoopGetMain());return e;}
    if (!focused()) return e;
    unsigned k = (unsigned)CGEventGetIntegerValueField(e, kCGKeyboardEventKeycode);
    if (commandSpace(type, e, k)) return NULL;
    if (CGEventGetIntegerValueField(e, kCGEventSourceUnixProcessID) != 0) return e;
    unsigned code = k < 128 ? mac_keys[k] : 0;
    if (!code) return NULL;
    if (code == 58) {
        if (!capsMonitor) tapCaps();
        else if (!capsDevice && CFAbsoluteTimeGetCurrent() - lastPhysicalCaps > 0.22)
            capsFallbackAt = CFAbsoluteTimeGetCurrent() + 0.05;
        return NULL;
    }
    bool down=type==kCGEventKeyDown;if(type==kCGEventFlagsChanged)down=CGEventSourceKeyState(kCGEventSourceStateHIDSystemState,k);
    held[code]=down;if(down&&code==1&&(held[29]||held[97])&&(held[56]||held[100])&&(held[42]||held[54])){puts("{\"type\":\"released\",\"reason\":\"escape\"}");CFRunLoopStop(CFRunLoopGetMain());return NULL;}
    emit(code,down);return NULL;
}
static void tick(CFRunLoopTimerRef t,void *c) {
    char b[64]; ssize_t n;
    while ((n = read(0,b,sizeof(b))) > 0) pulse = CFAbsoluteTimeGetCurrent();
    const CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
    if (n == 0 || now - pulse > 1.5 || !focused()) { CFRunLoopStop(CFRunLoopGetMain()); return; }
    if (capsFallbackAt && now >= capsFallbackAt) { capsFallbackAt = 0; tapCaps(); }
}
int main(int argc,char **argv){@autoreleasepool{
    if(argc!=2)return 2;setvbuf(stdout,NULL,_IONBF,0);fcntl(0,F_SETFL,O_NONBLOCK);fcntl(1,F_SETFL,O_NONBLOCK);
    owner=NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;AXUIElementRef app=AXUIElementCreateApplication(owner);
    if(AXUIElementCopyAttributeValue(app,kAXFocusedWindowAttribute,(CFTypeRef*)&window)){CFRelease(app);puts("{\"type\":\"error\",\"message\":\"Accessibility permission is required on the viewing device\"}");return 3;}CFRelease(app);
    CFTypeRef value=NULL;if(AXUIElementCopyAttributeValue(window,kAXTitleAttribute,&value)){CFRelease(window);return 3;}
    title=[(__bridge NSString*)value copy];CFRelease(value);
    NSString *expected=[NSString stringWithUTF8String:argv[1]];
    if(!title.length||(![title containsString:expected]&&![title containsString:@"LightOS"]&&![title containsString:@"远程"]&&![title containsString:@"Remote"])||!focused()){CFRelease(window);return 3;}
    CGEventMask mask=CGEventMaskBit(kCGEventKeyDown)|CGEventMaskBit(kCGEventKeyUp)|CGEventMaskBit(kCGEventFlagsChanged);
    CFMachPortRef tap=CGEventTapCreate(kCGSessionEventTap,kCGHeadInsertEventTap,kCGEventTapOptionDefault,mask,event,NULL);
    if(!tap){puts("{\"type\":\"error\",\"message\":\"Keyboard capture permission is required on the viewing device\"}");CFRelease(window);return 4;}
    CFRunLoopSourceRef source=CFMachPortCreateRunLoopSource(NULL,tap,0);CFRunLoopAddSource(CFRunLoopGetMain(),source,kCFRunLoopCommonModes);
    pulse=CFAbsoluteTimeGetCurrent();CFRunLoopTimerRef timer=CFRunLoopTimerCreate(NULL,pulse,0.025,0,0,tick,NULL);CFRunLoopAddTimer(CFRunLoopGetMain(),timer,kCFRunLoopCommonModes);
    startCapsMonitor();
    puts("{\"type\":\"ready\",\"backend\":\"macos\"}");
    for(unsigned k=54;k<=62;k++)if(k!=57&&CGEventSourceKeyState(kCGEventSourceStateHIDSystemState,k)){held[mac_keys[k]]=true;emit(mac_keys[k],true);}
    CFRunLoopRun();
    if (capsMonitor) {
        IOHIDManagerUnscheduleFromRunLoop(capsMonitor, CFRunLoopGetMain(), kCFRunLoopCommonModes);
        IOHIDManagerClose(capsMonitor, kIOHIDOptionsTypeNone);
        CFRelease(capsMonitor);
    }
    CGEventTapEnable(tap,false);CFMachPortInvalidate(tap);CFRelease(timer);CFRelease(source);CFRelease(tap);CFRelease(window);return 0;
}}

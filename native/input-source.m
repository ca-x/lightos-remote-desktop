#import <Carbon/Carbon.h>
#import <Foundation/Foundation.h>
#import <AppKit/NSPasteboard.h>

uint64_t lrd_pasteboard_revision(void) {
    @autoreleasepool {
        return (uint64_t)[[NSPasteboard generalPasteboard] changeCount];
    }
}
#include <stdbool.h>

// CGEvent's alpha-shift flag affects key translation, but does not select an
// input source in the active login session. For a configured language pair,
// switch the real source so the menu bar and the next app agree.
static id property(TISInputSourceRef source, CFStringRef key) {
  return (__bridge id)TISGetInputSourceProperty(source, key);
}

// On newer macOS releases a background TIS selection can change the
// menu bar without engaging the input method in the foreground editor.
// Use the built-in "previous input source" shortcut only when its binding
// and the two eligible input sources make the destination unambiguous.
static bool switchPair(TISInputSourceRef current) {
  NSDictionary *settings = [NSUserDefaults.standardUserDefaults
      persistentDomainForName:@"com.apple.symbolichotkeys"];
  NSDictionary *shortcut = settings[@"AppleSymbolicHotKeys"][@"60"];
  if (![shortcut[@"enabled"] boolValue] ||
      ![shortcut[@"value"][@"type"] isEqual:@"standard"] ||
      ![shortcut[@"value"][@"parameters"] isEqual:@[@32, @(kVK_Space), @(kCGEventFlagMaskControl)]])
    return false;
  CGEventFlags flags = CGEventSourceFlagsState(kCGEventSourceStateCombinedSessionState);
  if (flags & (kCGEventFlagMaskShift | kCGEventFlagMaskControl | kCGEventFlagMaskCommand |
               kCGEventFlagMaskAlternate | kCGEventFlagMaskAlphaShift | kCGEventFlagMaskSecondaryFn))
    return false;
  NSDictionary *filter = @{
    (__bridge NSString *)kTISPropertyInputSourceCategory: (__bridge NSString *)kTISCategoryKeyboardInputSource,
    (__bridge NSString *)kTISPropertyInputSourceIsSelectCapable: @YES,
  };
  NSArray *pair = CFBridgingRelease(TISCreateInputSourceList((__bridge CFDictionaryRef)filter, false));
  if (pair.count != 2 || ![pair containsObject:(__bridge id)current]) return false;
  if ([property((__bridge TISInputSourceRef)pair[0], kTISPropertyInputSourceIsASCIICapable) boolValue] ==
      [property((__bridge TISInputSourceRef)pair[1], kTISPropertyInputSourceIsASCIICapable) boolValue])
    return false;
  // Send the modifier release too. A flags-only space tap can leave
  // TextInputSwitcher waiting for Control to be released.
  CGEventRef press = CGEventCreateKeyboardEvent(NULL, kVK_Control, true);
  CGEventRef down = CGEventCreateKeyboardEvent(NULL, kVK_Space, true);
  CGEventRef up = CGEventCreateKeyboardEvent(NULL, kVK_Space, false);
  CGEventRef release = CGEventCreateKeyboardEvent(NULL, kVK_Control, false);
  bool ready = press && down && up && release;
  if (ready) {
    CGEventSetFlags(press, kCGEventFlagMaskControl);
    CGEventSetFlags(down, kCGEventFlagMaskControl);
    CGEventSetFlags(up, kCGEventFlagMaskControl);
    CGEventSetFlags(release, 0);
    CGEventPost(kCGHIDEventTap, press);
    CGEventPost(kCGHIDEventTap, down);
    CGEventPost(kCGHIDEventTap, up);
    CGEventPost(kCGHIDEventTap, release);
  }
  if (press) CFRelease(press);
  if (down) CFRelease(down);
  if (up) CFRelease(up);
  if (release) CFRelease(release);
  return ready;
}

static bool selectOtherScript(void) {
  NSString *domain = @"com.apple.HIToolbox";
  NSDictionary *prefs = [NSUserDefaults.standardUserDefaults persistentDomainForName:domain];
  NSNumber *enabled = prefs[@"AppleCapsLockSwitchesInputSources"];
  if (enabled && !enabled.boolValue) return false;

  id current = CFBridgingRelease(TISCopyCurrentKeyboardInputSource());
  if (!current) return false;
  TISInputSourceRef active = (__bridge TISInputSourceRef)current;
  if (switchPair(active)) return true;
  if (![property(active, kTISPropertyInputSourceIsASCIICapable) boolValue]) {
    id latin = CFBridgingRelease(TISCopyCurrentASCIICapableKeyboardInputSource());
    return latin && TISSelectInputSource((__bridge TISInputSourceRef)latin) == noErr;
  }

  NSDictionary *filter = @{
    (__bridge NSString *)kTISPropertyInputSourceCategory: (__bridge NSString *)kTISCategoryKeyboardInputSource,
    (__bridge NSString *)kTISPropertyInputSourceIsSelectCapable: @YES,
    (__bridge NSString *)kTISPropertyInputSourceIsASCIICapable: @NO,
  };
  NSArray *sources = CFBridgingRelease(TISCreateInputSourceList((__bridge CFDictionaryRef)filter, false));
  if (!sources.count) return false;
  // Prefer the most recently used input mode, including third-party IMEs.
  for (NSDictionary *entry in prefs[@"AppleInputSourceHistory"]) {
    NSString *identifier = entry[@"Input Mode"] ?: entry[@"Bundle ID"];
    if (!identifier && entry[@"KeyboardLayout Name"]) {
      identifier = [@"com.apple.keylayout." stringByAppendingString:entry[@"KeyboardLayout Name"]];
    }
    for (id item in sources) {
      TISInputSourceRef candidate = (__bridge TISInputSourceRef)item;
      if ([identifier isEqual:property(candidate, kTISPropertyInputSourceID)]) {
        return TISSelectInputSource(candidate) == noErr;
      }
    }
  }
  return TISSelectInputSource((__bridge TISInputSourceRef)sources.firstObject) == noErr;
}

static id selectASCIISourceForCaps(void) {
  id previous = CFBridgingRelease(TISCopyCurrentKeyboardInputSource());
  if (!previous || [property((__bridge TISInputSourceRef)previous, kTISPropertyInputSourceIsASCIICapable) boolValue])
    return nil;
  id latin = CFBridgingRelease(TISCopyCurrentASCIICapableKeyboardInputSource());
  if (!latin || TISSelectInputSource((__bridge TISInputSourceRef)latin) != noErr) return nil;
  // Keep the actual source objects, not display names or mutable preferences.
  return @[previous, latin];
}

// The capture service runs AppKit. HIToolbox requires TIS calls on the
// main thread, even if an input worker serializes all incoming key events.
static id onInputSourceMain(id (^operation)(void)) {
  @autoreleasepool {
    if (NSThread.isMainThread) return operation();
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block bool cancelled = false;
    __block id result = nil;
    dispatch_async(dispatch_get_main_queue(), ^{
      @synchronized (done) {
        if (!cancelled) result = operation();
      }
      dispatch_semaphore_signal(done);
    });
    // A stopped or busy event loop must not strand the input worker, or
    // switch the next user's input method when the queue resumes.
    if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 200 * NSEC_PER_MSEC))) {
      @synchronized (done) { cancelled = true; }
    }
    return result;
  }
}

bool lrd_switch_input_source(void) {
  return [onInputSourceMain(^id { return @(selectOtherScript()); }) boolValue];
}

void *lrd_begin_caps_input_source(void) {
  return (__bridge_retained void *)onInputSourceMain(^id { return selectASCIISourceForCaps(); });
}

void lrd_end_caps_input_source(void *token) {
  NSArray *sources = (__bridge_transfer NSArray *)token;
  onInputSourceMain(^id {
    id current = CFBridgingRelease(TISCopyCurrentKeyboardInputSource());
    TISInputSourceRef latin = (__bridge TISInputSourceRef)sources[1];
    // If the user picked another input source during Caps Lock, keep it.
    if (current && CFEqual((__bridge CFTypeRef)current, latin))
      TISSelectInputSource((__bridge TISInputSourceRef)sources[0]);
    return nil;
  });
}

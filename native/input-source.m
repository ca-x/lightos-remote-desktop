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

static bool selectOtherScript(void) {
  NSString *domain = @"com.apple.HIToolbox";
  NSDictionary *prefs = [NSUserDefaults.standardUserDefaults persistentDomainForName:domain];
  NSNumber *enabled = prefs[@"AppleCapsLockSwitchesInputSources"];
  if (enabled && !enabled.boolValue) return false;

  id current = CFBridgingRelease(TISCopyCurrentKeyboardInputSource());
  if (!current) return false;
  TISInputSourceRef active = (__bridge TISInputSourceRef)current;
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

// The host is a command-line agent. Serialize Text Input Sources calls, as
// required by HIToolbox for processes without a UI event loop.
bool lrd_switch_input_source(void) {
  @autoreleasepool {
    @synchronized (NSUserDefaults.standardUserDefaults) {
      return selectOtherScript();
    }
  }
}

#import <Foundation/Foundation.h>

// Keep request history in the signed app's preferences. TCC is the only
// authority for the current grant; these flags just select the next UI.
bool lrd_first_permission_request(const char *setting) {
  @autoreleasepool {
    NSString *key = [@"LazycatRemote.requested."
        stringByAppendingString:[NSString stringWithUTF8String:setting]];
    NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
    if ([defaults boolForKey:key])
      return false;
    [defaults setBool:YES forKey:key];
    return true;
  }
}

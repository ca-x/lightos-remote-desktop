#import <AppKit/NSPasteboard.h>
#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>

// A rich text view can copy one image as a flat RTFD package with only
// U+FFFC in the text flavor. Never open URLs, resolve wrappers on disk or
// transfer the original attachment (which can carry file metadata).
static NSData *singleImage(NSPasteboard *board) {
    const NSUInteger limit = 8 * 1024 * 1024;
    if (![board.types containsObject:NSPasteboardTypeRTFD] ||
        [board.types containsObject:NSPasteboardTypeFileURL] ||
        board.pasteboardItems.count != 1 ||
        ![[board stringForType:NSPasteboardTypeString] isEqualToString:@"\uFFFC"])
        return nil;
    NSData *blob = [board dataForType:NSPasteboardTypeRTFD];
    if (!blob.length || blob.length > limit) return nil;

    NSFileWrapper *root = [[NSFileWrapper alloc] initWithSerializedRepresentation:blob];
    if (!root.isDirectory || root.fileWrappers.count != 2) return nil;
    NSData *image = nil;
    for (NSString *key in root.fileWrappers) {
        NSFileWrapper *file = root.fileWrappers[key];
        if (!file.isRegularFile) return nil;
        if ([key caseInsensitiveCompare:@"TXT.rtf"] == NSOrderedSame) continue;
        if (image) return nil;
        image = file.regularFileContents;
    }
    return image.length <= limit ? image : nil;
}

static NSData *renderImage(NSData *data) {
    if (!data.length) return nil;
    NSDictionary *options = @{(__bridge NSString *)kCGImageSourceShouldCache: @NO};
    CGImageSourceRef source = CGImageSourceCreateWithData(
        (__bridge CFDataRef)data, (__bridge CFDictionaryRef)options);
    if (!source) return nil;
    NSString *type = (__bridge NSString *)CGImageSourceGetType(source);
    CGImageRef image = NULL;
    if (CGImageSourceGetCount(source) == 1 &&
        ([type isEqualToString:@"public.tiff"] ||
         [type isEqualToString:@"public.png"] ||
         [type isEqualToString:@"public.jpeg"])) {
        NSDictionary *meta = CFBridgingRelease(CGImageSourceCopyPropertiesAtIndex(source, 0, NULL));
        NSUInteger w = [meta[(__bridge NSString *)kCGImagePropertyPixelWidth] unsignedIntegerValue];
        NSUInteger h = [meta[(__bridge NSString *)kCGImagePropertyPixelHeight] unsignedIntegerValue];
        if (w && h && w <= 8192 && h <= 8192 && w * h <= 33554432)
            image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
    }
    CFRelease(source);
    if (!image) return nil;
    NSMutableData *png = [NSMutableData data];
    CGImageDestinationRef dest = CGImageDestinationCreateWithData(
        (__bridge CFMutableDataRef)png, CFSTR("public.png"), 1, NULL);
    bool ok = false;
    if (dest) {
        CGImageDestinationAddImage(dest, image, NULL);
        ok = CGImageDestinationFinalize(dest);
        CFRelease(dest);
    }
    CGImageRelease(image);
    return ok && png.length && png.length <= 8 * 1024 * 1024 ? png : nil;
}

CFDataRef lrd_copy_pasteboard_attachment(void) {
    @autoreleasepool {
        @try {
            NSPasteboard *board = NSPasteboard.generalPasteboard;
            NSInteger revision = board.changeCount;
            NSData *png = renderImage(singleImage(board));
            if (!png || revision != board.changeCount) return NULL;
            return (__bridge_retained CFDataRef)png;
        } @catch (NSException *exception) {
            return NULL;
        }
    }
}

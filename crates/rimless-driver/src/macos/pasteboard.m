#import <AppKit/AppKit.h>
#include <stdbool.h>

// Each read returns retained immutable bytes, released by Rust's CFData wrapper.
int64_t rimless_pb_count(void) {
    @autoreleasepool {
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        return pb ? pb.changeCount : -1;
    }
}

CFDataRef rimless_pb_read(CFStringRef format) {
    @autoreleasepool {
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        NSString *type = (__bridge NSString *)format;
        NSData *data = nil;
        if ([type isEqualToString:NSPasteboardTypeFileURL]) {
            NSMutableData *paths = [NSMutableData data];
            for (NSPasteboardItem *item in pb.pasteboardItems) {
                NSString *value = [item stringForType:type];
                NSURL *url = value ? [NSURL URLWithString:value] : nil;
                if (!url.isFileURL || !url.path.length) continue;
                const char *path = url.fileSystemRepresentation;
                if (path) [paths appendBytes:path length:strlen(path)+1];
            }
            data = paths;
        } else if ([type isEqualToString:NSPasteboardTypeString]) {
            data = [[pb stringForType:type] dataUsingEncoding:NSUTF8StringEncoding];
        } else {
            data = [pb dataForType:type];
            if (!data && [type isEqualToString:NSPasteboardTypePNG]) {
                NSData *tiff = [pb dataForType:NSPasteboardTypeTIFF];
                if (tiff) {
                    NSBitmapImageRep *rep = [NSBitmapImageRep imageRepWithData:tiff];
                    data = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
                }
            }
        }
        return (__bridge_retained CFDataRef)data;
    }
}

bool rimless_pb_write(CFStringRef format, const void *bytes, size_t len,
                      const void *fallback, size_t fallback_len) {
    @autoreleasepool {
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        NSString *type = (__bridge NSString *)format;
        NSPasteboardItem *item = [NSPasteboardItem new];
        if (![item setData:[NSData dataWithBytes:bytes length:len] forType:type]) return false;
        if (fallback_len && ![item setData:[NSData dataWithBytes:fallback length:fallback_len]
                                    forType:NSPasteboardTypeString]) return false;
        [pb clearContents];
        return [pb writeObjects:@[item]];
    }
}

bool rimless_pb_files(const char *const *paths, size_t count) {
    @autoreleasepool {
        NSMutableArray *urls = [NSMutableArray arrayWithCapacity:count];
        for (size_t i = 0; i < count; ++i) {
            NSURL *url = [NSURL fileURLWithFileSystemRepresentation:paths[i]
                            isDirectory:NO relativeToURL:nil];
            if (!url) return false;
            [urls addObject:url];
        }
        NSPasteboard *pb = NSPasteboard.generalPasteboard;
        [pb clearContents];
        return [pb writeObjects:urls];
    }
}

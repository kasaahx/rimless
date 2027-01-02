#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    char *app_id;
    char *window_title;
    char *display_id;
    int32_t rect_x;
    int32_t rect_y;
    uint32_t rect_w;
    uint32_t rect_h;
    bool has_rect;
    float dpi_scale;
    uint8_t *png_bytes;
    size_t png_len;
} RimlessCapturedContext;

static char *dup_nsstring(NSString *s) {
    if (!s || s.length == 0) return NULL;
    const char *utf8 = s.UTF8String;
    if (!utf8) return NULL;
    return strdup(utf8);
}

static float dpi_scale_for_rect(CGRect cg_rect) {
    // cg_rect is in top-left global CG coordinates; find the matching NSScreen.
    CGFloat main_h = 0.0;
    for (NSScreen *scr in NSScreen.screens) {
        NSNumber *num = scr.deviceDescription[@"NSScreenNumber"];
        if (num && num.unsignedIntValue == CGMainDisplayID()) {
            main_h = scr.frame.size.height;
            break;
        }
    }
    if (main_h <= 0.0 && NSScreen.mainScreen) {
        main_h = NSScreen.mainScreen.frame.size.height;
    }
    CGPoint center_cg = CGPointMake(CGRectGetMidX(cg_rect), CGRectGetMidY(cg_rect));
    CGPoint center_ns = CGPointMake(center_cg.x, main_h - center_cg.y);
    for (NSScreen *scr in NSScreen.screens) {
        if (CGRectContainsPoint(scr.frame, center_ns)) {
            return (float)(scr.backingScaleFactor > 0 ? scr.backingScaleFactor : 1.0);
        }
    }
    return NSScreen.mainScreen ? (float)NSScreen.mainScreen.backingScaleFactor : 1.0f;
}

static float dpi_scale_for_display_id(CGDirectDisplayID did) {
    for (NSScreen *scr in NSScreen.screens) {
        NSNumber *num = scr.deviceDescription[@"NSScreenNumber"];
        if (num && num.unsignedIntValue == did) {
            return (float)(scr.backingScaleFactor > 0 ? scr.backingScaleFactor : 1.0);
        }
    }
    return NSScreen.mainScreen ? (float)NSScreen.mainScreen.backingScaleFactor : 1.0f;
}

bool rimless_preflight_screen_capture_access(void) {
    return CGPreflightScreenCaptureAccess();
}

bool rimless_request_screen_capture_access(void) {
    return CGRequestScreenCaptureAccess();
}

void rimless_capture_context_free(RimlessCapturedContext *ctx) {
    if (!ctx) return;
    free(ctx->app_id);
    free(ctx->window_title);
    free(ctx->display_id);
    free(ctx->png_bytes);
    memset(ctx, 0, sizeof(*ctx));
}

static void fill_frontmost_metadata(RimlessCapturedContext *out) {
    NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
    if (front) {
        out->app_id = dup_nsstring(front.bundleIdentifier ?: front.localizedName);
    }
    pid_t front_pid = front ? front.processIdentifier : -1;
    out->dpi_scale = NSScreen.mainScreen ? (float)NSScreen.mainScreen.backingScaleFactor : 1.0f;

    CFArrayRef list = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID
    );
    if (!list) return;

    NSArray<NSDictionary *> *windows = (__bridge_transfer NSArray<NSDictionary *> *)list;
    for (NSDictionary *info in windows) {
        NSNumber *pidNum = info[(id)kCGWindowOwnerPID];
        NSNumber *layerNum = info[(id)kCGWindowLayer];
        if (!pidNum || pidNum.intValue != front_pid) continue;
        if (!layerNum || layerNum.intValue != 0) continue;

        NSDictionary *boundsDict = info[(id)kCGWindowBounds];
        CGRect rect = CGRectZero;
        if (!boundsDict || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)boundsDict, &rect)) {
            continue;
        }
        if (rect.size.width < 32.0 || rect.size.height < 32.0) continue;

        out->rect_x = (int32_t)llround(rect.origin.x);
        out->rect_y = (int32_t)llround(rect.origin.y);
        out->rect_w = (uint32_t)llround(rect.size.width);
        out->rect_h = (uint32_t)llround(rect.size.height);
        out->has_rect = true;
        out->dpi_scale = dpi_scale_for_rect(rect);

        NSString *title = info[(id)kCGWindowName];
        if (title.length > 0) {
            out->window_title = dup_nsstring(title);
        }
        break;
    }
}

// Returns:
//   0  on success
//  -2  if Screen Recording permission is missing (non-prompting)
//  -3  if macOS version does not support ScreenCaptureKit (< 14.0)
//  -1  on capture failure / timeout
int rimless_capture_context(
    int scope_kind,
    uint32_t target_display_id,
    uint32_t max_width,
    RimlessCapturedContext *out
) {
    if (!out) return -1;
    memset(out, 0, sizeof(*out));
    out->dpi_scale = 1.0f;

    @autoreleasepool {
        // scope_kind: 0 = MetadataOnly, 1 = ActiveWindow, 2 = Display
        if (scope_kind == 0) {
            fill_frontmost_metadata(out);
            return 0;
        }

        // Strict non-prompting preflight gate: never pop a Screen Recording dialog automatically.
        if (!CGPreflightScreenCaptureAccess()) {
            return -2;
        }

        if (@available(macOS 14.0, *)) {
            __block SCShareableContent *shareable = nil;
            __block NSError *contentErr = nil;
            dispatch_semaphore_t contentSem = dispatch_semaphore_create(0);

            [SCShareableContent getShareableContentExcludingDesktopWindows:YES
                                                       onScreenWindowsOnly:YES
                                                         completionHandler:^(SCShareableContent *content, NSError *error) {
                shareable = content;
                contentErr = error;
                dispatch_semaphore_signal(contentSem);
            }];

            if (dispatch_semaphore_wait(contentSem, dispatch_time(DISPATCH_TIME_NOW, 4LL * NSEC_PER_SEC)) != 0 ||
                !shareable || contentErr) {
                return -1;
            }

            NSRunningApplication *front = NSWorkspace.sharedWorkspace.frontmostApplication;
            pid_t front_pid = front ? front.processIdentifier : -1;

            SCContentFilter *filter = nil;
            CGRect capture_rect = CGRectZero;
            float scale = 1.0f;

            if (scope_kind == 1 && front_pid > 0) {
                SCWindow *chosenWin = nil;
                for (SCWindow *win in shareable.windows) {
                    if (win.owningApplication.processID != front_pid) continue;
                    if (win.windowLayer != 0) continue;
                    if (!win.isOnScreen) continue;
                    if (win.frame.size.width < 32.0 || win.frame.size.height < 32.0) continue;
                    chosenWin = win;
                    break;
                }
                if (chosenWin) {
                    filter = [[SCContentFilter alloc] initWithDesktopIndependentWindow:chosenWin];
                    capture_rect = chosenWin.frame;
                    scale = dpi_scale_for_rect(capture_rect);
                    out->app_id = dup_nsstring(
                        chosenWin.owningApplication.bundleIdentifier
                            ?: chosenWin.owningApplication.applicationName
                            ?: front.bundleIdentifier
                    );
                    out->window_title = dup_nsstring(chosenWin.title);
                }
            }

            if (!filter) {
                // Scope == Display, or ActiveWindow fallback when frontmost app has no normal window.
                SCDisplay *chosenDisp = nil;
                CGDirectDisplayID want_did = target_display_id != 0
                    ? (CGDirectDisplayID)target_display_id
                    : CGMainDisplayID();
                for (SCDisplay *d in shareable.displays) {
                    if (d.displayID == want_did) {
                        chosenDisp = d;
                        break;
                    }
                }
                if (!chosenDisp) {
                    chosenDisp = shareable.displays.firstObject;
                }
                if (!chosenDisp) {
                    return -1;
                }
                filter = [[SCContentFilter alloc] initWithDisplay:chosenDisp excludingWindows:@[]];
                capture_rect = chosenDisp.frame;
                scale = dpi_scale_for_display_id(chosenDisp.displayID);
                out->display_id = dup_nsstring([NSString stringWithFormat:@"cg-%u", chosenDisp.displayID]);
                if (!out->app_id && front) {
                    out->app_id = dup_nsstring(front.bundleIdentifier ?: front.localizedName);
                }
            }

            out->rect_x = (int32_t)llround(capture_rect.origin.x);
            out->rect_y = (int32_t)llround(capture_rect.origin.y);
            out->rect_w = (uint32_t)llround(capture_rect.size.width);
            out->rect_h = (uint32_t)llround(capture_rect.size.height);
            out->has_rect = capture_rect.size.width > 0 && capture_rect.size.height > 0;
            out->dpi_scale = scale > 0.0f ? scale : 1.0f;

            double px_w = capture_rect.size.width * (double)out->dpi_scale;
            double px_h = capture_rect.size.height * (double)out->dpi_scale;
            if (max_width > 0 && px_w > (double)max_width && px_w > 0.0) {
                double ratio = (double)max_width / px_w;
                px_w = (double)max_width;
                px_h = px_h * ratio;
            }
            size_t out_w = (size_t)llround(px_w);
            size_t out_h = (size_t)llround(px_h);
            if (out_w < 1) out_w = 1;
            if (out_h < 1) out_h = 1;

            SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
            cfg.width = out_w;
            cfg.height = out_h;
            cfg.showsCursor = NO;
            cfg.capturesAudio = NO;

            __block CGImageRef capturedImage = NULL;
            __block NSError *shotErr = nil;
            dispatch_semaphore_t shotSem = dispatch_semaphore_create(0);

            [SCScreenshotManager captureImageWithFilter:filter
                                          configuration:cfg
                                      completionHandler:^(CGImageRef image, NSError *error) {
                if (image) {
                    capturedImage = CGImageRetain(image);
                }
                shotErr = error;
                dispatch_semaphore_signal(shotSem);
            }];

            if (dispatch_semaphore_wait(shotSem, dispatch_time(DISPATCH_TIME_NOW, 5LL * NSEC_PER_SEC)) != 0 ||
                !capturedImage || shotErr) {
                if (capturedImage) CGImageRelease(capturedImage);
                rimless_capture_context_free(out);
                return -1;
            }

            NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithCGImage:capturedImage];
            CGImageRelease(capturedImage);
            NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
            if (!png || png.length == 0) {
                rimless_capture_context_free(out);
                return -1;
            }

            uint8_t *buf = (uint8_t *)malloc(png.length);
            if (!buf) {
                rimless_capture_context_free(out);
                return -1;
            }
            memcpy(buf, png.bytes, png.length);
            out->png_bytes = buf;
            out->png_len = png.length;
            return 0;
        } else {
            return -3;
        }
    }
}

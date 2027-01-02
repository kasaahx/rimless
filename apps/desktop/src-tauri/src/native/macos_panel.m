#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <QuartzCore/QuartzCore.h>
#include <stdbool.h>
#include <stdint.h>

typedef void (*rimless_hotkey_cb)(void *ctx);

static EventHandlerRef g_hotkey_handler = NULL;
static EventHotKeyRef g_clipboard_hotkey = NULL;
static rimless_hotkey_cb g_hotkey_cb = NULL;
static void *g_hotkey_ctx = NULL;

static const OSType kRimlessHotkeySig = 'RMLS';
static const uint32_t kRimlessClipboardHotkeyId = 1;

static OSStatus rimless_carbon_hotkey_handler(
    EventHandlerCallRef nextHandler,
    EventRef theEvent,
    void *userData
) {
    (void)nextHandler;
    (void)userData;
    EventHotKeyID hkID;
    if (GetEventParameter(
            theEvent,
            kEventParamDirectObject,
            typeEventHotKeyID,
            NULL,
            sizeof(hkID),
            NULL,
            &hkID
        ) == noErr) {
        if (hkID.signature == kRimlessHotkeySig && hkID.id == kRimlessClipboardHotkeyId) {
            if (g_hotkey_cb != NULL) {
                g_hotkey_cb(g_hotkey_ctx);
            }
        }
    }
    return noErr;
}

static void rimless_clear_webview_backgrounds(NSView *root) {
    if (!root) return;
    for (NSView *sub in root.subviews) {
        NSString *cls = NSStringFromClass([sub class]);
        if ([cls containsString:@"WKWebView"] || [cls containsString:@"WryWebView"]) {
            @try {
                [sub setValue:@NO forKey:@"drawsBackground"];
            } @catch (NSException *ignored) {
                (void)ignored;
            }
        }
        rimless_clear_webview_backgrounds(sub);
    }
}

void rimless_macos_configure_popup_window(void *ns_window_ptr) {
    if (!ns_window_ptr) return;
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        [win setAnimationBehavior:NSWindowAnimationBehaviorNone];
        [win setLevel:NSStatusWindowLevel];
        NSWindowCollectionBehavior behavior =
            NSWindowCollectionBehaviorCanJoinAllSpaces |
            NSWindowCollectionBehaviorFullScreenAuxiliary |
            NSWindowCollectionBehaviorStationary |
            NSWindowCollectionBehaviorIgnoresCycle;
        [win setCollectionBehavior:behavior];
        [win setHidesOnDeactivate:NO];
        [win setHasShadow:YES];
        [win setOpaque:NO];
        [win setBackgroundColor:[NSColor clearColor]];

        NSView *content = win.contentView;
        if (content) {
            [content setWantsLayer:YES];
            content.layer.cornerRadius = 12.0;
            content.layer.cornerCurve = kCACornerCurveContinuous;
            content.layer.masksToBounds = YES;

            // Install native Apple popover glass vibrancy once behind the WKWebView.
            BOOL hasVibrancy = NO;
            for (NSView *sub in content.subviews) {
                if ([sub.identifier isEqualToString:@"RimlessVibrancyView"]) {
                    hasVibrancy = YES;
                    break;
                }
            }
            if (!hasVibrancy) {
                NSVisualEffectView *fx = [[NSVisualEffectView alloc] initWithFrame:content.bounds];
                fx.identifier = @"RimlessVibrancyView";
                fx.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
                fx.material = NSVisualEffectMaterialPopover;
                fx.blendingMode = NSVisualEffectBlendingModeBehindWindow;
                fx.state = NSVisualEffectStateActive;
                [content addSubview:fx positioned:NSWindowBelow relativeTo:nil];
            }
            rimless_clear_webview_backgrounds(content);
        }
    }
}

void rimless_macos_show_popup_fast(void *ns_window_ptr) {
    if (!ns_window_ptr) return;
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        [win orderFrontRegardless];
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [NSApp activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop
        [win makeKeyAndOrderFront:nil];
    }
}

void rimless_macos_show_window_no_focus(void *ns_window_ptr) {
    if (!ns_window_ptr) return;
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        [win orderFrontRegardless];
    }
}

void rimless_macos_hide_window(void *ns_window_ptr) {
    if (!ns_window_ptr) return;
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        [win orderOut:nil];
    }
}

/// Maccy-exact cursor placement (`PopupPosition.cursor`): reads `NSEvent.mouseLocation`
/// directly in AppKit screen coordinates (<0.05ms, zero AX IPC) and constrains the popup
/// cleanly inside the active monitor's `visibleFrame`.
void rimless_macos_position_popup_at_cursor(void *ns_window_ptr) {
    if (!ns_window_ptr) return;
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        NSPoint mouse = [NSEvent mouseLocation];
        NSSize size = win.frame.size;

        NSScreen *screen = nil;
        for (NSScreen *s in [NSScreen screens]) {
            if (NSPointInRect(mouse, s.frame)) {
                screen = s;
                break;
            }
        }
        if (!screen) {
            screen = [NSScreen mainScreen];
        }

        NSPoint origin = NSMakePoint(mouse.x, mouse.y - size.height);
        if (screen) {
            NSRect vf = screen.visibleFrame;
            CGFloat minX = vf.origin.x;
            CGFloat maxX = NSMaxX(vf) - size.width;
            CGFloat minY = vf.origin.y;
            CGFloat maxY = NSMaxY(vf) - size.height;
            if (maxX < minX) maxX = minX;
            if (maxY < minY) maxY = minY;
            origin.x = MIN(MAX(origin.x, minX), maxX);
            origin.y = MIN(MAX(origin.y, minY), maxY);
        }
        [win setFrameOrigin:origin];
    }
}

/// Positions the independent preview popover directly beside the main popup in native
/// AppKit screen coordinates (preferring right, auto-flipping left near screen edge).
void rimless_macos_position_preview_beside(
    void *main_ns_window_ptr,
    void *preview_ns_window_ptr,
    double row_top_logical
) {
    if (!main_ns_window_ptr || !preview_ns_window_ptr) return;
    @autoreleasepool {
        NSWindow *mainWin = (__bridge NSWindow *)main_ns_window_ptr;
        NSWindow *previewWin = (__bridge NSWindow *)preview_ns_window_ptr;
        NSRect mf = mainWin.frame;
        NSSize ps = previewWin.frame.size;
        NSScreen *screen = mainWin.screen ?: [NSScreen mainScreen];
        NSRect vf = screen ? screen.visibleFrame : NSMakeRect(0, 0, 1920, 1080);

        CGFloat gap = 8.0;
        CGFloat rightX = NSMaxX(mf) + gap;
        CGFloat leftX = NSMinX(mf) - ps.width - gap;
        CGFloat x;
        if (rightX + ps.width <= NSMaxX(vf) - 6.0) {
            x = rightX;
        } else if (leftX >= NSMinX(vf) + 6.0) {
            x = leftX;
        } else {
            CGFloat maxX = MAX(NSMinX(vf) + 6.0, NSMaxX(vf) - ps.width - 6.0);
            x = MIN(MAX(rightX, NSMinX(vf) + 6.0), maxX);
        }

        CGFloat rowTopScreenY = NSMaxY(mf) - row_top_logical;
        CGFloat desiredY = rowTopScreenY + 20.0 - ps.height;
        CGFloat minY = NSMinY(vf) + 6.0;
        CGFloat maxY = MAX(minY, NSMaxY(vf) - ps.height - 6.0);
        CGFloat y = MIN(MAX(desiredY, minY), maxY);

        [previewWin setFrameOrigin:NSMakePoint(x, y)];
    }
}

/// Resizes a floating popup window vertically while keeping its top edge anchored (Maccy
/// `verticallyResize` geometry in Cocoa bottom-left coordinates) and clamped to `visibleFrame`.
void rimless_macos_resize_popup_height(
    void *ns_window_ptr,
    double width_logical,
    double height_logical
) {
    if (!ns_window_ptr || height_logical <= 0.0) return;
    @autoreleasepool {
        NSWindow *win = (__bridge NSWindow *)ns_window_ptr;
        NSRect frame = win.frame;
        CGFloat newW = width_logical > 0.0 ? (CGFloat)width_logical : frame.size.width;
        CGFloat newH = (CGFloat)height_logical;
        if (fabs(frame.size.height - newH) < 0.5 && fabs(frame.size.width - newW) < 0.5) {
            return;
        }
        CGFloat newY = frame.origin.y + (frame.size.height - newH);
        NSScreen *screen = win.screen ?: [NSScreen mainScreen];
        if (screen) {
            NSRect vf = screen.visibleFrame;
            CGFloat minY = vf.origin.y;
            CGFloat maxY = NSMaxY(vf) - newH;
            if (maxY < minY) maxY = minY;
            newY = MIN(MAX(newY, minY), maxY);
        }
        [win setFrame:NSMakeRect(frame.origin.x, newY, newW, newH) display:YES animate:NO];
    }
}

int32_t rimless_macos_frontmost_pid(void) {
    @autoreleasepool {
        NSRunningApplication *app = NSWorkspace.sharedWorkspace.frontmostApplication;
        if (!app) return -1;
        return (int32_t)app.processIdentifier;
    }
}

void rimless_macos_activate_pid(int32_t pid) {
    if (pid <= 0) return;
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:(pid_t)pid];
        if (!app || app.terminated) return;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [app activateWithOptions:NSApplicationActivateIgnoringOtherApps];
#pragma clang diagnostic pop
    }
}

bool rimless_macos_register_clipboard_hotkey(
    uint32_t keycode,
    uint32_t carbon_mods,
    rimless_hotkey_cb cb,
    void *ctx
) {
    if (g_clipboard_hotkey != NULL) {
        UnregisterEventHotKey(g_clipboard_hotkey);
        g_clipboard_hotkey = NULL;
    }
    g_hotkey_cb = cb;
    g_hotkey_ctx = ctx;

    if (g_hotkey_handler == NULL) {
        EventTypeSpec eventType;
        eventType.eventClass = kEventClassKeyboard;
        eventType.eventKind = kEventHotKeyPressed;
        if (InstallApplicationEventHandler(
                &rimless_carbon_hotkey_handler,
                1,
                &eventType,
                NULL,
                &g_hotkey_handler
            ) != noErr) {
            return false;
        }
    }

    EventHotKeyID hkID;
    hkID.signature = kRimlessHotkeySig;
    hkID.id = kRimlessClipboardHotkeyId;

    OSStatus status = RegisterEventHotKey(
        keycode,
        carbon_mods,
        hkID,
        GetApplicationEventTarget(),
        0,
        &g_clipboard_hotkey
    );
    return status == noErr;
}

void rimless_macos_unregister_clipboard_hotkey(void) {
    if (g_clipboard_hotkey != NULL) {
        UnregisterEventHotKey(g_clipboard_hotkey);
        g_clipboard_hotkey = NULL;
    }
}

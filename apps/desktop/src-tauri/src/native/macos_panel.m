#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <Quartz/Quartz.h>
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
/// Positions the popup either at the current mouse cursor or optically centered on the active
/// monitor directly in AppKit screen coordinates (<0.05ms, zero AX IPC), constrained inside
/// `visibleFrame`.
void rimless_macos_position_popup(void *ns_window_ptr, bool centered) {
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
            if (centered) {
                origin.x = vf.origin.x + (vf.size.width - size.width) * 0.5;
                origin.y = vf.origin.y + (vf.size.height - size.height) * 0.56;
            }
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

// --- Native macOS Quick Look (QLPreviewPanel) image viewer (Esc / Space closes immediately) ---

@interface RimlessQuickLookHostWindow : NSWindow
@end

@implementation RimlessQuickLookHostWindow
- (BOOL)canBecomeKeyWindow {
    return YES;
}
@end

@interface RimlessQuickLookController : NSWindowController <QLPreviewPanelDataSource, QLPreviewPanelDelegate>
@property (nonatomic, strong) NSURL *previewURL;
@property (nonatomic, assign) pid_t restorePid;
@property (nonatomic, strong) id keyMonitor;
@end

@implementation RimlessQuickLookController

- (instancetype)init {
    RimlessQuickLookHostWindow *win = [[RimlessQuickLookHostWindow alloc]
        initWithContentRect:NSMakeRect(-10000, -10000, 1, 1)
                  styleMask:NSWindowStyleMaskBorderless
                    backing:NSBackingStoreBuffered
                      defer:NO];
    [win setOpaque:NO];
    [win setBackgroundColor:[NSColor clearColor]];
    [win setIgnoresMouseEvents:YES];
    [win setCollectionBehavior:
        NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary |
        NSWindowCollectionBehaviorTransient];
    self = [super initWithWindow:win];
    return self;
}

- (void)cleanupAndRestore {
    if (self.keyMonitor) {
        [NSEvent removeMonitor:self.keyMonitor];
        self.keyMonitor = nil;
    }
    [self.window orderOut:nil];
    pid_t pid = self.restorePid;
    self.restorePid = 0;
    if (pid > 0 && pid != getpid()) {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (app) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            [app activateWithOptions:NSApplicationActivateIgnoringOtherApps];
#pragma clang diagnostic pop
        }
    }
}

- (BOOL)acceptsPreviewPanelControl:(QLPreviewPanel *)panel {
    (void)panel;
    return YES;
}

- (void)beginPreviewPanelControl:(QLPreviewPanel *)panel {
    panel.dataSource = self;
    panel.delegate = self;
}

- (void)endPreviewPanelControl:(QLPreviewPanel *)panel {
    panel.dataSource = nil;
    panel.delegate = nil;
    [self cleanupAndRestore];
}

- (NSInteger)numberOfPreviewItemsInPreviewPanel:(QLPreviewPanel *)panel {
    (void)panel;
    return self.previewURL ? 1 : 0;
}

- (id<QLPreviewItem>)previewPanel:(QLPreviewPanel *)panel previewItemAtIndex:(NSInteger)index {
    (void)panel;
    (void)index;
    return self.previewURL;
}

- (BOOL)previewPanel:(QLPreviewPanel *)panel handleEvent:(NSEvent *)event {
    if (event.type == NSEventTypeKeyDown) {
        // 53 = Escape, 49 = Space
        if (event.keyCode == 53 || event.keyCode == 49) {
            [panel orderOut:nil];
            [self cleanupAndRestore];
            return YES;
        }
    }
    return NO;
}

- (void)showURL:(NSURL *)url restorePid:(pid_t)pid {
    self.previewURL = url;
    self.restorePid = pid;

    [self.window makeKeyAndOrderFront:nil];
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    [NSApp activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop

    QLPreviewPanel *panel = [QLPreviewPanel sharedPreviewPanel];
    [panel setCollectionBehavior:
        NSWindowCollectionBehaviorMoveToActiveSpace |
        NSWindowCollectionBehaviorFullScreenAuxiliary];
    panel.dataSource = self;
    panel.delegate = self;
    [panel updateController];
    [panel reloadData];
    [panel makeKeyAndOrderFront:nil];

    if (self.keyMonitor) {
        [NSEvent removeMonitor:self.keyMonitor];
        self.keyMonitor = nil;
    }
    __weak RimlessQuickLookController *weakSelf = self;
    self.keyMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                                            handler:^NSEvent *(NSEvent *event) {
        QLPreviewPanel *activePanel = [QLPreviewPanel sharedPreviewPanelExists]
            ? [QLPreviewPanel sharedPreviewPanel]
            : nil;
        if (activePanel && activePanel.isVisible) {
            // 53 = Escape, 49 = Space, 13 = Cmd+W
            BOOL isCmdW = (event.keyCode == 13 && (event.modifierFlags & NSEventModifierFlagCommand));
            if (event.keyCode == 53 || event.keyCode == 49 || isCmdW) {
                [activePanel orderOut:nil];
                [weakSelf cleanupAndRestore];
                return nil;
            }
        }
        return event;
    }];
}

@end

static RimlessQuickLookController *g_ql_controller = NULL;

bool rimless_macos_quicklook_image(const char *utf8_path, int32_t restore_pid) {
    if (!utf8_path || utf8_path[0] == '\0') return false;
    @autoreleasepool {
        NSString *nsPath = [NSString stringWithUTF8String:utf8_path];
        if (!nsPath || nsPath.length == 0) return false;
        NSURL *url = [NSURL fileURLWithPath:nsPath];
        if (!url) return false;
        if (!g_ql_controller) {
            g_ql_controller = [[RimlessQuickLookController alloc] init];
        }
        [g_ql_controller showURL:url restorePid:(pid_t)restore_pid];
        return true;
    }
}

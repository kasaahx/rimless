#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <stdatomic.h>
#import <stdbool.h>
#import <os/lock.h>

/*
 * Lightweight macOS AppKit cursor shield running on Thread 0 (main thread) in
 * NSApplicationActivationPolicyAccessory mode (zero Dock icon, zero menu bar).
 *
 * On macOS 15+ (Sequoia / Tahoe), WindowServer ignores CGDisplayHideCursor and
 * CGAssociateMouseAndMouseCursorPosition(false) from non-active background CLI
 * processes — especially with third-party mouse drivers (Logi Options+) or when
 * crossing near the Dock. By briefly activating a 1x1 completely transparent
 * key window while Rimless is in `Sending` state, Rimless becomes the legitimate
 * foreground app in WindowServer so hardware cursor hiding and disassociation
 * work 100% natively, then immediately restores focus to the previous app on return.
 */

extern int _CGSDefaultConnection(void);
extern CGError CGSSetConnectionProperty(int cid, int target, CFStringRef key, CFTypeRef value);

@interface RimlessShieldWindow : NSWindow
@end

@implementation RimlessShieldWindow
- (BOOL)canBecomeKeyWindow {
    return YES;
}
- (BOOL)canBecomeMainWindow {
    return YES;
}
@end

static atomic_bool g_loop_running = false;
static atomic_bool g_stop_requested = false;
static atomic_bool g_shield_active = false;
static RimlessShieldWindow *g_window = nil;
static NSRunningApplication *g_prev_app = nil;
static NSCursor *g_blank_cursor = nil;
static BOOL g_ns_cursor_hidden = NO;
// The inactive and headless paths may run off the AppKit thread. Serialize the
// WindowServer call with its accounting so a concurrent restore always balances it.
static os_unfair_lock g_cursor_lock = OS_UNFAIR_LOCK_INIT;
static int g_cg_hide_depth = 0;

void rimless_cursor_hide(int limit) {
    os_unfair_lock_lock(&g_cursor_lock);
    if (g_cg_hide_depth < limit && CGDisplayHideCursor(CGMainDisplayID()) == kCGErrorSuccess)
        ++g_cg_hide_depth;
    os_unfair_lock_unlock(&g_cursor_lock);
}

bool rimless_cursor_hidden(void) {
    os_unfair_lock_lock(&g_cursor_lock);
    bool hidden = g_cg_hide_depth > 0;
    os_unfair_lock_unlock(&g_cursor_lock);
    return hidden;
}

void rimless_cursor_restore(bool wake) {
    os_unfair_lock_lock(&g_cursor_lock);
    if (wake && !g_cg_hide_depth) CGDisplayShowCursor(CGMainDisplayID());
    while (g_cg_hide_depth > 0) {
        if (CGDisplayShowCursor(CGMainDisplayID()) != kCGErrorSuccess) break;
        --g_cg_hide_depth;
    }
    os_unfair_lock_unlock(&g_cursor_lock);
}

static void enable_bg_cursor_prop(void) {
    int cid = _CGSDefaultConnection();
    CGSSetConnectionProperty(cid, cid, CFSTR("SetsCursorInBackground"), kCFBooleanTrue);
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    CGSetLocalEventsSuppressionInterval(0.0);
#pragma clang diagnostic pop
}

static NSPoint quartz_to_cocoa(double x, double y) {
    NSArray<NSScreen *> *screens = [NSScreen screens];
    CGFloat primary_h = (screens.count > 0) ? screens[0].frame.size.height : 1080.0;
    return NSMakePoint(x, primary_h - y - 1.0);
}

static void ensure_window_on_main(void) {
    if (g_blank_cursor == nil) {
        NSImage *img = [[NSImage alloc] initWithSize:NSMakeSize(1, 1)];
        g_blank_cursor = [[NSCursor alloc] initWithImage:img hotSpot:NSZeroPoint];
    }
    if (g_window != nil) {
        return;
    }
    g_window = [[RimlessShieldWindow alloc]
        initWithContentRect:NSMakeRect(0, 0, 1, 1)
                  styleMask:NSWindowStyleMaskBorderless
                    backing:NSBackingStoreBuffered
                      defer:NO];
    [g_window setOpaque:NO];
    /* Non-zero sub-pixel alpha keeps the 1x1 window invisible while still eligible
     * for WindowServer key/cursor ownership on macOS 15/26. */
    [g_window setAlphaValue:0.004];
    [g_window setBackgroundColor:[NSColor colorWithWhite:0.0 alpha:0.004]];
    [g_window setHasShadow:NO];
    [g_window setIgnoresMouseEvents:NO];
    [g_window setLevel:NSScreenSaverWindowLevel];
    [g_window setCollectionBehavior:(NSWindowCollectionBehaviorCanJoinAllSpaces |
                                     NSWindowCollectionBehaviorFullScreenAuxiliary |
                                     NSWindowCollectionBehaviorStationary)];
}

static void activate_self_on_main(void) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    [NSApp activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop
    if (@available(macOS 14.0, *)) {
        [NSApp activate];
    }
}

static void stop_app_on_main(void) {
    CGAssociateMouseAndMouseCursorPosition(1);
    rimless_cursor_restore(false);
    if (g_ns_cursor_hidden) {
        [NSCursor unhide];
        g_ns_cursor_hidden = NO;
    }
    [[NSCursor arrowCursor] set];
    [g_window orderOut:nil];
    if (g_prev_app != nil) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [g_prev_app activateWithOptions:NSApplicationActivateIgnoringOtherApps];
#pragma clang diagnostic pop
        g_prev_app = nil;
    }
    [NSApp stop:nil];
    /* Post a dummy event so [NSApp run] wakes up and exits immediately. */
    NSEvent *wake = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                       location:NSZeroPoint
                                  modifierFlags:0
                                      timestamp:0
                                   windowNumber:0
                                        context:nil
                                        subtype:0
                                          data1:0
                                          data2:0];
    if (wake != nil) {
        [NSApp postEvent:wake atStart:YES];
    }
}

void rimless_cursor_shield_run_loop(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        enable_bg_cursor_prop();
        ensure_window_on_main();
        atomic_store_explicit(&g_loop_running, true, memory_order_release);
        if (atomic_load_explicit(&g_stop_requested, memory_order_acquire)) {
            atomic_store_explicit(&g_loop_running, false, memory_order_release);
            return;
        }
        [NSApp run];
        atomic_store_explicit(&g_loop_running, false, memory_order_release);
    }
}

void rimless_cursor_shield_stop_loop(void) {
    atomic_store_explicit(&g_shield_active, false, memory_order_release);
    atomic_store_explicit(&g_stop_requested, true, memory_order_release);
    dispatch_async(dispatch_get_main_queue(), ^{
        if (atomic_load_explicit(&g_loop_running, memory_order_acquire)) {
            stop_app_on_main();
        }
    });
}

bool rimless_cursor_shield_is_running(void) {
    return atomic_load_explicit(&g_loop_running, memory_order_acquire);
}

extern void rimless_mark_cursor_shield_warp(void);

void rimless_cursor_shield_engage(double anchor_x, double anchor_y) {
    atomic_store_explicit(&g_shield_active, true, memory_order_release);
    if (!atomic_load_explicit(&g_loop_running, memory_order_acquire)) {
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!atomic_load_explicit(&g_shield_active, memory_order_acquire)) {
            return;
        }
        ensure_window_on_main();

        NSRunningApplication *front = [[NSWorkspace sharedWorkspace] frontmostApplication];
        NSRunningApplication *me = [NSRunningApplication currentApplication];
        if (front != nil && me != nil && front.processIdentifier != me.processIdentifier) {
            g_prev_app = front;
        }

        [g_window setFrameOrigin:quartz_to_cocoa(anchor_x, anchor_y)];
        [g_window orderFrontRegardless];
        [g_window makeKeyAndOrderFront:nil];
        activate_self_on_main();

        enable_bg_cursor_prop();
        [g_blank_cursor set];
        rimless_mark_cursor_shield_warp();
        CGWarpMouseCursorPosition(CGPointMake(anchor_x, anchor_y));
        CGAssociateMouseAndMouseCursorPosition(0);
        rimless_cursor_hide(1);
        if (!g_ns_cursor_hidden) {
            [NSCursor hide];
            g_ns_cursor_hidden = YES;
        }
    });
}

void rimless_cursor_shield_maintain(bool has_anchor, double anchor_x, double anchor_y) {
    if (!atomic_load_explicit(&g_shield_active, memory_order_acquire) ||
        !atomic_load_explicit(&g_loop_running, memory_order_acquire)) {
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!atomic_load_explicit(&g_shield_active, memory_order_acquire)) {
            return;
        }
        if (![NSApp isActive]) {
            if (has_anchor) {
                [g_window setFrameOrigin:quartz_to_cocoa(anchor_x, anchor_y)];
            }
            [g_window orderFrontRegardless];
            [g_window makeKeyAndOrderFront:nil];
            activate_self_on_main();
        }
        [g_blank_cursor set];
        CGAssociateMouseAndMouseCursorPosition(0);
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        boolean_t visible = CGCursorIsVisible();
#pragma clang diagnostic pop
        if (visible) {
            rimless_cursor_hide(3);
            if (has_anchor) {
                rimless_mark_cursor_shield_warp();
                CGWarpMouseCursorPosition(CGPointMake(anchor_x, anchor_y));
            }
        }
    });
}

void rimless_cursor_shield_disengage(bool wake) {
    atomic_store_explicit(&g_shield_active, false, memory_order_release);
    /* Synchronously re-associate immediately so emergency escape is zero-latency. */
    CGAssociateMouseAndMouseCursorPosition(1);
    rimless_cursor_restore(wake);
    if (!atomic_load_explicit(&g_loop_running, memory_order_acquire)) {
        return;
    }
    dispatch_async(dispatch_get_main_queue(), ^{
        if (atomic_load_explicit(&g_shield_active, memory_order_acquire)) {
            return;
        }
        CGAssociateMouseAndMouseCursorPosition(1);
        // Balance an engage already executing when the background thread released control.
        rimless_cursor_restore(false);
        if (g_ns_cursor_hidden) {
            [NSCursor unhide];
            g_ns_cursor_hidden = NO;
        }
        [[NSCursor arrowCursor] set];
        [g_window orderOut:nil];
        if (g_prev_app != nil) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            [g_prev_app activateWithOptions:NSApplicationActivateIgnoringOtherApps];
#pragma clang diagnostic pop
            g_prev_app = nil;
        }
    });
}

/*
 * Native macOS foreground-app & active-Space change observer using NSWorkspace's
 * notification center (replaces 300ms polling with zero-idle-CPU event delivery).
 */
typedef void (*rimless_fg_callback_t)(void *ctx);

static id g_fg_app_observer = nil;
static id g_fg_space_observer = nil;
static NSOperationQueue *g_fg_queue = nil;

void rimless_start_foreground_observer(rimless_fg_callback_t cb, void *ctx) {
    if (cb == NULL) {
        return;
    }
    NSNotificationCenter *nc = [[NSWorkspace sharedWorkspace] notificationCenter];
    if (g_fg_app_observer != nil) {
        [nc removeObserver:g_fg_app_observer];
        g_fg_app_observer = nil;
    }
    if (g_fg_space_observer != nil) {
        [nc removeObserver:g_fg_space_observer];
        g_fg_space_observer = nil;
    }
    if (g_fg_queue == nil) {
        g_fg_queue = [[NSOperationQueue alloc] init];
        g_fg_queue.maxConcurrentOperationCount = 1;
        g_fg_queue.name = @"io.rimless.foreground-observer";
    }
    g_fg_app_observer = [nc addObserverForName:NSWorkspaceDidActivateApplicationNotification
                                        object:nil
                                         queue:g_fg_queue
                                    usingBlock:^(__unused NSNotification *note) {
                                        cb(ctx);
                                    }];
    g_fg_space_observer = [nc addObserverForName:NSWorkspaceActiveSpaceDidChangeNotification
                                          object:nil
                                           queue:g_fg_queue
                                      usingBlock:^(__unused NSNotification *note) {
                                          cb(ctx);
                                      }];
}

void rimless_stop_foreground_observer(void) {
    NSNotificationCenter *nc = [[NSWorkspace sharedWorkspace] notificationCenter];
    if (g_fg_app_observer != nil) {
        [nc removeObserver:g_fg_app_observer];
        g_fg_app_observer = nil;
    }
    if (g_fg_space_observer != nil) {
        [nc removeObserver:g_fg_space_observer];
        g_fg_space_observer = nil;
    }
    if (g_fg_queue != nil) {
        [g_fg_queue waitUntilAllOperationsAreFinished];
    }
}

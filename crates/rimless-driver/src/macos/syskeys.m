#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#include <stdbool.h>
#include <stdint.h>

static NSString *g_last_non_ascii_source_id = nil;
static NSObject *g_ime_lock = nil;

static NSObject *ime_lock(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        g_ime_lock = [NSObject new];
    });
    return g_ime_lock;
}

// Parses a macOS `NSEventTypeSystemDefined` (CGEventType = 14) media/brightness key event.
// Returns true iff the event is an aux control button key-down (`0x0A`) or key-up (`0x0B`).
bool rimless_parse_sysdefined(CGEventRef cg_event, int32_t *out_key_type, bool *out_is_down) {
    if (!cg_event || !out_key_type || !out_is_down) return false;
    @autoreleasepool {
        NSEvent *ev = [NSEvent eventWithCGEvent:cg_event];
        if (!ev || ev.type != NSEventTypeSystemDefined || ev.subtype != 8) {
            return false;
        }
        NSInteger data1 = ev.data1;
        int32_t key_type = (int32_t)((data1 & 0xFFFF0000) >> 16);
        int32_t key_flags = (int32_t)(data1 & 0x0000FFFF);
        int32_t key_state = (key_flags & 0xFF00) >> 8;
        if (key_state != 0x0A && key_state != 0x0B) {
            return false;
        }
        *out_key_type = key_type;
        *out_is_down = (key_state == 0x0A);
        return true;
    }
}

// Posts a macOS `NSEventTypeSystemDefined` media/brightness key event tagged with `magic_tag`.
bool rimless_post_sysdefined(int32_t key_type, bool is_down, int64_t magic_tag) {
    @autoreleasepool {
        NSEventModifierFlags flags = is_down ? 0x0a00 : 0x0b00;
        NSInteger data1 = ((NSInteger)key_type << 16) | ((is_down ? 0x0a : 0x0b) << 8);
        NSEvent *ev = [NSEvent otherEventWithType:NSEventTypeSystemDefined
                                         location:NSZeroPoint
                                    modifierFlags:flags
                                        timestamp:0
                                     windowNumber:0
                                          context:nil
                                          subtype:8
                                            data1:data1
                                            data2:-1];
        if (!ev) return false;
        CGEventRef cg = ev.CGEvent;
        if (!cg) return false;
        CGEventSetIntegerValueField(cg, kCGEventSourceUserData, magic_tag);
        CGEventPost(kCGHIDEventTap, cg);
        return true;
    }
}

static bool source_is_ascii(TISInputSourceRef src) {
    if (!src) return false;
    CFBooleanRef val = (CFBooleanRef)TISGetInputSourceProperty(src, kTISPropertyInputSourceIsASCIICapable);
    return val && CFGetTypeID(val) == CFBooleanGetTypeID() && CFBooleanGetValue(val);
}

static NSString *source_id(TISInputSourceRef src) {
    if (!src) return nil;
    CFStringRef sid = (CFStringRef)TISGetInputSourceProperty(src, kTISPropertyInputSourceID);
    return sid ? (__bridge NSString *)sid : nil;
}

// Returns true when macOS "Use Caps Lock to switch to and from ABC" (`TISRomanSwitchState`)
// is enabled and at least one non-ASCII input source is selectable.
bool rimless_caps_lock_switches_input_source(void) {
    @autoreleasepool {
        Boolean exists = false;
        CFIndex state = CFPreferencesGetAppIntegerValue(
            CFSTR("TISRomanSwitchState"),
            kCFPreferencesAnyApplication,
            &exists
        );
        if (!exists || state == 0) {
            return false;
        }
        NSDictionary *filter = @{
            (__bridge NSString *)kTISPropertyInputSourceCategory: (__bridge NSString *)kTISCategoryKeyboardInputSource,
            (__bridge NSString *)kTISPropertyInputSourceIsSelectCapable: @YES,
        };
        CFArrayRef list = TISCreateInputSourceList((__bridge CFDictionaryRef)filter, false);
        if (!list) return false;
        bool has_non_ascii = false;
        CFIndex count = CFArrayGetCount(list);
        for (CFIndex i = 0; i < count; ++i) {
            TISInputSourceRef s = (TISInputSourceRef)CFArrayGetValueAtIndex(list, i);
            if (!source_is_ascii(s)) {
                has_non_ascii = true;
                break;
            }
        }
        CFRelease(list);
        return has_non_ascii;
    }
}

// Toggles between an ASCII-capable layout (e.g. ABC / US) and the user's last non-ASCII
// input source (e.g. Pinyin / Shuangpin / WeType), matching native macOS CapsLock IME switching.
bool rimless_toggle_input_source_roman(void) {
    @autoreleasepool {
        TISInputSourceRef current = TISCopyCurrentKeyboardInputSource();
        if (!current) return false;
        bool cur_ascii = source_is_ascii(current);
        NSString *cur_id = source_id(current);

        NSDictionary *filter = @{
            (__bridge NSString *)kTISPropertyInputSourceCategory: (__bridge NSString *)kTISCategoryKeyboardInputSource,
            (__bridge NSString *)kTISPropertyInputSourceIsSelectCapable: @YES,
        };
        CFArrayRef list = TISCreateInputSourceList((__bridge CFDictionaryRef)filter, false);
        if (!list) {
            CFRelease(current);
            return false;
        }

        TISInputSourceRef target = NULL;
        CFIndex count = CFArrayGetCount(list);
        @synchronized(ime_lock()) {
            if (!cur_ascii) {
                if (cur_id.length) {
                    g_last_non_ascii_source_id = [cur_id copy];
                }
                // Switch to ABC/US or the first ASCII-capable keyboard layout.
                TISInputSourceRef fallback_ascii = NULL;
                for (CFIndex i = 0; i < count; ++i) {
                    TISInputSourceRef s = (TISInputSourceRef)CFArrayGetValueAtIndex(list, i);
                    if (!source_is_ascii(s)) continue;
                    NSString *sid = source_id(s);
                    if (!fallback_ascii) fallback_ascii = s;
                    if ([sid isEqualToString:@"com.apple.keylayout.ABC"] ||
                        [sid isEqualToString:@"com.apple.keylayout.US"]) {
                        target = s;
                        break;
                    }
                }
                if (!target) target = fallback_ascii;
            } else {
                // Switch back to the last used non-ASCII input source (or first available one).
                TISInputSourceRef fallback_non_ascii = NULL;
                for (CFIndex i = 0; i < count; ++i) {
                    TISInputSourceRef s = (TISInputSourceRef)CFArrayGetValueAtIndex(list, i);
                    if (source_is_ascii(s)) continue;
                    NSString *sid = source_id(s);
                    if (!fallback_non_ascii) fallback_non_ascii = s;
                    if (g_last_non_ascii_source_id && [sid isEqualToString:g_last_non_ascii_source_id]) {
                        target = s;
                        break;
                    }
                }
                if (!target) target = fallback_non_ascii;
            }
        }

        bool ok = false;
        if (target) {
            ok = (TISSelectInputSource(target) == noErr);
        }
        CFRelease(list);
        CFRelease(current);
        return ok;
    }
}

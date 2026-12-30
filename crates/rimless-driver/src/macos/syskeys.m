#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#include <IOKit/hidsystem/IOHIDLib.h>
#include <IOKit/hidsystem/IOHIDShared.h>
#include <stdbool.h>
#include <stdint.h>
#include <unistd.h>

// Private but stable IOKit HIDEventSystem client APIs used by `/usr/bin/hidutil`.
typedef struct __IOHIDEventSystemClient *IOHIDEventSystemClientRef;
typedef struct __IOHIDServiceClient *IOHIDServiceClientRef;

extern IOHIDEventSystemClientRef IOHIDEventSystemClientCreate(CFAllocatorRef allocator);
extern CFArrayRef IOHIDEventSystemClientCopyServices(IOHIDEventSystemClientRef client);
extern Boolean IOHIDServiceClientConformsTo(IOHIDServiceClientRef service, uint32_t usagePage, uint32_t usage);
extern CFTypeRef IOHIDServiceClientCopyProperty(IOHIDServiceClientRef service, CFStringRef key);
extern Boolean IOHIDServiceClientSetProperty(IOHIDServiceClientRef service, CFStringRef key, CFTypeRef property);

static const uint64_t kRimlessHidCapsLock = 0x700000039ULL;
// Unused macOS virtual F19 key (`kVK_F19 = 0x50`), remapped only while Rimless is swallowing
// remote input so macOS HIToolbox never consumes CapsLock locally before CGEventTap sees it.
static const uint64_t kRimlessHidF19      = 0x70000006EULL;

static NSString *g_last_non_ascii_source_id = nil;
static _Atomic bool g_caps_switched_from_cjk = false;
static NSObject *g_ime_lock = nil;
static _Atomic bool g_caps_remap_active = false;

static NSObject *ime_lock(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        g_ime_lock = [NSObject new];
    });
    return g_ime_lock;
}

static dispatch_queue_t remap_queue(void) {
    static dispatch_queue_t q = nil;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        q = dispatch_queue_create("io.github.kasaahx.rimless.hidremap", DISPATCH_QUEUE_SERIAL);
    });
    return q;
}

static bool is_rimless_caps_entry(id item) {
    if (![item isKindOfClass:[NSDictionary class]]) return false;
    NSDictionary *dict = (NSDictionary *)item;
    NSNumber *src = dict[@"HIDKeyboardModifierMappingSrc"];
    NSNumber *dst = dict[@"HIDKeyboardModifierMappingDst"];
    return src && dst && src.unsignedLongLongValue == kRimlessHidCapsLock &&
           dst.unsignedLongLongValue == kRimlessHidF19;
}

static bool has_any_caps_src_entry(NSArray *arr) {
    for (id item in arr) {
        if (![item isKindOfClass:[NSDictionary class]]) continue;
        NSNumber *src = ((NSDictionary *)item)[@"HIDKeyboardModifierMappingSrc"];
        if (src && src.unsignedLongLongValue == kRimlessHidCapsLock) {
            return true;
        }
    }
    return false;
}

// Dynamically remaps hardware CapsLock -> F19 across IOHID keyboard services while swallowing,
// preserving any pre-existing user `UserKeyMapping` entries (including custom CapsLock remaps).
static bool apply_caps_lock_remap_locked(bool enabled) {
    @autoreleasepool {
        IOHIDEventSystemClientRef client = IOHIDEventSystemClientCreate(kCFAllocatorDefault);
        if (!client) {
            g_caps_remap_active = false;
            return false;
        }
        CFArrayRef services = IOHIDEventSystemClientCopyServices(client);
        bool any_applied = false;
        if (services) {
            CFIndex count = CFArrayGetCount(services);
            NSDictionary *rimlessEntry = @{
                @"HIDKeyboardModifierMappingSrc": @(kRimlessHidCapsLock),
                @"HIDKeyboardModifierMappingDst": @(kRimlessHidF19),
            };
            for (CFIndex i = 0; i < count; ++i) {
                IOHIDServiceClientRef svc = (IOHIDServiceClientRef)CFArrayGetValueAtIndex(services, i);
                if (!svc) continue;
                // Match every keyboard service (including composite USB/2.4G/Bluetooth keyboards
                // whose PrimaryUsage is 128/SystemControl but conform to GenericDesktop/Keyboard).
                if (!IOHIDServiceClientConformsTo(svc, 1, 6)) continue;

                CFTypeRef raw = IOHIDServiceClientCopyProperty(svc, CFSTR("UserKeyMapping"));
                NSArray *existing = nil;
                if (raw && CFGetTypeID(raw) == CFArrayGetTypeID()) {
                    existing = (__bridge NSArray *)raw;
                }

                if (enabled) {
                    if (existing && has_any_caps_src_entry(existing)) {
                        // Respect user's own CapsLock remap (or already remapped by us).
                        for (id item in existing) {
                            if (is_rimless_caps_entry(item)) {
                                any_applied = true;
                                break;
                            }
                        }
                    } else {
                        NSMutableArray *next = existing ? [existing mutableCopy] : [NSMutableArray array];
                        [next addObject:rimlessEntry];
                        if (IOHIDServiceClientSetProperty(svc, CFSTR("UserKeyMapping"), (__bridge CFTypeRef)next)) {
                            any_applied = true;
                        }
                    }
                } else {
                    if (existing && existing.count > 0) {
                        NSMutableArray *filtered = [NSMutableArray arrayWithCapacity:existing.count];
                        bool removed = false;
                        for (id item in existing) {
                            if (is_rimless_caps_entry(item)) {
                                removed = true;
                            } else {
                                [filtered addObject:item];
                            }
                        }
                        if (removed) {
                            IOHIDServiceClientSetProperty(svc, CFSTR("UserKeyMapping"), (__bridge CFTypeRef)filtered);
                        }
                    }
                }
                if (raw) CFRelease(raw);
            }
            CFRelease(services);
        }
        CFRelease(client);
        g_caps_remap_active = enabled ? any_applied : false;
        return enabled ? any_applied : true;
    }
}

bool rimless_set_caps_lock_remap_sync(bool enabled) {
    __block bool ok = false;
    dispatch_sync(remap_queue(), ^{
        ok = apply_caps_lock_remap_locked(enabled);
    });
    return ok;
}

void rimless_set_caps_lock_remap_async(bool enabled) {
    if (!enabled) {
        g_caps_remap_active = false;
    }
    dispatch_async(remap_queue(), ^{
        apply_caps_lock_remap_locked(enabled);
    });
}

bool rimless_caps_lock_remap_is_active(void) {
    return g_caps_remap_active;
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
// input source (e.g. Pinyin / Shuangpin / WeType).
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

// Posts the complete modifier+key chord (`FlagsChanged(down)` -> `KeyDown` -> `KeyUp` ->
// `FlagsChanged(up)`) for macOS's enabled SymbolicHotKey 60 ("Select the previous input source",
// default Ctrl+Space) or 61. This invokes WindowServer's native input-source switcher directly,
// completely avoiding macOS's `TISSelectInputSource` CJK engine-stall bug (WeType/Pinyin/Rime).
static bool post_symbolic_input_switch(int64_t magic_tag) {
    @autoreleasepool {
        CFPropertyListRef allKeys = CFPreferencesCopyAppValue(
            CFSTR("AppleSymbolicHotKeys"),
            CFSTR("com.apple.symbolichotkeys")
        );
        int64_t keycode = -1;
        uint64_t flags = 0;
        if (allKeys && CFGetTypeID(allKeys) == CFDictionaryGetTypeID()) {
            NSDictionary *dict = (__bridge NSDictionary *)allKeys;
            for (NSString *hkId in @[@"60", @"61"]) {
                NSDictionary *entry = dict[hkId];
                if (![entry isKindOfClass:[NSDictionary class]]) {
                    // Fresh macOS installs may omit key 60 from the plist while its default
                    // Ctrl+Space ("Select the previous input source") is active.
                    if ([hkId isEqualToString:@"60"]) {
                        keycode = 49; // kVK_Space
                        flags = kCGEventFlagMaskControl;
                        break;
                    }
                    continue;
                }
                NSNumber *enabled = entry[@"enabled"];
                if (!enabled || !enabled.boolValue) continue;
                NSDictionary *val = entry[@"value"];
                if (![val isKindOfClass:[NSDictionary class]]) continue;
                NSArray *params = val[@"parameters"];
                if (![params isKindOfClass:[NSArray class]] || params.count < 3) continue;
                NSNumber *kc = params[1];
                NSNumber *fl = params[2];
                if ([kc isKindOfClass:[NSNumber class]] && [fl isKindOfClass:[NSNumber class]]) {
                    keycode = kc.longLongValue;
                    flags = fl.unsignedLongLongValue;
                    break;
                }
            }
        } else {
            keycode = 49; // kVK_Space
            flags = kCGEventFlagMaskControl;
        }
        if (allKeys) CFRelease(allKeys);
        // Valid macOS virtual keycodes are 0x00..=0x7F; 0xFFFF (65535) is macOS's sentinel
        // for an unassigned hotkey slot in `com.apple.symbolichotkeys.plist`.
        if (keycode < 0 || keycode > 0x7F) return false;

        CGEventSourceRef src = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
        if (!src) return false;

        CGKeyCode mods[4];
        CGEventFlags modMasks[4];
        int modCount = 0;
        // Include device-side modifier masks (`NX_DEVICEL*KEYMASK`) and NonCoalesced (`0x100`)
        // to match genuine hardware HID modifier transitions expected by WindowServer.
        if (flags & kCGEventFlagMaskControl) {
            mods[modCount] = 0x3B;
            modMasks[modCount] = kCGEventFlagMaskControl | 0x00000001ULL;
            modCount++;
        }
        if (flags & kCGEventFlagMaskAlternate) {
            mods[modCount] = 0x3A;
            modMasks[modCount] = kCGEventFlagMaskAlternate | 0x00000020ULL;
            modCount++;
        }
        if (flags & kCGEventFlagMaskShift) {
            mods[modCount] = 0x38;
            modMasks[modCount] = kCGEventFlagMaskShift | 0x00000002ULL;
            modCount++;
        }
        if (flags & kCGEventFlagMaskCommand) {
            mods[modCount] = 0x37;
            modMasks[modCount] = kCGEventFlagMaskCommand | 0x00000008ULL;
            modCount++;
        }

        CGEventFlags activeFlags = kCGEventFlagMaskNonCoalesced;
        for (int i = 0; i < modCount; ++i) {
            activeFlags |= modMasks[i];
            CGEventRef md = CGEventCreateKeyboardEvent(src, mods[i], true);
            if (md) {
                CGEventSetType(md, kCGEventFlagsChanged);
                CGEventSetFlags(md, activeFlags);
                CGEventSetIntegerValueField(md, kCGEventSourceUserData, magic_tag);
                CGEventPost(kCGHIDEventTap, md);
                CFRelease(md);
            }
        }
        if (modCount > 0) usleep(6000);

        CGEventFlags keyFlags = ((CGEventFlags)flags) | activeFlags;
        CGEventRef down = CGEventCreateKeyboardEvent(src, (CGKeyCode)keycode, true);
        bool ok = (down != NULL);
        if (down) {
            CGEventSetFlags(down, keyFlags);
            CGEventSetIntegerValueField(down, kCGEventSourceUserData, magic_tag);
            CGEventPost(kCGHIDEventTap, down);
            CFRelease(down);
            usleep(14000);
            // Create KeyUp after the sleep so WindowServer sees a strictly increasing timestamp.
            CGEventRef up = CGEventCreateKeyboardEvent(src, (CGKeyCode)keycode, false);
            if (up) {
                CGEventSetFlags(up, keyFlags);
                CGEventSetIntegerValueField(up, kCGEventSourceUserData, magic_tag);
                CGEventPost(kCGHIDEventTap, up);
                CFRelease(up);
            } else {
                ok = false;
            }
            usleep(6000);
        }

        for (int i = modCount - 1; i >= 0; --i) {
            activeFlags &= ~modMasks[i];
            CGEventRef mu = CGEventCreateKeyboardEvent(src, mods[i], false);
            if (mu) {
                CGEventSetType(mu, kCGEventFlagsChanged);
                CGEventSetFlags(mu, activeFlags);
                CGEventSetIntegerValueField(mu, kCGEventSourceUserData, magic_tag);
                CGEventPost(kCGHIDEventTap, mu);
                CFRelease(mu);
            }
        }

        CFRelease(src);
        return ok;
    }
}

bool rimless_switch_macos_input_source(int64_t magic_tag) {
    g_caps_switched_from_cjk = false;
    if (post_symbolic_input_switch(magic_tag)) {
        return true;
    }
    return rimless_toggle_input_source_roman();
}

// When CapsLock turns ON while a CJK IME (e.g. WeType / Pinyin) is active, switch to ABC
// using native SymbolicHotKey 60 (or ABC fallback) so `AlphaShift` produces real uppercase
// letters and restoring CJK on CapsLock OFF never stalls the IME engine.
void rimless_caps_lock_enter_ascii_if_needed(int64_t magic_tag) {
    @autoreleasepool {
        TISInputSourceRef current = TISCopyCurrentKeyboardInputSource();
        if (!current) return;
        bool is_ascii = source_is_ascii(current);
        CFRelease(current);
        if (is_ascii) return;
        if (post_symbolic_input_switch(magic_tag) || rimless_toggle_input_source_roman()) {
            g_caps_switched_from_cjk = true;
        }
    }
}

void rimless_caps_lock_restore_ime_if_needed(int64_t magic_tag) {
    if (!g_caps_switched_from_cjk) return;
    g_caps_switched_from_cjk = false;
    @autoreleasepool {
        TISInputSourceRef current = TISCopyCurrentKeyboardInputSource();
        if (!current) return;
        bool is_ascii = source_is_ascii(current);
        CFRelease(current);
        if (!is_ascii) return;
        if (!post_symbolic_input_switch(magic_tag)) {
            rimless_toggle_input_source_roman();
        }
    }
}

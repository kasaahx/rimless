import Cocoa
import CoreGraphics
import Darwin
import Foundation

// Automated macOS WindowServer / AppKit / IOHIDEvent verification probe for Rimless.
//
// Subcommands:
//   inspect-env
//     Prints OS permission, lock state, display size, and Dock/NotificationCenter window counts.
//   tap-monitor [--duration <secs>] [--swallow-magic]
//     Installs a Session CGEventTap that decodes every RIMLESS_MAGIC_TAG event via:
//       - Raw CGEvent private fields (55, 110, 113, 114, 115, 123, 124, 132, 135, 136, 165, ...)
//       - Real AppKit NSEvent(cgEvent:) decoding
//       - Real SkyLight/IOKit SLEventCopyIOHIDEvent decoding (type, phase, motion, flavor, progress, velocity)
//     Optionally swallows tagged test events so automated loopback tests never disturb the desktop.
//   appkit-window --mode <pid|live> [--timeout <secs>]
//     Runs a real NSApplication + NSWindow + NSView probe logging delivered NSEvents as JSON lines.
//   window-snapshot
//     Prints a JSON snapshot of on-screen windows (Dock, NotificationCenter, normal app windows).

let RIMLESS_MAGIC_TAG: Int64 = 0x5249_4D4C_5353_0001

func emitJSON(_ obj: [String: Any]) {
    if let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]),
       let s = String(data: data, encoding: .utf8)
    {
        print(s)
        fflush(stdout)
    }
}

struct HidInspector {
    typealias CopyHidFn = @convention(c) (CGEvent) -> UnsafeMutableRawPointer?
    typealias GetTypeFn = @convention(c) (UnsafeMutableRawPointer) -> UInt32
    typealias GetPhaseFn = @convention(c) (UnsafeMutableRawPointer) -> UInt8
    typealias GetIntFn = @convention(c) (UnsafeMutableRawPointer, UInt32) -> Int
    typealias GetFloatFn = @convention(c) (UnsafeMutableRawPointer, UInt32) -> Double
    typealias GetChildrenFn = @convention(c) (UnsafeMutableRawPointer) -> Unmanaged<CFArray>?

    let copyHid: CopyHidFn
    let getType: GetTypeFn
    let getPhase: GetPhaseFn
    let getInt: GetIntFn
    let getFloat: GetFloatFn
    let getChildren: GetChildrenFn?

    init?() {
        guard let sl = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY),
              let io = dlopen("/System/Library/Frameworks/IOKit.framework/IOKit", RTLD_LAZY),
              let pCopy = dlsym(sl, "SLEventCopyIOHIDEvent"),
              let pType = dlsym(io, "IOHIDEventGetType"),
              let pPhase = dlsym(io, "IOHIDEventGetPhase"),
              let pInt = dlsym(io, "IOHIDEventGetIntegerValue"),
              let pFloat = dlsym(io, "IOHIDEventGetFloatValue")
        else {
            return nil
        }
        copyHid = unsafeBitCast(pCopy, to: CopyHidFn.self)
        getType = unsafeBitCast(pType, to: GetTypeFn.self)
        getPhase = unsafeBitCast(pPhase, to: GetPhaseFn.self)
        getInt = unsafeBitCast(pInt, to: GetIntFn.self)
        getFloat = unsafeBitCast(pFloat, to: GetFloatFn.self)
        if let pChild = dlsym(io, "IOHIDEventGetChildren") {
            getChildren = unsafeBitCast(pChild, to: GetChildrenFn.self)
        } else {
            getChildren = nil
        }
    }

    func inspect(_ ev: CGEvent) -> [String: Any]? {
        guard let hid = copyHid(ev) else { return nil }
        defer { Unmanaged<AnyObject>.fromOpaque(hid).release() }
        let hidType = getType(hid)
        var info: [String: Any] = [
            "type": Int(hidType),
            "phase": Int(getPhase(hid)),
        ]
        if hidType == 23 {
            info["motion"] = getInt(hid, (23 << 16) | 1)
            info["progress"] = getFloat(hid, (23 << 16) | 2)
            info["flavor"] = getInt(hid, (23 << 16) | 5)
        }
        if let getChildren = getChildren,
           let childrenUnmanaged = getChildren(hid)
        {
            let arr = childrenUnmanaged.takeUnretainedValue()
            let count = CFArrayGetCount(arr)
            info["child_count"] = count
            for i in 0 ..< count {
                if let rawChild = CFArrayGetValueAtIndex(arr, i) {
                    let child = UnsafeMutableRawPointer(mutating: rawChild)
                    if getType(child) == 9 { // kIOHIDEventTypeVelocity
                        info["vel_x"] = getFloat(child, (9 << 16) | 0)
                        info["vel_y"] = getFloat(child, (9 << 16) | 1)
                    }
                }
            }
        }
        return info
    }
}

func isScreenLocked() -> Bool {
    guard let dict = CGSessionCopyCurrentDictionary() as? [String: Any] else { return false }
    if let locked = dict["CGSSessionScreenIsLocked"] as? Bool { return locked }
    if let num = dict["CGSSessionScreenIsLocked"] as? Int { return num != 0 }
    return false
}

func collectWindowSnapshot() -> [String: Any] {
    let raw = (CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? []
    // Window owner names are localized (e.g. Dock appears as 程序坞).
    let dockPIDs = Set(NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.dock").map { $0.processIdentifier })
    let ncPIDs = Set(NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.notificationcenterui").map { $0.processIdentifier })
    var dockWins: [[String: Any]] = []
    var ncWins: [[String: Any]] = []
    var normalWins: [[String: Any]] = []
    for w in raw {
        let owner = (w[kCGWindowOwnerName as String] as? String) ?? ""
        let layer = (w[kCGWindowLayer as String] as? Int) ?? 0
        let alpha = (w[kCGWindowAlpha as String] as? Double) ?? 0.0
        let wid = (w[kCGWindowNumber as String] as? Int) ?? 0
        let b = (w[kCGWindowBounds as String] as? [String: Any]) ?? [:]
        let entry: [String: Any] = [
            "id": wid,
            "owner": owner,
            "layer": layer,
            "alpha": alpha,
            "x": (b["X"] as? Double) ?? 0.0,
            "y": (b["Y"] as? Double) ?? 0.0,
            "w": (b["Width"] as? Double) ?? 0.0,
            "h": (b["Height"] as? Double) ?? 0.0,
        ]
        let pid = (w[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value ?? -1
        if dockPIDs.contains(pid) || owner == "Dock" {
            dockWins.append(entry)
        } else if ncPIDs.contains(pid) || owner.contains("NotificationCenter") || owner.contains("通知中心") {
            ncWins.append(entry)
        } else if layer == 0 && alpha > 0.1 {
            normalWins.append(entry)
        }
    }
    return [
        "dock_count": dockWins.count,
        "nc_count": ncWins.count,
        "normal_count": normalWins.count,
        "dock_windows": dockWins,
        "nc_windows": ncWins,
        "normal_windows": normalWins,
    ]
}

func runInspectEnv() {
    let bounds = CGDisplayBounds(CGMainDisplayID())
    let snap = collectWindowSnapshot()
    emitJSON([
        "kind": "env",
        "ax_trusted": AXIsProcessTrusted(),
        "listen_trusted": CGPreflightListenEventAccess(),
        "post_trusted": CGPreflightPostEventAccess(),
        "screen_locked": isScreenLocked(),
        "main_display_w": Double(bounds.width),
        "main_display_h": Double(bounds.height),
        "dock_count": snap["dock_count"] ?? 0,
        "nc_count": snap["nc_count"] ?? 0,
        "normal_count": snap["normal_count"] ?? 0,
    ])
}

func decodeCGEvent(_ type: CGEventType, _ event: CGEvent, _ hidInspector: HidInspector?) -> [String: Any] {
    var obj: [String: Any] = [
        "kind": "tap_event",
        "cg_type": Int(type.rawValue),
        "flags": Int64(event.flags.rawValue),
        "x": Double(event.location.x),
        "y": Double(event.location.y),
    ]
    let f55 = event.getIntegerValueField(CGEventField(rawValue: 55)!)
    let f110 = event.getIntegerValueField(CGEventField(rawValue: 110)!)
    let f113 = event.getDoubleValueField(CGEventField(rawValue: 113)!)
    let f114 = event.getDoubleValueField(CGEventField(rawValue: 114)!)
    let f115 = event.getIntegerValueField(CGEventField(rawValue: 115)!)
    let f123 = event.getDoubleValueField(CGEventField(rawValue: 123)!)
    let f124 = event.getDoubleValueField(CGEventField(rawValue: 124)!)
    let f129 = event.getDoubleValueField(CGEventField(rawValue: 129)!)
    let f130 = event.getDoubleValueField(CGEventField(rawValue: 130)!)
    let f132 = event.getIntegerValueField(CGEventField(rawValue: 132)!)
    let f135 = event.getIntegerValueField(CGEventField(rawValue: 135)!)
    let f136 = event.getIntegerValueField(CGEventField(rawValue: 136)!)
    let f165 = event.getDoubleValueField(CGEventField(rawValue: 165)!)

    if type.rawValue == 29 || type.rawValue == 30 {
        obj["f55"] = f55
        obj["f110"] = f110
        obj["f113"] = f113
        obj["f114"] = f114
        obj["f115"] = f115
        obj["f123"] = f123
        obj["f124"] = f124
        obj["f129"] = f129
        obj["f130"] = f130
        obj["f132"] = f132
        obj["f135"] = f135
        obj["f136"] = f136
        obj["f165"] = f165
    } else if type == .keyDown || type == .keyUp || type == .flagsChanged {
        obj["key_code"] = event.getIntegerValueField(.keyboardEventKeycode)
    } else if type == .leftMouseDown || type == .leftMouseUp || type == .rightMouseDown || type == .rightMouseUp || type == .otherMouseDown || type == .otherMouseUp {
        obj["click_state"] = event.getIntegerValueField(.mouseEventClickState)
        obj["button_number"] = event.getIntegerValueField(.mouseEventButtonNumber)
    } else if type == .scrollWheel {
        obj["is_continuous"] = event.getIntegerValueField(.scrollWheelEventIsContinuous)
        obj["scroll_phase"] = event.getIntegerValueField(CGEventField(rawValue: 99)!)
        obj["momentum_phase"] = event.getIntegerValueField(CGEventField(rawValue: 123)!)
        obj["pt_dx"] = event.getIntegerValueField(.scrollWheelEventPointDeltaAxis2)
        obj["pt_dy"] = event.getIntegerValueField(.scrollWheelEventPointDeltaAxis1)
    }

    if let ns = NSEvent(cgEvent: event) {
        obj["ns_type"] = Int(ns.type.rawValue)
        switch ns.type {
        case .magnify:
            obj["ns_magnification"] = Double(ns.magnification)
            obj["ns_phase"] = Int(ns.phase.rawValue)
        case .rotate:
            obj["ns_rotation"] = Double(ns.rotation)
            obj["ns_phase"] = Int(ns.phase.rawValue)
        case .swipe:
            obj["ns_dx"] = Double(ns.deltaX)
            obj["ns_dy"] = Double(ns.deltaY)
            obj["ns_phase"] = Int(ns.phase.rawValue)
        case .scrollWheel:
            obj["ns_scroll_dx"] = Double(ns.scrollingDeltaX)
            obj["ns_scroll_dy"] = Double(ns.scrollingDeltaY)
            obj["ns_phase"] = Int(ns.phase.rawValue)
            obj["ns_momentum"] = Int(ns.momentumPhase.rawValue)
            obj["ns_precise"] = ns.hasPreciseScrollingDeltas
        case .keyDown, .keyUp:
            obj["ns_key_code"] = Int(ns.keyCode)
            obj["ns_chars"] = ns.charactersIgnoringModifiers ?? ""
        case .leftMouseDown, .rightMouseDown, .otherMouseDown:
            obj["ns_click_count"] = ns.clickCount
        default:
            break
        }
    }

    if let hid = hidInspector?.inspect(event) {
        obj["hid"] = hid
    }
    return obj
}

class TapMonitorState {
    let swallowMagic: Bool
    let forwardPid: pid_t?
    let hidInspector: HidInspector?
    init(swallowMagic: Bool, forwardPid: pid_t?, hidInspector: HidInspector?) {
        self.swallowMagic = swallowMagic
        self.forwardPid = forwardPid
        self.hidInspector = hidInspector
    }
}

func runTapMonitor(duration: Double, swallowMagic: Bool, forwardPid: pid_t?) {
    let state = TapMonitorState(
        swallowMagic: swallowMagic,
        forwardPid: forwardPid,
        hidInspector: HidInspector()
    )
    let statePtr = Unmanaged.passRetained(state).toOpaque()

    let cb: CGEventTapCallBack = { _, type, event, userInfo in
        guard let userInfo = userInfo else { return Unmanaged.passUnretained(event) }
        let st = Unmanaged<TapMonitorState>.fromOpaque(userInfo).takeUnretainedValue()
        let tag = event.getIntegerValueField(.eventSourceUserData)
        if tag == RIMLESS_MAGIC_TAG {
            emitJSON(decodeCGEvent(type, event, st.hidInspector))
            if let pid = st.forwardPid, let copy = event.copy() {
                copy.setIntegerValueField(.eventSourceUserData, value: 0)
                copy.postToPid(pid)
            }
            if st.swallowMagic {
                return nil
            }
        }
        return Unmanaged.passUnretained(event)
    }

    let types: [UInt32] = [1, 2, 3, 4, 10, 11, 12, 22, 25, 26, 29, 30]
    var mask: CGEventMask = 0
    for t in types { mask |= (1 << t) }

    guard let tap = CGEvent.tapCreate(
        tap: .cgSessionEventTap,
        place: .headInsertEventTap,
        options: .defaultTap,
        eventsOfInterest: mask,
        callback: cb,
        userInfo: statePtr
    ) else {
        fputs("ERROR: CGEventTapCreate failed (check Accessibility / Input Monitoring permissions)\n", stderr)
        exit(2)
    }

    let src = CFMachPortCreateRunLoopSource(nil, tap, 0)
    CFRunLoopAddSource(CFRunLoopGetCurrent(), src, .commonModes)
    CGEvent.tapEnable(tap: tap, enable: true)
    emitJSON(["kind": "ready", "pid": Int(getpid())])

    DispatchQueue.main.asyncAfter(deadline: .now() + duration) {
        CGEvent.tapEnable(tap: tap, enable: false)
        CFRunLoopStop(CFRunLoopGetCurrent())
    }
    CFRunLoopRun()
    Unmanaged<TapMonitorState>.fromOpaque(statePtr).release()
}

class ProbeApp: NSApplication {
    var reportAppEvents = false
    override func sendEvent(_ event: NSEvent) {
        if reportAppEvents && event.type != .appKitDefined && event.type != .systemDefined {
            var obj: [String: Any] = [
                "kind": "app_event",
                "ns_type": Int(event.type.rawValue),
            ]
            switch event.type {
            case .magnify:
                obj["mag"] = Double(event.magnification)
                obj["phase"] = Int(event.phase.rawValue)
            case .rotate:
                obj["rot"] = Double(event.rotation)
                obj["phase"] = Int(event.phase.rawValue)
            case .smartMagnify:
                obj["smart"] = true
            case .swipe:
                obj["dx"] = Double(event.deltaX)
                obj["dy"] = Double(event.deltaY)
                obj["phase"] = Int(event.phase.rawValue)
            case .scrollWheel:
                obj["dx"] = Double(event.scrollingDeltaX)
                obj["dy"] = Double(event.scrollingDeltaY)
                obj["phase"] = Int(event.phase.rawValue)
                obj["precise"] = event.hasPreciseScrollingDeltas
            case .keyDown, .keyUp:
                obj["key_code"] = Int(event.keyCode)
                obj["mods"] = Int(event.modifierFlags.intersection(.deviceIndependentFlagsMask).rawValue)
            case .leftMouseDown, .rightMouseDown:
                obj["click_count"] = event.clickCount
            default:
                break
            }
            emitJSON(obj)
        }
        super.sendEvent(event)
    }
}

class ProbeWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

class ProbeView: NSView {
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func beginGesture(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "beginGesture", "phase": Int(event.phase.rawValue)])
    }
    override func endGesture(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "endGesture", "phase": Int(event.phase.rawValue)])
    }
    override func magnify(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "magnify", "mag": Double(event.magnification), "phase": Int(event.phase.rawValue)])
    }
    override func rotate(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "rotate", "rot": Double(event.rotation), "phase": Int(event.phase.rawValue)])
    }
    override func smartMagnify(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "smartMagnify"])
    }
    override func swipe(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "swipe", "dx": Double(event.deltaX), "dy": Double(event.deltaY), "phase": Int(event.phase.rawValue)])
    }
    override func scrollWheel(with event: NSEvent) {
        emitJSON([
            "kind": "view_event",
            "method": "scrollWheel",
            "dx": Double(event.scrollingDeltaX),
            "dy": Double(event.scrollingDeltaY),
            "phase": Int(event.phase.rawValue),
            "precise": event.hasPreciseScrollingDeltas,
        ])
    }
    override func keyUp(with event: NSEvent) {
        if event.keyCode == 0x6a {
            emitJSON(["kind": "view_event", "method": "keyUp", "key_code": Int(event.keyCode)])
        }
    }
    override func keyDown(with event: NSEvent) {
        emitJSON([
            "kind": "view_event",
            "method": "keyDown",
            "key_code": Int(event.keyCode),
            "mods": Int(event.modifierFlags.intersection(.deviceIndependentFlagsMask).rawValue),
        ])
    }
    override func mouseDown(with event: NSEvent) {
        emitJSON(["kind": "view_event", "method": "mouseDown", "click_count": event.clickCount])
    }
}

class ProbeDelegate: NSObject, NSApplicationDelegate {
    let mode: String
    let timeout: Double
    var win: ProbeWindow?
    var view: ProbeView?

    init(mode: String, timeout: Double) {
        self.mode = mode
        self.timeout = timeout
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let primaryH = Double(CGDisplayBounds(CGMainDisplayID()).height)
        let rect = NSRect(x: 240, y: 240, width: 320, height: 240)
        let w = ProbeWindow(contentRect: rect, styleMask: [.titled], backing: .buffered, defer: false)
        w.title = "RimlessAutomatedProbe"
        w.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        if mode == "live" {
            w.level = .floating
        }
        let v = ProbeView(frame: NSRect(x: 0, y: 0, width: 320, height: 240))
        w.contentView = v
        w.makeKeyAndOrderFront(nil)
        w.makeFirstResponder(v)
        if mode == "live" {
            w.orderFrontRegardless()
            NSApp.activate(ignoringOtherApps: true)
        }
        win = w
        view = v

        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
            let f = w.frame
            let qx = Double(f.midX)
            let qy = primaryH - Double(f.midY)
            emitJSON([
                "kind": "ready",
                "pid": Int(getpid()),
                "qx": qx,
                "qy": qy,
                "win_num": w.windowNumber,
                "is_key": w.isKeyWindow,
            ])
        }

        DispatchQueue.main.asyncAfter(deadline: .now() + timeout) {
            NSApp.terminate(nil)
        }
    }
}

func runAppKitWindow(mode: String, timeout: Double) {
    let app = ProbeApp.shared as! ProbeApp
    app.reportAppEvents = (mode == "pid")
    app.setActivationPolicy(mode == "live" ? .regular : .accessory)
    let del = ProbeDelegate(mode: mode, timeout: timeout)
    app.delegate = del
    app.run()
}

let args = Array(CommandLine.arguments.dropFirst())
guard let cmd = args.first else {
    fputs("Usage: macos_appkit_probe <inspect-env|tap-monitor|appkit-window|window-snapshot>\n", stderr)
    exit(1)
}

func argValue(_ flag: String, default def: String) -> String {
    if let idx = args.firstIndex(of: flag), idx + 1 < args.count {
        return args[idx + 1]
    }
    return def
}

switch cmd {
case "inspect-env":
    runInspectEnv()
case "window-snapshot":
    var snap = collectWindowSnapshot()
    snap["kind"] = "window_snapshot"
    emitJSON(snap)
case "tap-monitor":
    let duration = Double(argValue("--duration", default: "5.0")) ?? 5.0
    let swallow = args.contains("--swallow-magic")
    let forwardStr = argValue("--forward-pid", default: "")
    let forwardPid = pid_t(forwardStr)
    runTapMonitor(duration: duration, swallowMagic: swallow, forwardPid: forwardPid)
case "appkit-window":
    let mode = argValue("--mode", default: "pid")
    let timeout = Double(argValue("--timeout", default: "4.0")) ?? 4.0
    runAppKitWindow(mode: mode, timeout: timeout)
default:
    fputs("Unknown subcommand: \(cmd)\n", stderr)
    exit(1)
}

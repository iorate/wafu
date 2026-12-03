// Presses one key with modifier keys held down, in the application in front.
// Usage: swift chord.swift PID KEYCODE MODIFIER...
//   PID:      the process that must be in front
//   MODIFIER: shift or control
import AppKit

func die(_ message: String) -> Never {
    FileHandle.standardError.write(Data("chord.swift: \(message)\n".utf8))
    exit(1)
}

let modifierKeys: [String: (code: CGKeyCode, flag: CGEventFlags)] = [
    "shift": (56, .maskShift),
    "control": (59, .maskControl),
]

let arguments = CommandLine.arguments.dropFirst()
guard arguments.count >= 3,
    let pid = Int32(arguments[arguments.startIndex]),
    let key = CGKeyCode(arguments[arguments.startIndex + 1])
else {
    die("usage: swift chord.swift PID KEYCODE MODIFIER...")
}
let modifiers = arguments.dropFirst(2).map { name in
    guard let modifier = modifierKeys[name] else {
        die("unknown modifier '\(name)'")
    }
    return modifier
}

guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else {
    die("the wafu window is not in front")
}
if !CGPreflightPostEventAccess() {
    FileHandle.standardError.write(
        Data("chord.swift: no permission to send keys seems to be granted (Accessibility)\n".utf8))
}

let source = CGEventSource(stateID: .combinedSessionState)

func post(_ code: CGKeyCode, down: Bool, flags: CGEventFlags, type: CGEventType? = nil) {
    guard let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down) else {
        die("could not create a key event")
    }
    if let type {
        event.type = type
    }
    event.flags = flags
    event.post(tap: .cghidEventTap)
    usleep(50_000)
}

// wafu learns that a modifier is held only from the press of the modifier key
// itself, which has to arrive as a flags-changed event carrying the key code.
// A flag on the letter key alone is not enough: Shift+I then arrives as I.
// The letter key carries the flags too, because an event without them makes
// wafu take the modifiers as released.
var held: CGEventFlags = []
for modifier in modifiers {
    held.insert(modifier.flag)
    post(modifier.code, down: true, flags: held, type: .flagsChanged)
}
post(key, down: true, flags: held)
post(key, down: false, flags: held)
for modifier in modifiers.reversed() {
    held.remove(modifier.flag)
    post(modifier.code, down: false, flags: held, type: .flagsChanged)
}

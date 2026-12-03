// Prints the id of the window of a process, once it has one.
// Usage: swift window-id.swift PID
// Fails if the process ends without showing a window.
import CoreGraphics
import Foundation

guard CommandLine.arguments.count == 2, let pid = Int32(CommandLine.arguments[1]) else {
    FileHandle.standardError.write(Data("usage: swift window-id.swift PID\n".utf8))
    exit(2)
}

while kill(pid, 0) == 0 {
    let windows =
        CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
        as? [[String: Any]] ?? []
    for window in windows {
        // Layer 0 holds the ordinary windows; the menu bar and the like sit
        // on other layers.
        if window[kCGWindowOwnerPID as String] as? Int == Int(pid),
            window[kCGWindowLayer as String] as? Int == 0,
            let id = window[kCGWindowNumber as String] as? Int
        {
            print(id)
            exit(0)
        }
    }
    usleep(200_000)
}
exit(1)

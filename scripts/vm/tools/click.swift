// click <x> <y> [click]: moves the pointer to x,y (top-left origin) and optionally clicks there.
// Built and run inside the VM guest only.
import CoreGraphics
import Foundation

let p = CGPoint(x: Double(CommandLine.arguments[1])!, y: Double(CommandLine.arguments[2])!)
let source = CGEventSource(stateID: .hidSystemState)
func post(_ t: CGEventType) {
    guard let event = CGEvent(mouseEventSource: source, mouseType: t, mouseCursorPosition: p, mouseButton: .left)
    else { return }
    event.setIntegerValueField(.mouseEventClickState, value: 1)
    event.post(tap: .cghidEventTap)
}
for _ in 0..<4 { post(.mouseMoved); usleep(150_000) }
if CommandLine.arguments.count > 3 { post(.leftMouseDown); usleep(80_000); post(.leftMouseUp) }
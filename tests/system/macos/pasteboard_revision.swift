// Run with swift tests/system/macos/pasteboard_revision.swift.
// Demonstrate the polling race without touching the general pasteboard.
import AppKit

let board = NSPasteboard.withUniqueName()
defer { board.releaseGlobally() }

for attempt in 1...3 {
    let before = board.changeCount
    board.clearContents()
    let observed = board.changeCount
    precondition(observed != before && board.string(forType: .string) == nil)

    // A 100 ms clipboard poll can run here before the writer publishes text.
    Thread.sleep(forTimeInterval: 0.18)
    let text = "Rimless revision probe \(attempt)"
    precondition(board.setString(text, forType: .string))
    precondition(board.string(forType: .string) == text)
    print("empty revision \(observed), populated revision \(board.changeCount)")
}

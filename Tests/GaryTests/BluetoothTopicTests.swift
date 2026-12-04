import Foundation
@testable import gary
import IOBluetooth
import Testing

@MainActor
struct BluetoothTopicTests {
    @Test func `a connect notification delivered off the main thread publishes the connect`() async throws {
        let (causes, arrive) = AsyncStream.makeStream(of: String.self)
        let topic = BluetoothTopic { _, trace in arrive.yield(trace.cause) }
        let device = try #require(IOBluetoothDevice(addressString: "aa-bb-cc-dd-ee-ff"))
        nonisolated(unsafe) let deliver = (topic, device)
        DispatchQueue(label: "test.iobluetooth.coordinator").async {
            _ = deliver.0.perform(NSSelectorFromString("connected:device:"), with: IOBluetoothUserNotification(), with: deliver.1)
        }
        var arrivals = causes.makeAsyncIterator()
        var seen: [String] = []
        while let cause = await arrivals.next() {
            seen.append(cause)
            guard cause != "bluetooth-connect" else { break }
        }
        #expect(seen.last == "bluetooth-connect")
    }
}

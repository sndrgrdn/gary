import Foundation
@testable import GaryCore
import Testing

struct ThemeBarTests {
    private static func bundled() throws -> JSON {
        try JSON.parse(Data(contentsOf: URL(fileURLWithPath: #filePath)
                .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                .appendingPathComponent("Resources/theme.json")))
    }

    private func theme(_ override: String? = nil) throws -> Theme {
        try Theme.parse(
            Self.bundled(),
            palette: Palette(nil, system: .dark),
            override: override.map { try JSON.parse($0) },
        )
    }

    @Test func `the bar gaps its widgets by the section spacing and insets by the edge spacing unless it sets its own`() throws {
        let spaced = try theme(#"{"spacing": {"section": 12, "edge": 16}}"#)
        #expect(spaced.bar.gap == 12)
        #expect(spaced.bar.edge == 16)
        let own = try theme(#"{"spacing": {"section": 12, "edge": 16}, "bar": {"gap": 0, "edge": 8}}"#)
        #expect(own.bar.gap == 0)
        #expect(own.bar.edge == 8)
        #expect(throws: ThemeError(path: "bar.gap", reason: "must be a non-negative number")) { try theme(#"{"bar": {"gap": -1}}"#) }
    }

    @Test func `the bar is solid unless the theme sets a background alpha between 0 and 1`() throws {
        #expect(try theme().bar.backgroundAlpha == 1)
        #expect(try theme(#"{"bar": {"background-alpha": 0.4}}"#).bar.backgroundAlpha == 0.4)
        #expect(try theme(#"{"bar": {"background-alpha": 0}}"#).bar.backgroundAlpha == 0)
        #expect(try theme(#"{"bar": {"background-alpha": 1}}"#).bar.backgroundAlpha == 1)
        #expect(throws: ThemeError(path: "bar.background-alpha", reason: "must be between 0 and 1")) {
            try theme(#"{"bar": {"background-alpha": 1.5}}"#)
        }
    }
}

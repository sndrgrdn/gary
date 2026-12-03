import AppKit
import GaryCore

final class BarWindow {
    var display: DisplayInfo
    let panel: NSPanel
    let content = NSView()
    private let left = NSStackView()
    private let centerBegin = NSStackView()
    private let center = NSStackView()
    private let centerEnd = NSStackView()
    private let right = NSStackView()
    private let glass = NSVisualEffectView()
    private let tint = NSView()
    private var constraints: [NSLayoutConstraint] = []
    private var theme: Theme?
    private var centerVisibility: [Bool] = []
    private var moveObserver: NSObjectProtocol?

    init(display: DisplayInfo, level: Int) {
        self.display = display
        panel = makeSurfacePanel(level: level)
        content.wantsLayer = true
        panel.contentView = content
        glass.material = .underWindowBackground
        glass.blendingMode = .behindWindow
        glass.state = .active
        glass.isHidden = true
        tint.wantsLayer = true
        tint.isHidden = true
        for view in [glass, tint] {
            view.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(view)
        }
        NSLayoutConstraint.activate([glass, tint].flatMap { view in
            [
                view.leadingAnchor.constraint(equalTo: content.leadingAnchor),
                view.trailingAnchor.constraint(equalTo: content.trailingAnchor),
                view.topAnchor.constraint(equalTo: content.topAnchor),
                view.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            ]
        })
        // macOS moves windows off a display that goes away, even when the bar's own display keeps its frame.
        moveObserver = NotificationCenter.default.addObserver(forName: NSWindow.didMoveNotification, object: panel, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.pin() }
        }
        for stack in sections {
            stack.orientation = .horizontal
            stack.alignment = .centerY
            stack.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(stack)
        }
    }

    private var sections: [NSStackView] {
        [left, centerBegin, center, centerEnd, right]
    }

    private var centerSections: [NSStackView] {
        [centerBegin, center, centerEnd]
    }

    private func stack(_ section: BarSection) -> NSStackView {
        switch section {
        case .left: left
        case .centerBegin: centerBegin
        case .center: center
        case .centerEnd: centerEnd
        case .right: right
        }
    }

    private func shows(_ stack: NSStackView) -> Bool {
        stack.arrangedSubviews.contains { !$0.isHidden }
    }

    func layout(theme: Theme, background: BarBackground = .opaque) {
        self.theme = theme
        panel.setFrame(target, display: false)
        apply(background: background, theme: theme)
        for stack in sections {
            stack.spacing = theme.bar.gap
        }
        updateConstraints(theme)
        panel.orderFrontRegardless()
    }

    private var target: NSRect {
        NSRect(x: display.frame.minX, y: display.frame.maxY - display.band, width: display.frame.width, height: display.band)
    }

    private func pin() {
        guard panel.frame != target else { return }
        log("bar on \(display.id.prefix(8)) moved to \(panel.frame), so it returns to \(target)")
        panel.setFrame(target, display: true)
    }

    func apply(background: BarBackground, theme: Theme) {
        var barColor = theme.bar.background
        barColor.alpha = theme.bar.backgroundAlpha
        content.layer?.backgroundColor = background == .opaque ? NSColor(barColor).cgColor : NSColor.clear.cgColor
        let glassy = background == .glassy
        glass.isHidden = !glassy
        tint.isHidden = !glassy
        guard glassy else { return }
        glass.appearance = panel.appearance
        var tintColor = barColor
        tintColor.alpha = min(barColor.alpha, 0.35)
        tint.layer?.backgroundColor = NSColor(tintColor).cgColor
    }

    private func updateConstraints(_ theme: Theme) {
        centerVisibility = centerSections.map(shows)
        let edge = theme.bar.edge
        let gap = theme.spacing.section
        let hug = theme.bar.gap

        NSLayoutConstraint.deactivate(constraints)
        constraints = sections.map { $0.centerYAnchor.constraint(equalTo: content.centerYAnchor) } + [
            left.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: edge),
            right.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -edge),
            centerEnd.leadingAnchor.constraint(equalTo: center.trailingAnchor, constant: gap),
            left.trailingAnchor.constraint(lessThanOrEqualTo: centerBegin.leadingAnchor, constant: -gap),
            right.leadingAnchor.constraint(greaterThanOrEqualTo: centerEnd.trailingAnchor, constant: gap),
        ]
        if let notch = display.notch {
            let afterNotch = [center, centerEnd].first(where: shows) ?? center
            constraints += [
                afterNotch.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: notch.upperBound + hug),
                centerBegin.trailingAnchor.constraint(equalTo: content.leadingAnchor, constant: notch.lowerBound - hug),
            ]
        } else {
            constraints += [
                center.centerXAnchor.constraint(equalTo: content.centerXAnchor),
                centerBegin.trailingAnchor.constraint(equalTo: center.leadingAnchor, constant: -gap),
            ]
        }
        NSLayoutConstraint.activate(constraints)
    }

    func setSection(_ section: BarSection, _ views: [NSView]) {
        let resistance: NSLayoutConstraint.Priority = switch section {
        case .left, .right: .windowSizeStayPut - 1
        case .centerBegin: .defaultLow
        case .center, .centerEnd: .windowSizeStayPut - 2
        }
        for view in views {
            view.setContentCompressionResistancePriority(resistance, for: .horizontal)
        }
        stack(section).arrange(views)
        guard let theme, centerVisibility != centerSections.map(shows) else { return }
        updateConstraints(theme)
    }

    func close() {
        if let moveObserver {
            NotificationCenter.default.removeObserver(moveObserver)
        }
        panel.close()
    }
}

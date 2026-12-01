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
    private let notchLeft = NSStackView()
    private let glass = NSVisualEffectView()
    private let tint = NSView()
    private var constraints: [NSLayoutConstraint] = []
    private var theme: Theme?
    private var centerVisibility: [Bool] = []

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
        for stack in sections {
            stack.orientation = .horizontal
            stack.alignment = .centerY
            stack.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(stack)
        }
    }

    private var sections: [NSStackView] {
        [left, centerBegin, center, centerEnd, right, notchLeft]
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
        case .notchLeft: notchLeft
        }
    }

    private func shows(_ stack: NSStackView) -> Bool {
        stack.arrangedSubviews.contains { !$0.isHidden }
    }

    func layout(theme: Theme, background: BarBackground = .opaque) {
        self.theme = theme
        let frame = display.frame
        let height = display.band
        panel.setFrame(NSRect(x: frame.minX, y: frame.maxY - height, width: frame.width, height: height), display: false)
        apply(background: background, theme: theme)
        for stack in sections {
            stack.spacing = theme.bar.gap
        }
        updateConstraints(theme)
        panel.orderFrontRegardless()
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
        let firstCenter = centerSections.first(where: shows) ?? center

        NSLayoutConstraint.deactivate(constraints)
        constraints = sections.map { $0.centerYAnchor.constraint(equalTo: content.centerYAnchor) } + [
            left.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: edge),
            right.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -edge),
            centerBegin.trailingAnchor.constraint(equalTo: center.leadingAnchor, constant: -gap),
            centerEnd.leadingAnchor.constraint(equalTo: center.trailingAnchor, constant: gap),
        ]
        if let notch = display.notch {
            constraints += [
                firstCenter.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: notch.upperBound + hug),
                notchLeft.trailingAnchor.constraint(equalTo: content.leadingAnchor, constant: notch.lowerBound - hug),
                left.trailingAnchor.constraint(lessThanOrEqualTo: notchLeft.leadingAnchor, constant: -edge),
                right.leadingAnchor.constraint(greaterThanOrEqualTo: centerEnd.trailingAnchor, constant: gap),
            ]
        } else {
            constraints += [
                center.centerXAnchor.constraint(equalTo: content.centerXAnchor),
                notchLeft.trailingAnchor.constraint(equalTo: firstCenter.leadingAnchor, constant: -hug),
                left.trailingAnchor.constraint(lessThanOrEqualTo: notchLeft.leadingAnchor, constant: -gap),
                right.leadingAnchor.constraint(greaterThanOrEqualTo: centerEnd.trailingAnchor, constant: gap),
            ]
        }
        NSLayoutConstraint.activate(constraints)
    }

    func setSection(_ section: BarSection, _ views: [NSView]) {
        let resistance: NSLayoutConstraint.Priority = switch section {
        case .left, .right: .windowSizeStayPut - 1
        case .centerBegin, .center, .centerEnd: .windowSizeStayPut - 2
        case .notchLeft: .defaultLow
        }
        for view in views {
            view.setContentCompressionResistancePriority(resistance, for: .horizontal)
        }
        stack(section).arrange(views)
        guard let theme, centerVisibility != centerSections.map(shows) else { return }
        updateConstraints(theme)
    }

    func close() {
        panel.close()
    }
}

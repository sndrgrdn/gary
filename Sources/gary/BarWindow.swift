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
    private let mistPanel: NSPanel
    private let mist = CAGradientLayer()
    private var constraints: [NSLayoutConstraint] = []
    private var theme: Theme?
    private var centerVisibility: [Bool] = []
    private var background: BarBackground = .opaque
    private var aside = false
    private var wallpaperObserver: NSObjectProtocol?

    init(display: DisplayInfo, level: Int) {
        self.display = display
        panel = makeSurfacePanel(level: level)
        content.wantsLayer = true
        panel.contentView = content
        mistPanel = makeSurfacePanel(level: Int(CGWindowLevelForKey(.desktopWindow)) + 1)
        mistPanel.ignoresMouseEvents = true
        let mistView = NSView()
        mistView.wantsLayer = true
        mistView.layer = mist
        mistPanel.contentView = mistView
        mist.startPoint = CGPoint(x: 0.5, y: 1)
        mist.endPoint = CGPoint(x: 0.5, y: 0)
        mist.locations = [0, 0.14, 0.28, 0.42, 0.58, 0.72, 0.86, 1].map(NSNumber.init(value:))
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
        wallpaperObserver = NotificationCenter.default.addObserver(
            forName: .garyWallpaperChanged, object: nil, queue: .main,
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshMist() }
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
        let depth = display.band * 1.5
        mistPanel.setFrame(NSRect(x: frame.minX, y: frame.maxY - depth, width: frame.width, height: depth), display: false)
        apply(background: background, theme: theme)
        for stack in sections {
            stack.spacing = theme.bar.gap
        }
        updateConstraints(theme)
        panel.orderFrontRegardless()
    }

    func apply(background: BarBackground, theme: Theme) {
        self.background = background
        var barColor = theme.bar.background
        barColor.alpha = theme.bar.backgroundAlpha
        content.layer?.backgroundColor = background == .opaque ? NSColor(barColor).cgColor : NSColor.clear.cgColor
        let glassy = background == .glassy
        glass.isHidden = !glassy
        tint.isHidden = !glassy
        if glassy {
            glass.appearance = panel.appearance
            var tintColor = barColor
            tintColor.alpha = min(barColor.alpha, 0.35)
            tint.layer?.backgroundColor = NSColor(tintColor).cgColor
        }
        refreshMist(theme: theme)
    }

    func setAside(_ aside: Bool) {
        self.aside = aside
        if aside {
            mistPanel.orderOut(nil)
        } else {
            refreshMist()
        }
    }

    private func refreshMist(theme: Theme? = nil) {
        guard !aside, background == BarBackground.clear, let theme = theme ?? self.theme,
              let screen = NSScreen.screens.first(where: { $0.uuid == display.id }),
              let url = NSWorkspace.shared.desktopImageURL(for: screen),
              let image = NSImage(contentsOf: url),
              let pixels = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else {
            mistPanel.orderOut(nil)
            return
        }
        let strip = BarMist.stripLuminance(of: pixels, topFraction: display.band / display.frame.height)
        let foreground = theme.colors["foreground"] ?? theme.bar.background
        guard BarMist.needsMist(strip: strip, foreground: foreground) else {
            mistPanel.orderOut(nil)
            return
        }
        let color = NSColor(theme.bar.background)
        let alphas: [CGFloat] = [0.62, 0.61, 0.54, 0.40, 0.24, 0.10, 0.02, 0]
        mist.colors = alphas.map { color.withAlphaComponent($0).cgColor }
        mistPanel.orderFrontRegardless()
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
        if let wallpaperObserver {
            NotificationCenter.default.removeObserver(wallpaperObserver)
        }
        mistPanel.close()
        panel.close()
    }
}

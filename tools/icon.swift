// Renders assets/icon/AppIcon.icns from assets/icon/neovim-mark.svg (docs/spec.md 「アイコン (R1.7)」).
// Run from the repository root: swift tools/icon.swift
import AppKit

let icon = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
    .appendingPathComponent("assets/icon")
guard let mark = NSImage(contentsOf: icon.appendingPathComponent("neovim-mark.svg")) else {
    FileHandle.standardError.write(Data("icon: cannot read assets/icon/neovim-mark.svg\n".utf8))
    exit(1)
}

/// The 1024-point design as a PNG of `pixels` pixels square.
func render(_ pixels: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
        bytesPerRow: 0, bitsPerPixel: 0)!
    // Drawing happens in points, and the context scales 1024 points to `pixels`.
    rep.size = NSSize(width: 1024, height: 1024)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    // Shadows ignore the context's scale, so they are given in pixels.
    let scale = CGFloat(pixels) / 1024
    let shadow = NSShadow()
    shadow.shadowOffset = NSSize(width: 0, height: -10 * scale)
    shadow.shadowBlurRadius = 20 * scale
    shadow.shadowColor = NSColor(white: 0, alpha: 0.3)
    shadow.set()
    NSColor.white.setFill()
    let body = NSRect(x: 100, y: 100, width: 824, height: 824)
    NSBezierPath(roundedRect: body, xRadius: 185.4, yRadius: 185.4).fill()
    NSShadow().set()
    let height: CGFloat = 600
    let width = height * mark.size.width / mark.size.height
    mark.draw(in: NSRect(x: (1024 - width) / 2, y: (1024 - height) / 2, width: width, height: height))
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

/// Writes AppIcon.icns through a temporary iconset and returns iconutil's exit status.
/// `exit` skips `defer`, so the iconset is removed in here, before the caller exits.
func writeIcns() throws -> Int32 {
    let iconset = FileManager.default.temporaryDirectory
        .appendingPathComponent("neovim-gui-\(ProcessInfo.processInfo.processIdentifier).iconset")
    try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: iconset) }
    for size in [16, 32, 128, 256, 512] {
        try render(size).write(to: iconset.appendingPathComponent("icon_\(size)x\(size).png"))
        try render(size * 2).write(to: iconset.appendingPathComponent("icon_\(size)x\(size)@2x.png"))
    }
    let iconutil = Process()
    iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
    iconutil.arguments = ["-c", "icns", iconset.path, "-o", icon.appendingPathComponent("AppIcon.icns").path]
    try iconutil.run()
    iconutil.waitUntilExit()
    return iconutil.terminationStatus
}

exit(try writeIcns())

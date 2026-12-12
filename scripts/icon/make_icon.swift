// Draws the CamHub app icon: a warm sunset tile with an action camera whose lens is a hub of
// orbiting dots (camera + coach + agents), and a small red record light. Writes iconset PNGs.
import AppKit

let sizes: [(String, Int)] = [
    ("icon_16x16", 16), ("icon_16x16@2x", 32), ("icon_32x32", 32), ("icon_32x32@2x", 64),
    ("icon_128x128", 128), ("icon_128x128@2x", 256), ("icon_256x256", 256), ("icon_256x256@2x", 512),
    ("icon_512x512", 512), ("icon_512x512@2x", 1024),
]
let outDir = CommandLine.arguments[1]
try? FileManager.default.createDirectory(atPath: outDir, withIntermediateDirectories: true)

func color(_ hex: UInt32, _ a: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat((hex >> 16) & 0xff) / 255, green: CGFloat((hex >> 8) & 0xff) / 255,
            blue: CGFloat(hex & 0xff) / 255, alpha: a)
}

func circle(_ c: NSPoint, _ r: CGFloat) -> NSBezierPath {
    NSBezierPath(ovalIn: NSRect(x: c.x - r, y: c.y - r, width: 2 * r, height: 2 * r))
}

func draw(_ px: Int) -> Data {
    let s = CGFloat(px)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current?.imageInterpolation = .high

    // Tile: macOS-style rounded square with a sunset gradient.
    let inset = s * 0.085
    let tile = NSRect(x: inset, y: inset, width: s - 2 * inset, height: s - 2 * inset)
    let tilePath = NSBezierPath(roundedRect: tile, xRadius: s * 0.19, yRadius: s * 0.19)
    NSGraphicsContext.saveGraphicsState()
    let shadow = NSShadow(); shadow.shadowColor = color(0x000000, 0.35)
    shadow.shadowBlurRadius = s * 0.03; shadow.shadowOffset = NSSize(width: 0, height: -s * 0.012)
    shadow.set()
    NSGradient(colors: [color(0xFF8A3D), color(0xF2445E), color(0x6B2FD6)])!.draw(in: tilePath, angle: -60)
    NSGraphicsContext.restoreGraphicsState()

    // Soft horizon glow.
    NSGraphicsContext.saveGraphicsState()
    tilePath.addClip()
    NSGradient(colors: [color(0xFFFFFF, 0.22), color(0xFFFFFF, 0)])!
        .draw(in: circle(NSPoint(x: s * 0.5, y: s * 0.86), s * 0.42), relativeCenterPosition: .zero)
    NSGraphicsContext.restoreGraphicsState()

    // Camera body: dark rounded block, slightly tilted feel via offset lens.
    let body = NSRect(x: s * 0.215, y: s * 0.27, width: s * 0.57, height: s * 0.43)
    NSGraphicsContext.saveGraphicsState()
    let bs = NSShadow(); bs.shadowColor = color(0x1A0B2E, 0.55); bs.shadowBlurRadius = s * 0.035
    bs.shadowOffset = NSSize(width: 0, height: -s * 0.015); bs.set()
    color(0x17151F).setFill()
    NSBezierPath(roundedRect: body, xRadius: s * 0.075, yRadius: s * 0.075).fill()
    NSGraphicsContext.restoreGraphicsState()
    // Top button.
    color(0x2B2838).setFill()
    NSBezierPath(roundedRect: NSRect(x: s * 0.29, y: s * 0.69, width: s * 0.12, height: s * 0.035),
                 xRadius: s * 0.015, yRadius: s * 0.015).fill()
    // Small front screen.
    color(0x2E3A57).setFill()
    NSBezierPath(roundedRect: NSRect(x: s * 0.255, y: s * 0.545, width: s * 0.13, height: s * 0.11),
                 xRadius: s * 0.02, yRadius: s * 0.02).fill()

    // Lens with a hub of orbiting dots.
    let c = NSPoint(x: s * 0.575, y: s * 0.485)
    color(0x2B2838).setFill(); circle(c, s * 0.165).fill()
    color(0xE9E6F2).setFill(); circle(c, s * 0.135).fill()
    color(0x0E0D14).setFill(); circle(c, s * 0.112).fill()
    NSGradient(colors: [color(0x3FD0FF), color(0x5A4BFF)])!.draw(in: circle(c, s * 0.072), angle: 60)
    color(0xFFFFFF, 0.85).setFill(); circle(NSPoint(x: c.x - s * 0.028, y: c.y + s * 0.03), s * 0.018).fill()
    if px >= 64 {
        // Orbit ring and three nodes: camera, coach, agents.
        let ring = circle(c, s * 0.092); ring.lineWidth = max(1, s * 0.006)
        color(0xFFFFFF, 0.35).setStroke(); ring.stroke()
        for (i, col) in [color(0xFFD166), color(0x7CFFB2), color(0xFF7AC6)].enumerated() {
            let a = CGFloat(i) * 2 * .pi / 3 + .pi / 6
            circle(NSPoint(x: c.x + cos(a) * s * 0.092, y: c.y + sin(a) * s * 0.092), s * 0.014).fill(with: col)
        }
    }
    // Record light.
    color(0xFF3B30).setFill(); circle(NSPoint(x: s * 0.73, y: s * 0.655), s * 0.022).fill()
    color(0xFFFFFF, 0.6).setFill(); circle(NSPoint(x: s * 0.724, y: s * 0.661), s * 0.007).fill()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

extension NSBezierPath {
    func fill(with c: NSColor) { c.setFill(); fill() }
}

for (name, px) in sizes {
    try! draw(px).write(to: URL(fileURLWithPath: "\(outDir)/\(name).png"))
}
print("wrote \(sizes.count) PNGs to \(outDir)")

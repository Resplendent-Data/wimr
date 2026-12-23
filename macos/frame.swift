// The offscreen preview contains only the content view. Add macOS chrome at 2x.
import AppKit

for path in CommandLine.arguments.dropFirst() {
    let url = URL(fileURLWithPath: path)
    let image = try NSBitmapImageRep(data: Data(contentsOf: url))!
    let bounds = NSRect(x: 0, y: 0, width: image.pixelsWide, height: image.pixelsHigh)
    let frame = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: image.pixelsWide,
        pixelsHigh: image.pixelsHigh, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: frame)
    NSBezierPath(roundedRect: bounds, xRadius: 32, yRadius: 32).addClip()
    image.draw(in: bounds)
    for (i, rgb) in [0xff5f57, 0xfebc2e, 0x28c840].enumerated() {
        NSColor(srgbRed: CGFloat(rgb >> 16) / 255, green: CGFloat(rgb >> 8 & 255) / 255,
                blue: CGFloat(rgb & 255) / 255, alpha: 1).setFill()
        let rect = NSRect(x: CGFloat(40 + 40 * i), y: bounds.height - 72, width: 28, height: 28)
        NSBezierPath(ovalIn: rect).fill()
    }
    NSGraphicsContext.restoreGraphicsState()
    let output = URL(fileURLWithPath: "docs/screenshots").appendingPathComponent(url.lastPathComponent)
    try frame.representation(using: .png, properties: [:])!.write(to: output)
}

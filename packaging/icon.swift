// Draws the app and menu bar icons: `swift packaging/icon.swift <output folder>`.
// Two lanes, one per side of a conversation, taking turns.
import AppKit

// Each lane's stretches of talk, as fractions of its length.
let me: [(Double, Double)] = [(0.0, 0.42), (0.72, 0.88)]
let others: [(Double, Double)] = [(0.12, 0.28), (0.52, 1.0)]

func color(_ hex: Int) -> CGColor {
    CGColor(
        srgbRed: Double(hex >> 16 & 255) / 255, green: Double(hex >> 8 & 255) / 255,
        blue: Double(hex & 255) / 255, alpha: 1)
}

func lanes(_ context: CGContext, in box: CGRect, _ top: CGColor, _ bottom: CGColor) {
    let height = box.height * 0.36
    for (parts, y, fill) in [(me, box.maxY - height, top), (others, box.minY, bottom)] {
        context.setFillColor(fill)
        for (from, to) in parts {
            let bar = CGRect(
                x: box.minX + box.width * from, y: y, width: box.width * (to - from), height: height)
            let radius = min(bar.width, bar.height) / 2
            context.addPath(CGPath(roundedRect: bar, cornerWidth: radius, cornerHeight: radius, transform: nil))
            context.fillPath()
        }
    }
}

func save(_ name: String, _ size: Int, _ draw: (CGContext, Double) -> Void) throws {
    let context = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
        space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    draw(context, Double(size))
    let image = NSBitmapImageRep(cgImage: context.makeImage()!)
    let folder = URL(fileURLWithPath: CommandLine.arguments[1])
    try image.representation(using: .png, properties: [:])!.write(to: folder.appendingPathComponent(name))
}

func appIcon(_ context: CGContext, _ size: Double) {
    let plate = CGRect(x: 0, y: 0, width: size, height: size).insetBy(dx: size * 0.1, dy: size * 0.1)
    let radius = plate.width * 0.225
    context.addPath(CGPath(roundedRect: plate, cornerWidth: radius, cornerHeight: radius, transform: nil))
    context.setFillColor(color(0x1B2224))
    context.fillPath()
    let box = CGRect(
        x: plate.minX + plate.width * 0.18, y: plate.midY - plate.height * 0.17,
        width: plate.width * 0.64, height: plate.height * 0.34)
    lanes(context, in: box, color(0x6FBF9F), color(0xDDA45C))
}

for size in [16, 32, 128, 256, 512] {
    try save("icon_\(size)x\(size).png", size, appIcon)
    try save("icon_\(size)x\(size)@2x.png", size * 2, appIcon)
}
// macOS colours this one itself, so only its shape counts.
try save("tray.png", 44) { context, size in
    let black = CGColor(gray: 0, alpha: 1)
    let box = CGRect(x: size * 0.09, y: size * 0.27, width: size * 0.82, height: size * 0.46)
    lanes(context, in: box, black, black)
}

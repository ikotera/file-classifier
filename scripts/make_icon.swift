// アプリのアイコン（1024×1024 の PNG）を描く。scripts/bundle.sh が icns に変換する。
// 使い方: swift scripts/make_icon.swift <出力.png>
import AppKit

let out = CommandLine.arguments[1]
let size = 1024.0
let image = NSImage(size: NSSize(width: size, height: size))
image.lockFocus()

// macOS のアイコンの格子に合わせ、周りに余白を取った角丸の四角
let inset = 100.0
let rect = NSRect(x: inset, y: inset, width: size - inset * 2, height: size - inset * 2)
let shape = NSBezierPath(roundedRect: rect, xRadius: 185, yRadius: 185)
NSGraphicsContext.current?.saveGraphicsState()
let shadow = NSShadow()
shadow.shadowColor = NSColor.black.withAlphaComponent(0.3)
shadow.shadowBlurRadius = 24
shadow.shadowOffset = NSSize(width: 0, height: -10)
shadow.set()
NSGradient(colors: [
    NSColor(calibratedRed: 0.20, green: 0.56, blue: 1.00, alpha: 1),
    NSColor(calibratedRed: 0.04, green: 0.30, blue: 0.84, alpha: 1),
])!.draw(in: shape, angle: -90)
NSGraphicsContext.current?.restoreGraphicsState()

func symbol(_ name: String, points: CGFloat, color: NSColor) -> NSImage {
    let config = NSImage.SymbolConfiguration(pointSize: points, weight: .semibold)
        .applying(NSImage.SymbolConfiguration(paletteColors: [color]))
    return NSImage(systemSymbolName: name, accessibilityDescription: nil)!
        .withSymbolConfiguration(config)!
}

// フォルダと、右下に重ねたタグ
let folder = symbol("folder.fill", points: 430, color: .white)
folder.draw(in: NSRect(
    x: (size - folder.size.width) / 2, y: (size - folder.size.height) / 2 + 40,
    width: folder.size.width, height: folder.size.height))
let tag = symbol("tag.fill", points: 240, color: NSColor(calibratedRed: 1.0, green: 0.62, blue: 0.10, alpha: 1))
let tagBack = symbol("tag.fill", points: 270, color: NSColor(calibratedRed: 0.04, green: 0.30, blue: 0.84, alpha: 1))
let tagOrigin = NSPoint(x: 560, y: 190)
tagBack.draw(in: NSRect(x: tagOrigin.x - 15, y: tagOrigin.y - 15, width: tagBack.size.width, height: tagBack.size.height))
tag.draw(in: NSRect(x: tagOrigin.x, y: tagOrigin.y, width: tag.size.width, height: tag.size.height))

image.unlockFocus()
let rep = NSBitmapImageRep(data: image.tiffRepresentation!)!
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))

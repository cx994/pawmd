// Renders dmg-background.svg into dmg-background.tiff (640×400 and its @2x in one file, the way
// Finder picks a Retina window background). CoreSVG has no system font, so the <text> element is
// left out of the SVG it draws and set here in the system font (SF Pro) with the same position,
// size and colour. Run: swift packaging/macos/render-dmg-background.swift (no other tools needed).
import AppKit

let dir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let svg = try! String(contentsOf: dir.appendingPathComponent("dmg-background.svg"), encoding: .utf8)
func attr(_ name: String, _ tag: String) -> String {
    let r = tag.range(of: "\(name)=\"([^\"]*)\"", options: .regularExpression)!
    return String(tag[r].dropFirst(name.count + 2).dropLast())
}
let textRange = svg.range(of: "<text[^>]*>[^<]*</text>", options: .regularExpression)!
let text = String(svg[textRange])
let shapes = NSImage(data: svg.replacingCharacters(in: textRange, with: "").data(using: .utf8)!)!
let caption = String(text[text.range(of: ">[^<]*<", options: .regularExpression)!].dropFirst().dropLast())
let (x, y, size) = (Double(attr("x", text))!, Double(attr("y", text))!, Double(attr("font-size", text))!)
let hex = Int(attr("fill", text).dropFirst(), radix: 16)!
let colour = NSColor(srgbRed: Double(hex >> 16) / 255, green: Double(hex >> 8 & 255) / 255, blue: Double(hex & 255) / 255, alpha: 1)
let (w, h) = (shapes.size.width, shapes.size.height)

func render(_ scale: Int) -> URL {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(w) * scale, pixelsHigh: Int(h) * scale, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: w, height: h)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    shapes.draw(in: NSRect(x: 0, y: 0, width: w, height: h))
    let label = NSAttributedString(string: caption, attributes: [.font: NSFont.systemFont(ofSize: size), .foregroundColor: colour])
    let font = NSFont.systemFont(ofSize: size)
    // SVG y is the baseline, measured from the top.
    label.draw(at: NSPoint(x: x - label.size().width / 2, y: h - y + font.descender))
    NSGraphicsContext.restoreGraphicsState()
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("dmg-background@\(scale)x.png")
    try! rep.representation(using: .png, properties: [:])!.write(to: url)
    return url
}
let out = dir.appendingPathComponent("dmg-background.tiff").path
let tiffutil = Process()
tiffutil.executableURL = URL(fileURLWithPath: "/usr/bin/tiffutil")
tiffutil.arguments = ["-cathidpicheck", render(1).path, render(2).path, "-out", out]
try! tiffutil.run(); tiffutil.waitUntilExit()
precondition(tiffutil.terminationStatus == 0)
print(out)

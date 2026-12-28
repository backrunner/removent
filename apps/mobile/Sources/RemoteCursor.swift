import UIKit

/// Operating system of the remote desktop being controlled.
enum RemoteHostOS: String, Equatable, CaseIterable {
    case macOS = "macos"
    case windows = "windows"
    case linux = "linux"
    case android = "android"

    static func resolve(_ raw: String?, codec: String, isMobileHost: Bool) -> RemoteHostOS {
        if let raw = raw?.lowercased(), let parsed = RemoteHostOS(rawValue: raw) {
            return parsed
        }
        if isMobileHost { return .android }
        if codec.uppercased() == "RDP" { return .windows }
        return .macOS
    }
}

/// Live cursor shape update forwarded from RVP, RDP, or VNC.
enum RemoteCursorUpdate: Equatable {
    case `default`
    case hidden
    case bitmap(width: Int, height: Int, hotspotX: Int, hotspotY: Int, rgba: Data)
}

/// Rendered cursor image paired with its logical size and click hotspot (in points).
struct RemoteCursorAppearance {
    let image: UIImage
    let size: CGSize
    let hotspot: CGPoint
}

/// Renders crisp, pixel-accurate system cursors matching each remote OS
/// (macOS, Windows, Linux Adwaita, Android) and decodes live remote RGBA bitmaps.
@MainActor
enum RemoteCursorRenderer {
    private static var cache: [RemoteHostOS: RemoteCursorAppearance] = [:]

    static func defaultCursor(for os: RemoteHostOS) -> RemoteCursorAppearance {
        if let cached = cache[os] { return cached }
        let rendered = renderOSPointer(for: os)
        cache[os] = rendered
        return rendered
    }

    static func bitmapCursor(width: Int, height: Int, hotspotX: Int, hotspotY: Int, rgba: Data) -> RemoteCursorAppearance? {
        guard width > 0, height > 0, width <= 256, height <= 256, rgba.count == width * height * 4 else {
            return nil
        }
        guard let provider = CGDataProvider(data: rgba as CFData),
              let cgImage = CGImage(
                width: width,
                height: height,
                bitsPerComponent: 8,
                bitsPerPixel: 32,
                bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                provider: provider,
                decode: nil,
                shouldInterpolate: true,
                intent: .defaultIntent
              ) else {
            return nil
        }
        // Normalize both HiDPI slot dimensions (32/48/64/96px) and tightly-cropped Retina
        // bitmaps whose visible glyph fills most of the frame without transparent padding.
        let boxScale = max(1.0, CGFloat(max(width, height)) / 32.0)
        let opaque = visibleExtent(width: width, height: height, rgba: rgba)
        let visibleScale = max(1.0, CGFloat(max(opaque.width, opaque.height)) / 20.0)
        let bitmapScale = max(boxScale, visibleScale)
        let image = UIImage(cgImage: cgImage, scale: bitmapScale, orientation: .up)
        let size = CGSize(width: CGFloat(width) / bitmapScale, height: CGFloat(height) / bitmapScale)
        let clampedX = min(max(0, hotspotX), width - 1)
        let clampedY = min(max(0, hotspotY), height - 1)
        let hotspot = CGPoint(x: CGFloat(clampedX) / bitmapScale, y: CGFloat(clampedY) / bitmapScale)
        return RemoteCursorAppearance(image: image, size: size, hotspot: hotspot)
    }

    private static func visibleExtent(width: Int, height: Int, rgba: Data) -> (width: Int, height: Int) {
        var minX = width
        var minY = height
        var maxX = -1
        var maxY = -1
        rgba.withUnsafeBytes { raw in
            guard let bytes = raw.bindMemory(to: UInt8.self).baseAddress else { return }
            for y in 0..<height {
                let rowOffset = y * width * 4
                for x in 0..<width {
                    if bytes[rowOffset + x * 4 + 3] > 16 {
                        if x < minX { minX = x }
                        if x > maxX { maxX = x }
                        if y < minY { minY = y }
                        if y > maxY { maxY = y }
                    }
                }
            }
        }
        guard maxX >= minX, maxY >= minY else { return (0, 0) }
        return (maxX - minX + 1, maxY - minY + 1)
    }

    private static func renderOSPointer(for os: RemoteHostOS) -> RemoteCursorAppearance {
        // Reserve clean margins for the outer stroke and drop shadow while keeping
        // the outer visual pointer tip anchored at an exact integer hotspot.
        let origin = CGPoint(x: 4, y: 4)
        let canvasSize = CGSize(width: 20, height: 25)

        let format = UIGraphicsImageRendererFormat()
        // Cached across windows. Supersample independently of the main display.
        format.scale = max(format.scale, 4.0)
        format.opaque = false

        let image = UIGraphicsImageRenderer(size: canvasSize, format: format).image { ctx in
            let cg = ctx.cgContext
            cg.setAllowsAntialiasing(true)
            cg.setShouldAntialias(true)
            let spec = pointerSpec(for: os)
            // Shift the inner silhouette so the outer rim's top-left tip lands exactly on `origin`.
            cg.translateBy(x: origin.x + spec.tipOffset.x, y: origin.y + spec.tipOffset.y)

            let path = spec.path

            // 1. Soft OS-native drop shadow + crisp outer border behind the fill
            //    so the interior silhouette stays razor-sharp and undistorted.
            cg.saveGState()
            cg.setShadow(offset: spec.shadowOffset, blur: spec.shadowBlur, color: spec.shadowColor.cgColor)
            cg.addPath(path)
            cg.setStrokeColor(spec.strokeColor.cgColor)
            cg.setLineWidth(spec.strokeWidth * 2)
            cg.setLineJoin(spec.lineJoin)
            cg.setLineCap(.round)
            cg.setMiterLimit(spec.miterLimit)
            cg.strokePath()
            cg.restoreGState()

            // Re-stroke cleanly without shadow so the white/black rim has crisp contrast.
            cg.saveGState()
            cg.addPath(path)
            cg.setStrokeColor(spec.strokeColor.cgColor)
            cg.setLineWidth(spec.strokeWidth * 2)
            cg.setLineJoin(spec.lineJoin)
            cg.setLineCap(.round)
            cg.setMiterLimit(spec.miterLimit)
            cg.strokePath()
            cg.restoreGState()

            // 2. Crisp solid fill on top.
            cg.saveGState()
            cg.addPath(path)
            cg.setFillColor(spec.fillColor.cgColor)
            cg.fillPath()
            cg.restoreGState()
        }

        return RemoteCursorAppearance(image: image, size: canvasSize, hotspot: origin)
    }

    private struct PointerSpec {
        let path: CGPath
        let tipOffset: CGPoint
        let fillColor: UIColor
        let strokeColor: UIColor
        let strokeWidth: CGFloat
        let lineJoin: CGLineJoin
        let miterLimit: CGFloat
        let shadowColor: UIColor
        let shadowOffset: CGSize
        let shadowBlur: CGFloat
    }

    private static func pointerSpec(for os: RemoteHostOS) -> PointerSpec {
        let path = CGMutablePath()
        switch os {
        case .macOS:
            // Classic Apple macOS pointer (~11.7x17.2 logical desktop px):
            // black arrow with crisp 0.85px white outline, outer tip aligned at hotspot.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 12.2))
            path.addLine(to: CGPoint(x: 2.8, y: 9.5))
            path.addLine(to: CGPoint(x: 5.0, y: 14.3))
            path.addLine(to: CGPoint(x: 6.8, y: 13.5))
            path.addLine(to: CGPoint(x: 4.7, y: 8.8))
            path.addLine(to: CGPoint(x: 8.8, y: 8.8))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                tipOffset: CGPoint(x: 0.85, y: 2.05),
                fillColor: .black,
                strokeColor: .white,
                strokeWidth: 0.85,
                lineJoin: .miter,
                miterLimit: 6,
                shadowColor: UIColor.black.withAlphaComponent(0.32),
                shadowOffset: CGSize(width: 0, height: 1.0),
                shadowBlur: 1.6
            )

        case .windows:
            // Classic Windows 10/11 Aero pointer (~11.9x17.6 logical desktop px):
            // crisp white arrow with sharp 0.8px black outline, outer tip aligned at hotspot.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 12.8))
            path.addLine(to: CGPoint(x: 2.9, y: 9.9))
            path.addLine(to: CGPoint(x: 5.2, y: 14.8))
            path.addLine(to: CGPoint(x: 6.8, y: 14.0))
            path.addLine(to: CGPoint(x: 4.6, y: 9.2))
            path.addLine(to: CGPoint(x: 9.1, y: 9.2))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                tipOffset: CGPoint(x: 0.80, y: 1.95),
                fillColor: .white,
                strokeColor: .black,
                strokeWidth: 0.80,
                lineJoin: .miter,
                miterLimit: 8,
                shadowColor: UIColor.black.withAlphaComponent(0.24),
                shadowOffset: CGSize(width: 0.4, height: 1.0),
                shadowBlur: 1.4
            )

        case .linux:
            // GNOME Adwaita pointer (~12.0x17.6 logical desktop px):
            // dark arrow with slightly upturned wing and crisp white outline.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 13.8))
            path.addLine(to: CGPoint(x: 3.6, y: 10.6))
            path.addLine(to: CGPoint(x: 6.2, y: 15.8))
            path.addLine(to: CGPoint(x: 8.1, y: 14.8))
            path.addLine(to: CGPoint(x: 5.6, y: 9.8))
            path.addLine(to: CGPoint(x: 10.2, y: 9.3))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                tipOffset: CGPoint(x: 0.90, y: 0.90),
                fillColor: UIColor(white: 0.08, alpha: 1.0),
                strokeColor: .white,
                strokeWidth: 0.90,
                lineJoin: .round,
                miterLimit: 4,
                shadowColor: UIColor.black.withAlphaComponent(0.28),
                shadowOffset: CGSize(width: 0, height: 1.0),
                shadowBlur: 1.5
            )

        case .android:
            // Modern Android pointer (~11.5x16.8 logical desktop px):
            // compact black arrow with rounded white border.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 13.2))
            path.addLine(to: CGPoint(x: 3.4, y: 10.1))
            path.addLine(to: CGPoint(x: 5.9, y: 14.9))
            path.addLine(to: CGPoint(x: 7.7, y: 14.0))
            path.addLine(to: CGPoint(x: 5.3, y: 9.3))
            path.addLine(to: CGPoint(x: 9.6, y: 9.1))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                tipOffset: CGPoint(x: 0.95, y: 0.95),
                fillColor: .black,
                strokeColor: .white,
                strokeWidth: 0.95,
                lineJoin: .round,
                miterLimit: 4,
                shadowColor: UIColor.black.withAlphaComponent(0.26),
                shadowOffset: CGSize(width: 0, height: 1.0),
                shadowBlur: 1.5
            )
        }
    }
}

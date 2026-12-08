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
        // Standard 100% DPI cursors are <= 32px; 200%/300% HiDPI cursors are 64/96px.
        // Normalize display scale so cursors keep a consistent, natural point size across DPIs.
        let maxDim = CGFloat(max(width, height))
        let bitmapScale = max(1.0, maxDim <= 96 ? ceil(maxDim / 32.0) : maxDim / 32.0)
        let image = UIImage(cgImage: cgImage, scale: bitmapScale, orientation: .up)
        let size = CGSize(width: CGFloat(width) / bitmapScale, height: CGFloat(height) / bitmapScale)
        let clampedX = min(max(0, hotspotX), width - 1)
        let clampedY = min(max(0, hotspotY), height - 1)
        let hotspot = CGPoint(x: CGFloat(clampedX) / bitmapScale, y: CGFloat(clampedY) / bitmapScale)
        return RemoteCursorAppearance(image: image, size: size, hotspot: hotspot)
    }

    private static func renderOSPointer(for os: RemoteHostOS) -> RemoteCursorAppearance {
        // Reserve clean margins for the outer stroke and drop shadow while keeping
        // the pointer tip anchored at an exact integer hotspot.
        let origin = CGPoint(x: 4, y: 3)
        let canvasSize = CGSize(width: 24, height: 28)

        let format = UIGraphicsImageRendererFormat()
        format.scale = max(UIScreen.main.scale, 3.0)
        format.opaque = false

        let image = UIGraphicsImageRenderer(size: canvasSize, format: format).image { ctx in
            let cg = ctx.cgContext
            cg.setAllowsAntialiasing(true)
            cg.setShouldAntialias(true)
            cg.translateBy(x: origin.x, y: origin.y)

            let spec = pointerSpec(for: os)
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
            // Classic Apple macOS pointer: black arrow with crisp white outline and angled stem.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 15.8))
            path.addLine(to: CGPoint(x: 3.6, y: 12.4))
            path.addLine(to: CGPoint(x: 6.4, y: 18.6))
            path.addLine(to: CGPoint(x: 8.7, y: 17.5))
            path.addLine(to: CGPoint(x: 6.0, y: 11.4))
            path.addLine(to: CGPoint(x: 11.3, y: 11.4))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                fillColor: .black,
                strokeColor: .white,
                strokeWidth: 1.25,
                lineJoin: .miter,
                miterLimit: 6,
                shadowColor: UIColor.black.withAlphaComponent(0.34),
                shadowOffset: CGSize(width: 0, height: 1.4),
                shadowBlur: 2.0
            )

        case .windows:
            // Classic Windows 10/11 Aero pointer: crisp white arrow with sharp black outline.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 16.8))
            path.addLine(to: CGPoint(x: 3.8, y: 13.0))
            path.addLine(to: CGPoint(x: 6.8, y: 19.4))
            path.addLine(to: CGPoint(x: 8.9, y: 18.4))
            path.addLine(to: CGPoint(x: 6.0, y: 12.1))
            path.addLine(to: CGPoint(x: 11.9, y: 12.1))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                fillColor: .white,
                strokeColor: .black,
                strokeWidth: 1.1,
                lineJoin: .miter,
                miterLimit: 8,
                shadowColor: UIColor.black.withAlphaComponent(0.24),
                shadowOffset: CGSize(width: 0.5, height: 1.4),
                shadowBlur: 1.6
            )

        case .linux:
            // GNOME Adwaita pointer: dark arrow with slightly upturned wing and crisp white outline.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 16.5))
            path.addLine(to: CGPoint(x: 4.3, y: 12.7))
            path.addLine(to: CGPoint(x: 7.4, y: 18.9))
            path.addLine(to: CGPoint(x: 9.8, y: 17.7))
            path.addLine(to: CGPoint(x: 6.8, y: 11.7))
            path.addLine(to: CGPoint(x: 12.3, y: 11.1))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                fillColor: UIColor(white: 0.08, alpha: 1.0),
                strokeColor: .white,
                strokeWidth: 1.35,
                lineJoin: .round,
                miterLimit: 4,
                shadowColor: UIColor.black.withAlphaComponent(0.30),
                shadowOffset: CGSize(width: 0, height: 1.4),
                shadowBlur: 1.8
            )

        case .android:
            // Modern Android pointer: compact black arrow with rounded white border.
            path.move(to: CGPoint(x: 0.0, y: 0.0))
            path.addLine(to: CGPoint(x: 0.0, y: 15.6))
            path.addLine(to: CGPoint(x: 4.1, y: 11.9))
            path.addLine(to: CGPoint(x: 7.0, y: 17.6))
            path.addLine(to: CGPoint(x: 9.1, y: 16.6))
            path.addLine(to: CGPoint(x: 6.3, y: 11.0))
            path.addLine(to: CGPoint(x: 11.5, y: 10.8))
            path.closeSubpath()
            return PointerSpec(
                path: path,
                fillColor: .black,
                strokeColor: .white,
                strokeWidth: 1.4,
                lineJoin: .round,
                miterLimit: 4,
                shadowColor: UIColor.black.withAlphaComponent(0.28),
                shadowOffset: CGSize(width: 0, height: 1.4),
                shadowBlur: 1.8
            )
        }
    }
}

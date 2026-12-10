import UIKit

extension SessionView {
    static func viewportSize(available: CGSize, window: CGSize, ready: Bool) -> CGSize {
        let fallback = CGSize(width: available.width.isFinite ? max(1, available.width) : 1,
                              height: available.height.isFinite ? max(1, available.height) : 1)
        guard ready, abs(window.width - available.width) < 1, window.width > 0, window.height > 0 else { return fallback }
        return window
    }

    // A floating keyboard can leave more usable space beside it than above it.
    static func uncoveredArea(in area: CGRect, avoiding keyboard: CGRect) -> CGRect {
        let cut = area.intersection(keyboard)
        guard !cut.isEmpty else { return area }
        let candidates = [
            CGRect(x: area.minX, y: area.minY, width: area.width, height: cut.minY - area.minY),
            CGRect(x: area.minX, y: cut.maxY, width: area.width, height: area.maxY - cut.maxY),
            CGRect(x: area.minX, y: area.minY, width: cut.minX - area.minX, height: area.height),
            CGRect(x: cut.maxX, y: area.minY, width: area.maxX - cut.maxX, height: area.height)
        ]
        return candidates.max { $0.width * $0.height < $1.width * $1.height } ?? area
    }
}

extension CanvasView {
    static func displaySize(remoteSize: CGSize, viewport: CGSize) -> CGSize {
        guard remoteSize.width > 0, remoteSize.height > 0, viewport.width > 0, viewport.height > 0 else { return .zero }
        let scale = min(viewport.width / remoteSize.width, viewport.height / remoteSize.height)
        return CGSize(width: remoteSize.width * scale, height: remoteSize.height * scale)
    }

    static func normalizedPictureCenter(_ point: CGPoint, imageSize: CGSize, zoomScale: CGFloat) -> CGPoint {
        // UIKit rounds scroll offsets to the pixel grid. Reusing that rounding
        // on each resize gradually moves a centered desktop away from the center.
        func fraction(_ coordinate: CGFloat, in length: CGFloat) -> CGFloat {
            if abs(coordinate - length / 2) * zoomScale <= 1 { return 0.5 }
            return min(1, max(0, coordinate / length))
        }
        return CGPoint(x: fraction(point.x, in: imageSize.width),
                       y: fraction(point.y, in: imageSize.height))
    }

    /// Scale the cursor proportionally to the rendered desktop so pointers stay
    /// crisp and natural on compact phone viewports while matching native desktop
    /// size on tablets and zoomed views.
    static func cursorDisplayScale(imageSize: CGSize) -> CGFloat {
        guard imageSize.width > 0, imageSize.height > 0 else { return 1.0 }
        let desktopBasis = 0.75 * sqrt(imageSize.width * imageSize.height)
        return min(1.0, max(0.58, desktopBasis / 600.0))
    }

    static func remotePoint(_ point:CGPoint, imageSize:CGSize, remoteSize:CGSize) -> CGPoint? {
        guard imageSize.width > 0, imageSize.height > 0, remoteSize.width > 0, remoteSize.height > 0,
            point.x.isFinite, point.y.isFinite else { return nil }
        return CGPoint(x:min(max(0,point.x / imageSize.width * remoteSize.width),remoteSize.width-1),
            y:min(max(0,point.y / imageSize.height * remoteSize.height),remoteSize.height-1))
    }
}

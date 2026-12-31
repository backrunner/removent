use super::*;
use removent_input::DisplayGeometry;
use removent_proto::TextInputFocus;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementIsAttributeSettable(
        element: CFTypeRef,
        name: CFStringRef,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        name: CFStringRef,
        parameter: CFTypeRef,
        result: *mut CFTypeRef,
    ) -> i32;
}

/// Read only the focus and geometry needed by the software keyboard. Never take
/// an accessibility snapshot or read field values. A failed query is not a blur.
pub fn text_input_focus(display: DisplayGeometry) -> Option<TextInputFocus> {
    let pid = applications::frontmost()?;
    let app = unsafe { AXUIElementCreateApplication(pid) };
    if app.is_null() {
        return None;
    }
    let app = unsafe { CFType::wrap_under_create_rule(app) };
    let mut raw = std::ptr::null();
    let name = CFString::new("AXFocusedUIElement");
    let status = unsafe {
        AXUIElementSetMessagingTimeout(app.as_CFTypeRef(), 0.08);
        AXUIElementCopyAttributeValue(app.as_CFTypeRef(), name.as_concrete_TypeRef(), &mut raw)
    };
    if status != 0 || raw.is_null() {
        return missing_focus(status);
    }
    let field = unsafe { CFType::wrap_under_create_rule(raw) };
    if field.type_of() != unsafe { AXUIElementGetTypeID() } {
        return None;
    }
    unsafe { AXUIElementSetMessagingTimeout(raw, 0.08) };
    let role = text(&field, "AXRole")?;
    if !matches!(role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox")
        || boolean(&field, "AXEnabled") == Some(false)
    {
        return Some(TextInputFocus::Inactive);
    }
    let protected = secure(&field);
    if !protected {
        let mut writable = 0;
        let value = CFString::new("AXValue");
        let status = unsafe {
            AXUIElementIsAttributeSettable(raw, value.as_concrete_TypeRef(), &mut writable)
        };
        if status == 0 && writable == 0 && boolean(&field, "AXEditable") != Some(true) {
            return Some(TextInputFocus::Inactive);
        }
    }
    let [x, y] = geometry(&field, "AXPosition", 1)?;
    let [w, h] = geometry(&field, "AXSize", 2)?;
    // Follow the insertion line in large editors. Short single-line fields
    // keep a stable rectangle as characters are typed, including passwords.
    let rect = if !protected && role == "AXTextArea" {
        insertion_bounds(&field).unwrap_or([x, y, w, h])
    } else {
        [x, y, w, h]
    };
    normalize(rect, display)
}

fn missing_focus(status: i32) -> Option<TextInputFocus> {
    // Switching to an app without AX focus support also leaves the previous
    // input field. A busy process or an invalidated AX object can be transient.
    const ATTRIBUTE_UNSUPPORTED: i32 = -25205;
    const NOT_IMPLEMENTED: i32 = -25208;
    const NO_VALUE: i32 = -25212;
    match status {
        ATTRIBUTE_UNSUPPORTED | NOT_IMPLEMENTED | NO_VALUE => Some(TextInputFocus::Inactive),
        _ => None,
    }
}

fn insertion_bounds(field: &CFType) -> Option<[f64; 4]> {
    let range = attr(field, "AXSelectedTextRange")?;
    let name = CFString::new("AXBoundsForRange");
    let mut result = std::ptr::null();
    let status = unsafe {
        AXUIElementCopyParameterizedAttributeValue(
            field.as_CFTypeRef(),
            name.as_concrete_TypeRef(),
            range.as_CFTypeRef(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return None;
    }
    let value = unsafe { CFType::wrap_under_create_rule(result) };
    let mut rect = [0.0f64; 4];
    // kAXValueCGRectType contains four CGFloat values on 64-bit macOS.
    if value.type_of() != unsafe { AXValueGetTypeID() }
        || unsafe { AXValueGetType(result) } != 3
        || !unsafe { AXValueGetValue(result, 3, rect.as_mut_ptr().cast()) }
        || rect[3] <= 0.0
    {
        return None;
    }
    rect[2] = rect[2].max(1.0);
    Some(rect)
}

fn normalize([x, y, w, h]: [f64; 4], d: DisplayGeometry) -> Option<TextInputFocus> {
    if ![x, y, w, h].iter().all(|v| v.is_finite())
        || w <= 0.
        || h <= 0.
        || d.width_pt <= 0.
        || d.height_pt <= 0.
    {
        return None;
    }
    let norm = |n: f64| (n.clamp(0., 1.) * 65535.).round() as u16;
    let x = x - d.origin_x;
    let y = y - d.origin_y;
    let bounds = [
        norm(x / d.width_pt),
        norm(y / d.height_pt),
        norm((x + w) / d.width_pt),
        norm((y + h) / d.height_pt),
    ];
    Some(if bounds[0] < bounds[2] && bounds[1] < bounds[3] {
        TextInputFocus::Active(bounds)
    } else {
        TextInputFocus::Inactive
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_focus_ends_editing_but_transient_ax_errors_do_not() {
        for code in [-25205, -25208, -25212] {
            assert_eq!(missing_focus(code), Some(TextInputFocus::Inactive));
        }
        for code in [-25202, -25204, 0] {
            assert_eq!(missing_focus(code), None);
        }
    }

    #[test]
    fn focus_uses_only_visible_points_on_the_captured_retina_display() {
        let display = DisplayGeometry {
            id: 2,
            width_pt: 1000.,
            height_pt: 800.,
            width_px: 2000,
            height_px: 1600,
            scale: 2.,
            origin_x: -1000.,
            origin_y: 100.,
            is_main: false,
        };
        assert_eq!(
            normalize([-1050., 500., 300., 420.], display),
            Some(TextInputFocus::Active([0, 32768, 16384, 65535]))
        );
        assert_eq!(
            normalize([100., 300., 100., 20.], display),
            Some(TextInputFocus::Inactive)
        );
        assert_eq!(normalize([f64::NAN, 200., 1., 18.], display), None);
    }
}

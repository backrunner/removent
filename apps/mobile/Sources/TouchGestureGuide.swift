import SwiftUI

/// Settings and the live session describe the same gestures for the selected mode.
struct TouchGestureGuide: View {
    let mode: TouchMode

    var body: some View {
        List {
            if mode == .nativeTouch {
                Section(mode.title) {
                    Text(L("Tap, swipe or pinch on the remote screen just as you would on the device itself.",
                           "在远端屏幕上轻点、滑动或双指捏合，操作方式与直接使用该设备相同。"))
                }
            } else {
                Section(mode.title) {
                    if mode == .trackpad {
                        gesture(L("Move pointer", "移动指针"), L("Slide one finger", "单指滑动"))
                    }
                    gesture(L("Click", "单击"), mode == .trackpad
                            ? L("Tap anywhere to click at the pointer", "轻点任意位置，在指针处单击")
                            : L("Tap the target", "轻点目标"))
                    gesture(L("Right-click", "右键单击"), L("Two-finger tap", "双指轻点"))
                    gesture(L("Drag", "拖动"), mode == .trackpad
                            ? L("Touch and hold, or tap twice and drag", "长按后移动，或轻点两次按住拖动")
                            : L("Touch and hold, then move", "长按后移动"))
                    gesture(L("Scroll computer", "滚动电脑页面"), L("Two-finger swipe", "双指滑动"))
                }
                Section(L("Display", "画面")) {
                    gesture(L("Zoom", "缩放"), L("Pinch", "双指捏合"))
                    gesture(L("Pan zoomed picture", "平移放大画面"), mode == .direct
                            ? L("Swipe with one or three fingers", "单指或三指滑动")
                            : L("Three-finger swipe", "三指滑动"))
                    gesture(L("Reset zoom", "恢复原始大小"), L("Choose Fit to screen in Session actions", "在“会话操作”中选择“适应屏幕”"))
                }
            }
        }
        .modifier(MobileContentWidth())
        .navigationTitle(L("Touch gestures", "触控手势"))
        .navigationBarTitleDisplayMode(.inline)
    }

    private func gesture(_ action: String, _ instruction: String) -> some View {
        LabeledContent {
            Text(instruction).foregroundStyle(Color(.mobileSecondaryText))
                .fixedSize(horizontal: false, vertical: true)
        } label: {
            Text(action).fixedSize(horizontal: false, vertical: true)
        }
    }
}

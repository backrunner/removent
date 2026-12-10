import SwiftUI

struct MobileHostControls: View {
    @ObservedObject var model: ControllerModel
    var onAction: () -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(MobileSystemAction.allCases) { action in
                    Button {
                        model.sendSystemAction(action)
                        onAction()
                    } label: {
                        HStack(spacing: 5) {
                            Image(systemName: action.symbol)
                                .font(.caption.weight(.semibold))
                            Text(action.title)
                                .font(.caption.weight(.medium))
                                .lineLimit(1)
                        }
                        .padding(.horizontal, 10)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.primary)
                    .accessibilityLabel(action.title)
                    .accessibilityIdentifier("mobileAction_\(action.rawValue)")
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, 6)
        .padding(.vertical, 4)
        .modifier(SessionGlass())
        .frame(maxWidth: 780)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("mobileHostControls")
    }
}

import SwiftUI

extension SessionView {
    var connectionState: some View {
        GeometryReader { geometry in
            ScrollView {
                VStack(spacing: 16) {
                    if model.certificateDestination != nil {
                        Image(systemName: "checkmark.shield").font(.system(size: 32)).foregroundStyle(.tint)
                        Text(model.status).font(.headline).multilineTextAlignment(.center)
                    } else if model.isConnecting {
                        ProgressView().controlSize(.large)
                        Text(model.status).font(.headline).multilineTextAlignment(.center)
                    } else {
                        disconnected
                    }
                    if (model.certificateDestination != nil || model.isConnecting), let error = model.error {
                        Label(error, systemImage: "exclamationmark.circle")
                            .font(.footnote).textSelection(.enabled)
                    }
                }
                .frame(maxWidth: 420).padding(24)
                .frame(maxWidth: .infinity, minHeight: geometry.size.height.isFinite ? max(0, geometry.size.height) : 0)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(Color(uiColor: .systemGroupedBackground))
        }
    }

    private var disconnected: some View {
        let editor = model.sessionEditor
        let updateCredentials = (model.savedCredentialsRejected || model.sessionFailure == .vncAuthentication)
            && editor != nil
        return VStack(spacing: 16) {
            Image(systemName: updateCredentials ? "key" : "network.slash")
                .font(.system(size: 32)).foregroundStyle(.secondary).accessibilityHidden(true)
            Text(updateCredentials ? L("Check sign-in details", "请检查登录信息") : model.status)
                .font(.title3.bold()).multilineTextAlignment(.center)
            if let failure = model.sessionFailure {
                Text(failure.advice).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                    .multilineTextAlignment(.center)
                    .accessibilityIdentifier("sessionRecoveryHint")
            } else if let error = model.error {
                Text(error).font(.subheadline).foregroundStyle(Color(.mobileSecondaryText))
                    .multilineTextAlignment(.center).textSelection(.enabled)
            }
            if updateCredentials, let editor {
                editButton(editor).buttonStyle(PrimaryActionStyle())
            } else {
                reconnectButton.buttonStyle(PrimaryActionStyle())
            }
            if updateCredentials {
                reconnectButton.buttonStyle(.glass)
            } else if let editor {
                editButton(editor).buttonStyle(.glass)
            }
            if model.sessionFailure != nil, !model.savedCredentialsRejected, let error = model.error {
                DisclosureGroup {
                    Text(error).font(.footnote).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityIdentifier("sessionDiagnostic")
                } label: {
                    Text(L("Technical details", "技术详情")).font(.subheadline)
                        .frame(minHeight: 44)
                }
                .tint(Color(.mobileLink))
            }
        }
        .controlSize(.large)
    }

    private var reconnectButton: some View {
        Button { model.retry() } label: {
            Label(L("Reconnect", "重新连接"), systemImage: "arrow.clockwise")
                .frame(maxWidth: .infinity)
        }
    }

    private func editButton(_ editor: ConnectionEditor) -> some View {
        Button { editConnection(editor) } label: {
            Label(L("Edit connection", "编辑连接"), systemImage: "pencil")
                .frame(maxWidth: .infinity)
        }
        .accessibilityIdentifier("editDisconnectedConnection")
    }
}

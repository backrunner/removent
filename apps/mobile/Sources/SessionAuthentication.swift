import SwiftUI

/// Authentication has its own focus and lifetime. Dismissing a challenge
/// discards the fields, even when the next attempt uses the same method.
struct SessionAuthentication: View {
    @ObservedObject var model: ControllerModel
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var username = ""
    @State private var secret = ""
    @State private var remember = false
    @State private var cancelling = false
    @State private var contentHeight: CGFloat?
    @FocusState private var focused: Field?
    private enum Field { case username, secret }

    private var systemAccount: Bool { model.authenticationMode == "system_account" }
    private var usesPassword: Bool { systemAccount || model.authenticationMode == "password" }
    private var otp: Bool { model.authenticationMode == "otp" }
    private var compact: Bool { verticalSizeClass == .compact }
    private var compactCode: Bool { compact && typeSize.isAccessibilitySize && !usesPassword }
    private var title: String {
        switch model.authenticationMode {
        case "system_account": L("System account", "系统账户")
        case "password": L("Access password", "访问口令")
        case "otp": L("OTP verification", "OTP 验证")
        default: L("Pair with computer", "与电脑配对")
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            ScrollViewReader { reader in
                ScrollView {
                    fields
                        .padding(.horizontal, 24)
                        .padding(.vertical, compact ? 8 : 16)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { contentHeight = $0 }
                }
                .frame(maxHeight: contentHeight)
                .scrollBounceBehavior(.basedOnSize)
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: focused) {
                    if let focused { reader.scrollTo(focused, anchor: .center) }
                }
                .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in
                    if let focused { reader.scrollTo(focused, anchor: .center) }
                }
            }
            if !compact {
                Button(action: submit) {
                    Text(L("Connect", "连接")).frame(maxWidth: .infinity)
                }
                .buttonStyle(PrimaryActionStyle()).controlSize(.large)
                .disabled(!canSubmit).accessibilityIdentifier("pairingConnect")
                .padding(.horizontal, 24).padding(.bottom, 12)
            }
        }
        .frame(maxWidth: 468)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(uiColor: .systemGroupedBackground))
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                Button {
                    // AutoFill treats removing nonempty login fields as a sign-in.
                    // Render cleared fields before dismissing a cancelled challenge.
                    focused = nil
                    secret = ""
                    username = ""
                    cancelling = true
                } label: { Image(systemName: "xmark") }
                .accessibilityLabel(L("Disconnect", "断开连接"))
                .accessibilityIdentifier("disconnectButton")
            }
            // A landscape phone has very little height left above a software keyboard.
            if compact {
                ToolbarItem(placement: .confirmationAction) {
                    Button(L("Connect", "连接"), action: submit)
                        .disabled(!canSubmit).accessibilityIdentifier("pairingConnect")
                }
            }
        }
        .task(id: cancelling) {
            if cancelling { model.disconnect() }
            else { focused = systemAccount ? .username : .secret }
        }
    }

    private var fields: some View {
        VStack(spacing: compact ? 10 : 16) {
            if !compact && !typeSize.isAccessibilitySize {
                Image(systemName: "lock.shield").font(.system(size: 32)).foregroundStyle(.tint)
                    .accessibilityHidden(true)
                Text(title).font(.title3.bold()).multilineTextAlignment(.center)
            }
            if !compactCode && !showHelpBelow { helpText }
            if systemAccount {
                TextField(L("System username", "系统用户名"), text: $username)
                    .textContentType(.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .accessibilityHint(model.status)
                    .focused($focused, equals: .username).submitLabel(.next)
                    .onSubmit { focused = .secret }
                    .modifier(CredentialFieldStyle())
                    .accessibilityIdentifier("authenticationUsername").id(Field.username)
            }
            if usesPassword {
                let label = systemAccount ? L("Login password", "登录密码") : L("Access password", "访问口令")
                SecureField(label, text: $secret)
                    .textContentType(.password)
                    .focused($focused, equals: .secret).submitLabel(.go).onSubmit(submit)
                    .modifier(CredentialFieldStyle())
                    .accessibilityIdentifier(systemAccount ? "authenticationSystemPassword" : "authenticationPassword")
                    .id(Field.secret)
                Toggle(isOn: $remember) {
                    Text(L("Store in Keychain", "存入钥匙串"))
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityIdentifier("rememberNativeCredentials")
                if showHelpBelow { helpText }
            } else {
                TextField(codePrompt, text: $secret)
                    .font(.title2.monospacedDigit()).multilineTextAlignment(.center)
                    .accessibilityHint(model.status)
                    .keyboardType(.numberPad).textContentType(otp ? .oneTimeCode : nil)
                    .textInputAutocapitalization(.never).autocorrectionDisabled()
                    .focused($focused, equals: .secret).submitLabel(.go).onSubmit(submit)
                    .modifier(CredentialFieldStyle())
                    .accessibilityIdentifier(otp ? "authenticationOTP" : "pairingPIN")
                    .onChange(of: secret) { _, value in
                        secret = String(value.filter { $0.isASCII && $0.isNumber }.prefix(6))
                    }
                    .id(Field.secret)
            }
            if otp {
                Text(L("Choose a code above the keyboard or use AutoFill in the text field to select an authenticator.",
                       "可使用键盘上方建议的验证码，或在输入框的“自动填充”菜单中选择验证器。"))
                    .font(.footnote).foregroundStyle(Color(.mobileSecondaryText)).multilineTextAlignment(.center)
                    .accessibilityIdentifier("otpAutofillHint")
            }
            if let error = model.error {
                Label(error, systemImage: "exclamationmark.circle").font(.footnote).textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity)
    }

    private var showHelpBelow: Bool { usesPassword && (typeSize.isAccessibilitySize || compact) }

    private var helpText: some View {
        Text(model.status).foregroundStyle(Color(.mobileSecondaryText)).multilineTextAlignment(.center)
    }

    private var codePrompt: String {
        if compactCode {
            return otp ? L("6-digit OTP", "动态验证码") : L("Computer PIN", "电脑配对码")
        }
        return otp ? L("Six-digit OTP", "六位动态验证码") : L("Six-digit PIN", "六位配对码")
    }

    private var canSubmit: Bool {
        guard usesPassword else { return secret.count == 6 }
        guard !secret.isEmpty, secret.utf8.count <= 1024 else { return false }
        return !systemAccount || (!username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && username.utf8.count <= 256)
    }

    private func submit() {
        guard model.needsPIN, canSubmit else { return }
        focused = nil
        if systemAccount {
            model.submitSystemAccount(username: username, password: secret, remember: remember)
        } else {
            model.submitPIN(secret, remember: remember)
        }
        if !model.needsPIN { secret = ""; username = ""; remember = false }
    }
}

private struct CredentialFieldStyle: ViewModifier {
    func body(content: Content) -> some View {
        content.padding(12)
            .background(Color(uiColor: .secondarySystemGroupedBackground), in: RoundedRectangle(cornerRadius: 12))
    }
}

# iOS 隐私与合规记录

## 已审查的数据流

- SwiftUI 界面通过本地 Rust bridge 控制会话；移动依赖包含原生、VNC、RDP 和中继客户端，没有广告、分析、崩溃上传或内购 SDK。
- 偏好在应用自己的 UserDefaults，密码在 Keychain，连接与身份在应用容器。电脑画面和可选音频流向控制端，键盘和指针输入流向所选电脑。文本剪贴板初始为开启，受支持的原生会话会在系统剪贴板与所选电脑之间自动双向传输文本，可能包括连接时已有的文本。用户可在连接前关闭；iOS 读取其他应用复制的文字时可能显示粘贴许可提示。Alkinum 不提供集中存储这些会话内容的服务。
- 主动开启 CloudKit 时，连接元数据进入用户私有数据库，密码和配对秘密不上传。支持页面在外部浏览器打开；提交表单会把用户输入发送给 Alkinum 的 OnFire。
- 发布者确认运营侧不通过中继、日志或其他服务保留可关联用户的连接数据。App Store Connect 已发布「未收集数据」隐私标签。官网隐私政策单独说明用户主动提交客服工单时的数据处理方式。

## Required Reason API

| 类别 | 原因 | 实际用途 |
| --- | --- | --- |
| UserDefaults | CA92.1 | 读写应用自己的音频、剪贴板、发现和触控方式偏好 |
| FileTimestamp | C617.1 | Rust 文件元数据操作限定在应用容器的连接、身份和本地同步存储 |
| SystemBootTime | 35F9.1 | Swift 会话计时、Rust Instant、超时和音视频反馈中的应用内时间差 |

静态 Rust 库与第一方 Swift 代码进入同一应用可执行文件，由应用 bundle 中的 PrivacyInfo.xcprivacy 声明。未发现直接磁盘容量查询或系统活动键盘枚举。会话通过 UITextField 使用系统键盘，输入法确认后的文本可发送到远端。0.2.0（1）已通过 Xcode 自动签名导出。已验证分发签名、描述文件、CloudKit 容器、推送环境、钥匙串访问组，以及包内隐私清单和第三方声明。[签名成品记录](../../../dist/app-store-ios/0.2.0-1/distribution/signed-export.json)

Apple 原因代码依据：[Required reason API](https://developer.apple.com/documentation/bundleresources/app-privacy-configuration/nsprivacyaccessedapitypes/nsprivacyaccessedapitype)。

## 加密出口

| 功能 | 0.2.0（1）实现 |
| --- | --- |
| 原生远程桌面 | QUIC 与 TLS 1.3 使用 Quinn、rustls 和 AWS-LC；设备身份使用 Ed25519 和 SHA-256 证书指纹。见 [QUIC 传输](../../../packages/net/src/transport.rs)和[设备身份](../../../packages/core/src/identity.rs)。 |
| 配对 | 使用 SPAKE2 的 Ed25519 群和 SHA-256，验证双方输入的配对码。见[配对实现](../../../packages/net/src/pairing.rs)。 |
| VNC | 兼容 VNC 密码挑战响应和 Apple 远程桌面认证，包含 DES、Diffie-Hellman、MD5 与 AES-128。见 [VNC 认证实现](../../../packages/client/src/vnc/auth.rs)。 |
| RDP | iOS 的 TLS 使用 native-tls 平台实现，远程桌面认证由 IronRDP 和其安全组件处理。见 [RDP TLS 实现](../../../packages/client/src/rdp/tls.rs)。 |
| 本地及云端 | 可选凭据保存在 Apple Keychain，连接元数据可同步到用户的私有 CloudKit 数据库。 |

发行构建包含应用内链接的标准加密实现。构建 1 已在 Connect 申报使用 Apple 操作系统以外的标准加密算法，并按发布者决定选择不在法国分发。保存后 TestFlight 显示「准备提交」。发行包未填写 `ITSAppUsesNonExemptEncryption` 或加密批准代码。[Apple 加密文件对照表](https://developer.apple.com/help/app-store-connect/reference/app-information/export-compliance-documentation-for-encryption/)

[Apple 出口合规](https://developer.apple.com/help/app-store-connect/manage-app-information/overview-of-export-compliance/)。

## 年龄、权利与地区

移动端不提供社交、博彩、广告、内容商店或内嵌网页浏览器。审核说明写明应用会显示用户有权访问的远程电脑画面。发布者确认没有另外提供第三方媒体、文章或内容库。Connect 已保存相应的内容版权声明。品牌资源及依赖许可证见许可清单。2026 年 12 月 9 日，首发选中的 174 个商店中有 173 个可供应。中国大陆已选，仍需 App ICP 备案号。法国未选。[地区供应记录](https://appstoreconnect.apple.com/apps/6844606102/distribution/pricing/availability)

### 中国大陆

App Store Connect 对 AIGC 服务和须经安全评估的功能分别提问。0.2.0（1）只显示用户有权访问的远程电脑，没有 AI 聊天、图像、音视频或人脸生成服务，也没有向公众分发生成内容或在用户间发送端到端加密即时消息的功能。会话加密保护的是所选电脑的画面、输入和剪贴板。两项均按本版实际功能申报「否」。重新载入 Connect 后，两项状态均为「有效」。[App 合规记录](https://appstoreconnect.apple.com/apps/6844606102/distribution/compliance) [Apple 中国大陆合规说明](https://developer.apple.com/cn/help/app-store-connect/manage-compliance-information/view-china-mainland-compliance-information/)

Connect 单独列出 App 的 ICP 备案号。Apple 要求适用的 App 提供与工信部备案一致的资料，在境内从事互联网信息服务的 App 主办者需按工信部规定办理。正式版发布后，中国大陆的供应状态显示「缺少 ICP 备案号」。取得并录入 Removent 的 App 备案号后，再核对大陆商店的供应状态。[Apple 地区资料说明](https://developer.apple.com/cn/help/app-store-connect/reference/app-information/app-information/) [工信部 APP 备案通知](https://www.miit.gov.cn/zwgk/zcwj/wjfb/tz/art/2023/art_920db564162e4312916a01bed6540ad8.html)

## App 隐私标签的填报依据

以下记录说明了移动端、用户选择的远程电脑、私有 iCloud 数据库和外部支持网站分别处理哪些数据。

| 数据流 | 数据类型及目的 | 保留位置 | 填报边界 |
| --- | --- | --- | --- |
| 保存连接、设备证书、偏好 | 地址、连接名称、设备身份，用于连接功能 | 本机应用容器 | 无自动上传到 Alkinum；不应仅因本机存储就填为服务器收集 |
| 密码与配对凭据 | 认证信息，用于连接功能 | 本机钥匙串/身份存储 | 不参与可选 CloudKit 同步，不发送给支持系统 |
| 原生远程会话 | 所选电脑画面、键盘/指针输入、可选音频，以及开启时自动双向同步的系统剪贴板文本 | 用户选择的电脑与控制端，私有中继转发 | 用户主动发起的加密传输；Alkinum 没有集中录屏、广告或分析服务 |
| 可选 CloudKit | 已保存名称、地址、路由及主机身份，用于设备间同步 | 用户的 CloudKit 私有数据库 | 默认关闭；核对 Apple 对用户私有云数据的披露规则及生产权限 |
| 外部客服渠道 | 网页表单收集邮箱、主题、正文、分类、语言及选填的应用和设备信息。客服邮件包含发件人、主题、正文及用于投递和关联工单的邮件头 | Alkinum OnFire，通过 Cloudflare 接收客服邮件 | 联系信息及其他用户内容用于客户支持。按实际渠道确认与身份关联、选填数据和披露范围 |
| 官网安全 | 请求 IP、Turnstile 验证和限流信息，用于防滥用 | Cloudflare/OnFire 基础设施 | 不用于广告追踪；服务商保留与处理需按生产设置复核 |

移动端没有广告或第三方分析 SDK。Connect 产品页预览显示「开发者不会从此 App 中收集任何数据」。

## 年龄分级问卷工作底稿

| 项目 | 当前实现 | 待填报条件 |
| --- | --- | --- |
| 广告、内购、付费订阅 | 无 | 核对最终发行构建 |
| 应用内社交、公开用户内容、聊天 | 无；外部支持表单为私有客服沟通 | 不把支持工单当成公开社区 |
| 赌博、竞赛、模拟赌博、战利品箱 | 无 | 核对商店问卷对应选项 |
| 医疗、健康、暴力、色情或药物主题内容 | 没有随应用提供此类内容 | 远程电脑可能显示用户自己的内容，不据此保证远端内容分级 |
| 不受限制的网页访问与内容能力 | 没有内嵌通用浏览器；用户可控制远端电脑上的浏览器 | 按 Apple 对远程桌面能力的当前问卷说明确认，保留发布者决定 |
| 家长控制、年龄验证 | 没有专门的年龄控制功能 | 不宣称具备此能力 |

App Store Connect 已根据完整问卷计算并保存全球分级 4+。Apple 会按商店显示适用的地区分级。商店截图使用自制的演示文档。

## 分发前核对

- 在 Connect 填写 App Privacy 时，按 Apple 对“收集”的定义区分本机处理、用户选定端点、用户私有 CloudKit、发布者及服务提供方可保留的数据。核对客服表单是否符合可选披露的**全部**条件。参考 [App Privacy Details](https://developer.apple.com/app-store/app-privacy-details/)。
- 首次提交时在账户中填写年龄分级、内容权利和加密问卷。将地区选择与账户的经营者资料、加密文件和地区特定要求一并核对。参考 [年龄分级](https://developer.apple.com/help/app-store-connect/manage-app-information/set-an-app-age-rating/)。
- 发布者在 Connect 声明欧盟《数字服务法》下的交易者身份。在欧盟以交易者身份分发时，需提供 Apple 可验证和公开的联系资料。私有审核联系人是独立字段。[Apple 欧盟交易者说明](https://developer.apple.com/help/app-store-connect/manage-compliance-information/manage-european-union-digital-services-act-trader-requirements/)
- 如需向 Apple 提供 Removent 的 ICP 备案号，核对简体中文名称等元数据与该 App 的备案资料一致。[Apple 地区资料说明](https://developer.apple.com/help/app-store-connect/reference/app-information/app-information/)
- 使用当前 `Cargo.lock` 对 `removent-mobile` 的 iOS arm64 正常依赖和构建依赖生成了 `dependency-licenses.json`。其中包含构建工具。原生子库和最终链接情况仍需结合发行成品核对。实际归档文本与待复核项目见 `license-notice-audit.json`。
- 2026 年 10 月的 Production 测试已验证同一台 Mac 上的两个隔离副本。当前移动发行构建与 Mac 之间的往返同步、移动后台推送仍待验证。详见[原始验证记录](../../validation/cloudkit-production-2026-10-09.md)。

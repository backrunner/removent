# App Store Connect 填写与审核指南

本包对应 Removent **0.2.0（1）** 的 iPhone 和 iPad 首发版本，最低系统为 iOS / iPadOS 26。Mac 被控端通过 Developer ID 渠道下载。Apple 已处理构建 1，发布者从 Xcode 上传的构建已关联到商店版本 0.2.0。Apple ID 为 `6844606102`，SKU 和套装 ID 均为 `com.alkinum.removent.mobile`。[App Store Connect 版本页](https://appstoreconnect.apple.com/apps/6844606102/distribution/ios/version/inflight)

| Connect 位置 | 使用的材料 | 提交前要确认的内容 |
| --- | --- | --- |
| App 信息 | `metadata.json` 中的名称、副标题、类别和 Bundle ID | 新建记录时才使用建议 SKU 与主语言，已有记录沿用原值 |
| iOS 版本页面 | 各语言的 `description.txt`、关键词、推广文本、支持和营销 URL | 选 English (U.S.) 和简体中文；首发没有「此版本新增内容」字段 |
| 截图 | 版本包内的 `screenshots/<语言>/<设备>/` | 每组建议按远程画面、横屏键盘、已保存电脑、添加连接、设置排列；每个显示尺寸独立上传 |
| App 图标 | 导出构建内的 AppIcon，包内 `AppIcon.png` 供核对 | 使用移动工程的 1024 像素母版 |
| 定价与供应范围 | 免费、无内购、审核通过后手动发布 | 首发选中 174 个商店，中国大陆显示「App 发布时供应」，法国显示「未供应」。变更法国供应范围时重新核对加密声明 |
| App 隐私与年龄分级 | 各语言隐私政策 URL、`compliance.md` 和依赖清单 | 按最终服务与构建确认收集、用途、关联和跟踪，完成年龄及出口加密问卷 |
| App 审核信息 | `review-notes.en.txt` 和私有包中的审核联系人 | 按下文核对审核访问方式和附件；填写可接听的国际电话 |
| TestFlight 外部测试 | 各语言的 `testflight-description.txt` 与 `what-to-test.txt` | 公开组 Removent Public Beta 使用构建 0.2.0（1），英文和简体中文测试说明均已保存。首个构建通过 Beta 审核后，测试员可使用[公开邀请链接](https://testflight.apple.com/join/sPRg8aTE)加入 |

## 审核员如何体验

英文审核备注给出可重复的同网操作。审核员可在自己的 Mac 上启用 Removent 共享，将认证方式切换为配对码，然后在手机选择附近电脑，用 Mac 上当次显示的六位码配对。首个会话可以直接在示例文档中体验点击、输入与横屏操作。应用本身无需 Removent 账户；主机认证仍由被控电脑决定。

如提供外网演示电脑，请使用独立的示例桌面，从外部网络验证可达性，并把访问信息填入 Connect 的私有审核字段。目前提供自备 Mac 的审核步骤和一段 iPad 模拟器补充录屏。Apple 对需要硬件的应用另有实拍视频要求。提交时说明 Removent 可连接标准桌面电脑或兼容服务器，按适用要求附上真机配对和交互的实拍视频。拍摄时让两台设备同时入镜，依次展示开启共享、选择电脑、批准连接、输入文字和断开。[Apple 完整审核说明](https://developer.apple.com/help/app-review/before-submitting-for-review/complete-review/)

## 发行前复核

1. 营销、支持和隐私 URL 使用 `metadata.json` 的对应语言。支持页提供 `removent@support.alkinum.com` 和私有工单表单。App 审核联系人的姓名、电话和邮箱使用私有包中的独立字段。[Apple 版本页面字段](https://developer.apple.com/help/app-store-connect/reference/app-information/platform-version-information/)
2. 0.2.0（1）的 App Store IPA 已通过签名和描述文件验证。应用标识、Production CloudKit、推送、隐私清单和第三方声明均已核对。[发行包验证记录](../../../dist/app-store-ios/0.2.0-1/distribution/signed-export.json)。真机验收可在构建处理后通过 TestFlight 完成同网配对、输入、剪贴板开关和移动端到 Mac 的同步。
3. 2026 年 12 月 9 日（新加坡时间），Apple 已收到 iOS 0.2.0（1）并显示「等待审核」。提审回执保存在本地发行记录中。审核通过后，手动向选定的商店发布。[本地发行记录](../../../dist/app-store-ios/0.2.0-1/readiness.json)

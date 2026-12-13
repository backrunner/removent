# Windows 控制 Mac 的 RVP 视频验证

2026-12-14，基线 `8a0aba2`。本次验证覆盖 H.264 兼容性、处理过载和 HEVC 回退。超高档仍保持 3840 × 2160 的横屏上限，竖屏对调宽高。

## 滚动文字回环

在一台 M5 Max Mac 上使用 release 构建。临时测试程序把 [文字素材](../benchmarks/2026-09-20-readability/source.png) 平铺成 16 个原生像素缓冲区，每帧垂直平移 7 像素，循环 8 秒。主机用 VideoToolbox 编码，通过本机 QUIC 回环发送。接收端使用桌面软件解码实现、接收循环与接收反馈，主机使用实际控制循环和自适应逻辑。测试显式设置 H.264，更新后按协商代码计算帧率上限并据此提供采集帧。4K 120 Hz 请求因此按 60 fps 输入。该测试单独测量视频路径，未走图形界面和完整登录握手。

每项各运行一次，取第 7 至第 8 秒。帧耗时是合成帧入队到解码回调的同机时间差，帧数是该秒的回调次数。所有回环都没有丢包。测量不含真实屏幕采集、物理网络、Windows 驱动、显示合成或输入响应。

| 请求 | 版本 | 窗口末尺寸 | 帧数 | 中位数 | P95 | 全程解码初始化失败 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| 4K 120 Hz | 基线 | 1900 × 1068 | 105 | 121.6 ms | 137.4 ms | 6 |
| 4K 120 Hz | 更新后 | 3840 × 2160 | 36 | 42.7 ms | 61.2 ms | 0 |
| 4K 60 Hz | 基线 | 3212 × 1806 | 50 | 46.3 ms | 55.4 ms | 0 |
| 4K 60 Hz | 更新后 | 3840 × 2160 | 37 | 41.5 ms | 64.4 ms | 0 |
| 1440p 120 Hz | 基线 | 1792 × 1008 | 114 | 18.4 ms | 23.2 ms | 0 |
| 1440p 120 Hz | 更新后 | 2560 × 1440 | 68 | 21.5 ms | 40.3 ms | 0 |

基线的 4K 120 fps 首帧携带 Level 6.0 SPS，OpenH264 拒绝初始化，降分辨率后才有画面。更新后三组都保留了原尺寸。软件解码处理更多像素，帧数下降，4K 60 Hz 和 1440p 的 P95 上升。一次回环不足以推断真实用户的端到端延迟或硬件加速收益。

## 回归验证

- 在 macOS 用真实 QUIC 控制流请求回退。主机没有收到新的采集帧，仍在原流发出 3840 × 2160 H.264 关键帧，检查配置标记、参数集和 SPS 等级。接收端另测损坏 HEVC 首帧、旧编码尾帧和后续 H.264 重建。
- Windows GNU x86_64 桌面端、客户端、主机和编解码器在 Mac 上交叉检查。Windows 测试程序在隔离的 CrossOver 环境中运行，HEVC 探测未通过，OpenH264 成功解码 Mac 输出的 4K 关键帧并验证首尾像素。该结果仅覆盖软件回退。
- Windows 硬解使用 D3D11 做 NV12 到 BGRA 转换，显示前仍需从暂存纹理读回。尚未测量原生 Windows GPU 上的硬解耗时、桌面呈现时间或真实局域网延迟。

常规回归命令

```sh
cargo test --locked -p removent-host hevc_fallback
cargo test --locked -p removent-client hevc_decoder_failure
cargo test --locked -p removent-client synchronous_decoder_backlog
cargo test --locked -p removent-media-codec --test windows_decode -- --nocapture
```

Windows 原生 GPU 验证需要支持 4K HEVC 解码的设备。以下用例要求探测成功、D3D11 实际输出 4K 画面且首尾像素正确，通用虚拟机默认跳过。

```sh
cargo test --locked -p removent-media-codec --test windows_decode requires_uhd_hevc_hardware -- --ignored --nocapture
```

现场复测时，两端都使用更新版本。用超高档连接 Mac，在 Windows 查看器顶部工具栏打开性能信息。分别观察静止文本、连续滚动、停止滚动后的实际尺寸、显示帧率、活动编码、解码器、网络往返时间、视频接收码率及解码耗时峰值。网络往返时间只反映传输，输入到显示延迟需要单独测量。

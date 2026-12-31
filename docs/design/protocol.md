# RVP — Removent Protocol 设计

版本：RVP/1（2026-08-22） · 上游：[architecture.md](architecture.md)

本文是协议唯一权威定义。所有常量、帧格式、消息编号以此为准。

2026-09-20 首发基线：保留当前全部实现与安全校验，统一标为 v1，不兼容未发布的开发版格式。用户输入地址统一为 `removent://域名或IP:端口`，IPv6 使用方括号；relay 的 QUIC / WebSocket 传输单独选择，内部载体地址不作为另一种用户协议。外层 relay ALPN 为 `removent-relay/1`，WebSocket 子协议为 `removent-relay.ws.v1`；设备挑战签名、受众绑定准入与防重放保持启用。正式发布后的版本演进遵循 §8。

## 1. 协议分层与设计原则

```
┌─────────────────────────────────────────────────────┐
│ 应用语义层：会话控制/输入/剪贴板/文件/统计              │  postcard 编码
├───────────────┬─────────────────┬───────────────────┤
│ Control 流     │ Media 流         │ Media Datagram    │
│ (RVP bidi)    │ (RVP uni ×N)     │ (RFC 9221 / Mux)  │
├───────────────┴─────────────────┴───────────────────┤
│ QUIC v1 (主路径) / 原生双向 TLS 1.3 TCP 多路复用 (回退) │
├─────────────────────────────────────────────────────┤
│ mDNS 发现（UDP/5353 组播） + 同端口双载波（UDP/TCP 48688）│
└─────────────────────────────────────────────────────┘
```

**为什么以 QUIC 为主路径并提供原生 TLS 1.3 TCP 同端口双路回退**：正常网络下 QUIC v1 提供无队头阻塞的流隔离与实时 Datagram + FEC 传输；当遇到运营商 UDP QoS 限速、高比例 UDP 丢包策略或企业防火墙封锁 UDP 时，直接回退到同端口 `TCP_NODELAY` 原生双向 TLS 1.3 多路复用传输（而非将 QUIC 隧道封装进 TCP，彻底避免 TCP-over-TCP 双重拥塞控制、嵌套重传风暴与双重加密开销）。

## 2. 常量

| 常量 | 值 | 说明 |
| --- | --- | --- |
| `PROTOCOL_NAME` | `"RVP/1"` | ALPN（QUIC 与原生 TLS 1.3 TCP 共用） |
| `PROTO_VERSION: u16` | `1` | 主版本，不兼容变更递增 |
| `DEFAULT_PORT: u16` | `48688` | QUIC（UDP）与原生 TLS 1.3 TCP 同端口监听 |
| `MDNS_SERVICE` | `_removent._udp.local.` | 发现服务类型 |
| `MAGIC` | `[0x52,0x56,0x50,0x31]` ("RVP1") | 控制流首个握手块前缀 |
| `RESUME_WINDOW_SECS` | `60` | 断线快速恢复窗口 |

## 3. 发现层（mDNS）

被控端注册服务实例；控制端浏览。TXT 记录：

| key | 示例 | 说明 |
| --- | --- | --- |
| `v` | `1` | 发现记录版本 |
| `name` | `Studio-Mac` | 展示名（默认 = 计算机名） |
| `fp` | `a1b2c3d4e5f60718` | 证书指纹 SHA-256 前 8 字节 hex（防仿冒展示比对用） |
| `cap` | `video,audio,clip,file` | 能力位 |
| `busy` | `0/1` | 已有活跃会话 |

- 实例名冲突由 mdns-sd 自动改名解决。
- 条目 TTL 过期置灰（见 architecture.md §5.2）；连接前可用单播探测 ping 验活。

控制端在设置中分别启停各协议的局域网发现，修改立即生效并持久化：

| 协议 | 服务类型 | 默认 |
| --- | --- | --- |
| Removent | `_removent._udp.local.` | 开启 |
| VNC / Apple Remote Desktop | `_rfb._tcp.local.` | 关闭 |
| RDP | `_rdp._tcp.local.`、`_ms-wbt-server._tcp.local.` | 关闭 |

关闭浏览不停止被控端广播或共享，也不影响已保存连接及现有会话。兼容服务使用 SRV
地址与端口、实例展示名，不要求或信任 Removent TXT 身份字段；同协议同端点的别名
去重。各协议的发现仅浏览 mDNS/Bonjour 广播，不枚举子网、不扫描 TCP/UDP 端口，
不在发现过程中建立会话连接。未广播的设备通过手动添加地址连接。关闭发现停止对应的组播查询。
已保存连接与发现条目按协议、端口和广播中的 IP/主机名匹配，已保存项优先展示；
去重只影响列表，不修改凭据或信任关系。删除已保存项后，仍在广播的设备重新出现在发现列表。

## 4. 身份、配对与准入

### 4.1 身份
每台安装生成 Ed25519 长期密钥 → rcgen 自签证书（CN=device name, SAN=指纹）。指纹 `FP = SHA256(DER(cert))` 即设备 ID。私钥仅存 `userdata/identity/device.key`。

### 4.2 TLS 与互认
quinn 双向 TLS 1.3：
- 服务端证书链 = 自签身份证书；
- 客户端同样出示客户端证书（同一套身份体系，用途区分 via extended key usage）；
- 被控端通过 `peers.json` 判断设备是否已配对，未知设备进入应用层认证流程。
- 桌面和移动控制端首次连接先探测目标证书，关闭探测连接后提示用户确认目标地址；此时尚未发送应用层认证凭据。确认后重新连接并核对同一证书，证书改变即拒绝。成功认证后才将证书写入本机信任库，取消或失败不会记住身份。已保存或同步的连接信息不能替代本机首次确认。
- QUIC relay 同样在发送 relay 凭据前完成首次确认；证书验证默认开启，用户可在连接表单中关闭，关闭后不检查或更新 relay 信任记录。SNI 选填，默认使用 relay 域名。WSS 默认执行系统 CA 和域名验证。

### 4.3 配对流程（首次连接）
前提：双方已建立 QUIC 连接但互不相识。

```
Client                                Host
  │ PairingBegin{nonce_c, fp_c}        │
  │ ─────────────────────────────────▶ │ 弹窗显示：请求方名称、fp 短串(前8字节hex)、
  │                                    │ 6 位 PIN（随机生成，300s 有效）
  │ ◀───────────── PairingChallenge ── │ {nonce_h}
  │ 用户把 PIN 输入客户端                 │
  │ PairingVerify{spake2_msg_c}        │  SPAKE2(PIN=用户输入, id_c=fp_c, id_h=fp_h)
  │ ─────────────────────────────────▶ │  host 用其生成的 PIN 参与 SPAKE2
  │ ◀──────────── spake2_msg_h+MAC ─── │
  │ 双方导出 confirm_key 验证 MAC        │
  │ PairingComplete{sig_c(key_c)}      │ 双向签名交换确认身份绑定
  │ ◀──────────── sig_h(key_h) ─────── │
  ▼                                    ▼
 各自写入 peers.json（指纹+公钥+授予能力）
```

要点：
- PIN 不作为长期凭据，只参与一次 SPAKE2 会话密钥推导，抗在线爆破（SPAKE2 无字典放大）。
- 控制端不要求输入证书指纹；首次连接通过目标确认弹窗建立本机信任，配对码仍在独立认证流程中输入。
- 「始终允许」= 授予能力集写入 peers.json；「仅本次」则 peers.json 只存身份不存授权。

### 4.3.1 可选的无人值守认证（2026-10-01）

认证策略仅由 desktop 被控端配置：`SystemAccount`（默认）、`PairingCode`、`Password`、`Otp`、`None`。
握手结构保持不变，能力位 `AUTH_METHODS = 1 << 6` 表明新版主控端支持认证方式协商。
`peer_known` 表示当前连接无需新的凭据证明：配对模式仅在 RememberDevice 策略下沿用已知身份判断；EveryConnection 始终为 false；系统账户/口令/OTP 始终为 false；
无认证为 true。认证方式在独立 pairing stream 的 Challenge 中声明，收到后才弹出输入界面。

配对码沿用 `Begin → Challenge → Verify → Confirm`。口令/OTP 使用
`Begin → AuthChallenge{mode, challenges} → AuthVerify{proofs} → Confirm`，每个候选仍使用
SPAKE2、证书指纹 transcript 和 Ed25519 确认签名。口令有一个候选；OTP 为当前及相邻的三个
30 秒周期，使用 [RFC 6238](https://www.rfc-editor.org/rfc/rfc6238) 的 HMAC-SHA-1 / 六位验证码。
输入最多等待 300 秒，但 OTP 验证时仍检查周期有效性。成功使用的周期持久化在私有
`otp-used.json`，重启或更换主控设备不能重用。口令/OTP 认证开始受被控端全局五秒限流，
不能通过轮换设备身份绕过。

认证帧最多 4096 字节；`challenges` 为 `{nonce_h, msg_h}` 的扁平列表，`proofs` 为
`{msg_c, confirm_c, vk_c, sig_c}` 的扁平列表，禁止嵌套消息。

无人值守模式不新增配对授权，不弹出被控端准入确认；`DenyAll` 始终拒绝。`None` 允许所有
可到达的主控端，保留 TLS 加密和证书握手。relay 身份认证仍独立执行。
快速恢复绑定当前认证配置；修改策略/凭据会清除恢复记录并重启监听器。LoginWindow 的
`preapproved_only` 限制保持有效。旧主控端可继续配对；口令/OTP 被控端拒绝未声明新能力的主控端。

系统账户模式要求 `SYSTEM_ACCOUNT_AUTH = 1 << 8`，在已确认并固定主机证书的 TLS 连接内使用
`Begin → SystemChallenge{nonce_h} → SystemVerify{nonce_c, nonce_h, credentials} → SystemConfirm{nonce_c, nonce_h, ok}`。
双方核对本次随机数，被控端还核对 Begin 中的客户端指纹与 TLS 身份。未确认主机身份的客户端禁止发送系统凭据；旧客户端被拒绝，不自动退回配对码。

macOS 使用 Open Directory 验证运行共享服务的账户，用户名必须对应服务进程的有效 UID，拒绝 root 和其他用户。
用户名上限 256 字节，密码上限 1024 字节；不把系统密码写入设置、书签或日志。系统验证在工作线程执行，沿用主机级鉴权限流。
新配置和缺失认证配置使用系统账户；显式保存的认证方式保持原值。原有 30 秒会话恢复窗口仍有效，恢复令牌必须有匹配的认证策略记录。

### 4.3.2 配对策略、主动连接码与 CLI（2026-10-01）

`authentication.pairing_policy` 由 desktop 配置：`remember_device` 为默认值，信任设备证书后
后续连接不再配对；`every_connection` 要求已知设备重新配对，也拒绝所有快速恢复令牌。
更改策略清除恢复记录、撤销主动连接码并重启监听器。

原有六位配对码用于地址已知、由控制端发起的连接。主动生成的连接码为 12 位：前六位为
公共 locator，后六位为 SPAKE2 秘密；有效期 300 秒。私有 `pairing-invitation.json` 使用 0600
权限及进程间锁，替换/撤销旧码立即失效。CLI 经私有 UDS 提供
`pairing show|watch|generate|revoke`。生成时要求服务开启、无会话、配对认证允许新设备。

LAN Bonjour TXT 仅发布 `pair=<locator>` 和 `pair-exp=<unix-seconds>`；relay host 登记同样只
携带 locator 与过期时间。控制端用完整连接码查找 LAN，或在同一个 relay 中以
`pair-<locator>` 作为房间别名；公共广播及 relay 均不收到后六位秘密。
locator 必须唯一，过期码和重复 locator 拒绝解析。iOS 使用系统 Bonjour；DNS-SD 实例名须为
单个、至多 63 字节的 label，原始显示名称保留在 TXT。广播启用本机 multicast loop 以供本机
原生 Bonjour 和模拟器发现。

能力位 `PAIRING_INVITATION = 1 << 7` 强制进入配对；新增变体
`BeginInvitation{nonce_c,fp_c,locator}` 追加在原有变体之后，原有编号不变。
被控端加载当前私有连接码并使用后六位秘密完成 SPAKE2；每五秒最多开始一次主动码验证。
验证成功后以原子消费防止并发复用，再发送 Confirm。主动码由被控端生成，因此成功验证
授权这一次会话，跳过额外准入弹窗；`DenyAll`、LoginWindow 预授权限制仍然生效。
失败认证不会消费连接码；失效或已消费码不能重用，即使该设备已受信任。

relay 仍校验角色凭据/设备公钥、签名证明及证书。QUIC/WSS 均将别名解析为真实房间，
签名 challenge 绑定请求别名。邀请连接的 route ack 额外携带真实房间：QUIC 为 8 字节 route
后接 1 字节长度与房间；WebSocket 在同一 binary ack 的 8 字节 route 后接 UTF-8 房间。
普通连接的 ack 保持 8 字节。`pair-` 为保留房间前缀。
WSS 容器冷启动时，仅允许凭据唯一定位一个离线房间的控制端在证明身份后等待主机重连；
主机上线后再次核对 locator 与有效期，最长等待 40 秒。

控制端首次成功后绑定真实主机证书，自动重连使用真实地址/房间；保存书签时同样保存
实际地址/房间和证书指纹，不保存一次性连接码。旧版控制端仍可使用六位交互配对；仅凭
连接码连接须更新双方及 relay。

### 4.4 准入（每次会话）
`SessionRequest` 携带请求能力集 {video, input, clipboard, file}。host 按准入模式（FR-06）：
- `ask`：弹窗（申请人/指纹/cap），30s 超时视为拒绝；
- `trusted-auto`：peers 中且能力 ⊆ 已授能力 → 直接放行；
- `deny-all`：一律拒绝。
会话建立后签发 `resume_token(128bit)`，RESUME_WINDOW 内重连免准入（§7.3）。

## 5. 连接建立与会话协商

### 5.1 控制流握手（bidi stream #0）
客户端连上后立即打开：

```
[ MAGIC "RVP1" ][u16 proto_version][u64 feature_bits]
Hello{ app_version, device_name, os_ver, caps[] }
HelloAck{ proto_version, caps[], resume_token_opt }
```
- `feature_bits`：按位声明扩展（bit0=file-transfer, bit1=two-way-audio, bit2=hdr, bit5=software AV1 temporal units, bit9=dynamic video profiles, bit10=automation RPC, bit11=automation handover, bit12=H264_ONLY（兼容模式下使用 H.264）, bit13=automation driver（桌面 Cua Driver 窗口与浏览器桥接）, bit14=mobile host（移动触控被控端）, bit15=trackpad gestures（触控板手势转发）, bit19=MEDIA_PAUSE, bit20=NETWORK_HINT, bit21=HEVC_WITH_FALLBACK（可切回 H.264）, bit22=VIDEO_DATAGRAM（QUIC Datagram + 自适应 XOR FEC 实时增量视频与可重置关键帧流）, bit23=FAST_START（1-RTT 合并会话准入、协商与恢复，bit24..=25 内联携带初始 `VideoQuality` 档位）, bit26=VIDEO_DELIVERY, bit27=VIDEO_REPAIR, bit28=INPUT_COPY, bit29=TEXT_INPUT_FOCUS, bit30=GAMEPAD, bit31=LOCAL_GAMEPAD）。
- 版本不兼容且无公共特性集 → `Error{code=VersionMismatch}` 后关流。

### 5.2 会话协商
- **1-RTT 快速建连与恢复（`FAST_START = 1 << 23`）**：双方均声明 `FAST_START` 时，`HandshakeClient` 已同时携带请求能力集（`hello.caps`）、恢复令牌（`hello.resume_token`）及内联画质档位（bit24..=25），不再需要第二轮往返单独发送 `VideoPreferences`、`SessionRequest` 或客户端回声 `NegotiateReply`：
  - 已受信任设备首次建连（无需交互配对/口令验证且准入直接放行）：被控端在单个写批次中合并返回 `[HandshakeServer, SessionAccept, NegotiateOffer, NegotiateReply]` 并立即启动采集与首个关键帧编码，应用层协商总往返从 3 RTT 压缩至 **1 RTT**。
  - 快速恢复（`resume_accepted == Some(true)`）：被控端在单个写批次中合并返回 `[HandshakeServer, SessionAccept, NegotiateReply(新轮换令牌)]`，控制端在 `1 RTT` 内同步获得新令牌并立即收流。
  - 需交互认证或准入弹窗的连接：完成配对/认证与准入后，被控端同样合并下发 `[SessionAccept, NegotiateOffer, NegotiateReply]`，省去原有额外协商往返。
  - 握手阶段多地址域名解析采用 RFC 8305 Happy Eyeballs v2 双栈交错 200ms 并发择优拨号；未触发交互凭据输入前若发生瞬态传输中断或超时，控制端自动执行有界幂等重拨。
- **传统协商回退（任一端未声明 `FAST_START`）**：`SessionRequest` → `SessionAccept`/`Reject{reason}` 之后：

```
Negotiate{
  displays:[{id,w,h,scale,dpi}],        // 可选目标列表
  video:{codec: HEVC|H264|AV1, max_fps, max_bitrate_kbps, scale_steps[]},
  audio:{enabled, sample_rate:48000, channels:2, frame_ms:10, bitrate_kbps},
  input_caps:{relative_pointer:bool},
  clock_base_us                          // 双端各自单调时钟基准换算说明见 §6.5
}
NegotiateAck{ chosen… }                   // 接收端裁剪后的最终参数
```
协商完成后 host 打开媒体 uni-stream 开始推流。

## 6. 数据面格式

### 6.1 视频帧（uni-stream，顺序写）

```text
offset  size  字段
0       1     stream_type = 0x01 (VIDEO)
1       8     frame_id: u64            // 发送侧单调递增
9       8     pts_us: i64              // host 单调时钟微秒
17      1     flags: bit0=keyframe bit1=config_changed(sps/pps/vps 内联) bit2=end_of_stream
18      1     codec_id: 0x01=H264 0x02=HEVC 0x03=AV1
19      2     width: u16 LE            // 仅 keyframe/config 帧有效
21      2     height: u16 LE
23      4     payload_len: u32 LE      // Annex-B NALU 流长度
27..          payload                  // H264/HEVC 为 Annex-B NALU 流；AV1 为完整 temporal-unit OBU 流
```
- 一帧一次 `write_all`；接收端按头解析后整段读取，零拷贝切分。
- 参数集变化必须随关键帧内联，客户端据此热重置解码器（支持运行中改分辨率）。
- host 对完整 BGRA 内容做逐字节去重：首帧、像素有变化的帧和强制关键帧必须编码发送；与最近一次**成功写入**完全相同的普通帧直接跳过。去重状态在编码失败、SendGate 丢帧或分辨率重建时不提交/重置，避免把接收端落后的画面误认为已同步。关键帧请求可复用最近缓存帧，因此静止画面也能立即恢复。
- Windows 控制端始终声明 `H264_ONLY`。在本地成功解码 HEVC 探测帧后，同时声明 `HEVC_WITH_FALLBACK`。仅当双方均支持该扩展时，macOS 桌面主机才可覆盖该兼容声明，选择 HEVC。已有 Apple 控制端沿用原有协商规则。
- HEVC 解码失败后，支持该扩展的 Windows 控制端在可靠控制流发送 `RequestH264`（枚举索引 33）。主机收到首次请求，或本地 HEVC 编码器无法启动、连续编码失败时，改用 H.264。原视频流用 `KEYFRAME | CONFIG_CHANGED` 和内联参数集重启，静止画面复用最近一次采集。同一次会话内只允许单向切换，接收端以实际帧头为准。
- H.264/HEVC 的帧间预测已经压缩了未变化区域；RVP/1 不额外传 raw pixel delta，避免破坏硬件编码器的全局预测和 QUIC 有序流语义。
- `codec_id=0x03` 使用完整 rav1e temporal-unit OBU payload。关键 temporal unit 自带 sequence-header OBU，不发送单独 `av1C`；只有双方握手都声明 `feature_bits::SOFTWARE_AV1` 时才可选择。AV1 默认 opt-in（`REMOVENT_VIDEO_CODEC=av1`）；协商前的软件 encoder 探测失败时回退平台默认编码（Apple 默认为 HEVC，Windows 和 Linux 主机以及仍需兼容模式的连接使用 H.264），已建立会话中的不可恢复编码错误按 `InternalError` 结束会话。
- **混合实时传输扩展（`VIDEO_DATAGRAM = 1 << 22`）**：双方均声明该位时，关键帧与配置变更帧继续走可靠的 `STREAM_TYPE_VIDEO`（`0x01`）uni-stream（利用 QUIC 选择性重传避免多包 IDR 整帧丢失；当旧 GOP 流发生严重写阻塞且新关键帧已就绪时，发送端以 `RESET_STREAM(1)` 立即作废旧流并开启新 uni-stream 发送新关键帧），而增量 P 帧按实时路径 MTU 切分为 `STREAM_TYPE_VIDEO_DATAGRAM`（`0x03`）QUIC Datagram 发送（20 字节头：`type=0x03`、`frame_id: u64 BE`、`data_shards: u16 LE`、`shard_index: u16 LE`、`fec_group_size: u8`、`shard_stride: u16 LE`、`total_frame_len: u32 LE`）。发送端按实测下行丢包率和链路类别选择 XOR 组大小。干净局域网无冗余，低、中、高丢包档分别每 8、4、2 个数据分片增加 1 个校验片，拥塞时限制冗余。分片序号、分组、偏移和校验算法保持兼容。发送顺序按组交错，例如每组 2 片、共 8 片时，依次发送 0、2、4、6、1、3、5、7，再发校验片。若总字节数不会增加，尽量均分分片长度。旧端未声明 bit 22 时仍使用单条可靠 uni-stream。

### 6.2 音频包（uni-stream）

```text
0       1     stream_type = 0x02 (AUDIO)
1       2     seq: u16 LE              // 用于抖动缓冲排序/丢包统计
3       8     pts_us: i64
11      1     flags: bit0=DTX(舒适噪声) bit1=mic_direction(双向语音时)
12      2     payload_len: u16 LE
14..          payload                  // 单个 Opus 包（10ms@48kHz stereo）
```

### 6.3 控制消息（bidi 流，postcard）
外层：`[u32 len][postcard(ControlMsg)]`。

```rust
enum ControlMsg {
    // 会话
    SessionRequest { caps: Caps }, SessionAccept, SessionReject { reason },
    SessionEnd { reason }, Ping { ts_us }, Pong { ts_us },
    // 显示与质量
    DisplayListUpdate { displays: Vec<DisplayInfo> },
    SelectDisplay { id: u64 },
    QualityControl { bitrate_kbps: u32, fps: u8, scale: f32 },
    KeyframeRequest,
    StatsReport { rtt_ms: f32, loss_pct: f32, recv_kbps: u32,
                  jitter_ms: f32, decode_ms: f32, render_fps: f32 },
    // 输入（client→host，高频小包）
    MouseEvent { display_id: u64, x_px: f32, y_px: f32, buttons: u8, kind: MouseKind },
    ScrollEvent { display_id: u64, dx_mm: f32, dy_mm: f32, phase: ScrollPhase },
    KeyEvent { vk_code: u16, modifiers: u8, kind: KeyKind, unicode: Option<char> },
    // 光标（host→client）
    CursorShape { cursor_id: u32, w: u16, h: u16, hotspot_x: u8, hotspot_y: u8, rgba: Bytes },
    CursorPosition { x_px: f32, y_px: f32, visible: bool },
    // 剪贴板
    ClipboardSync { seq: u32, format: ClipFormat, data: Bytes }, // Text|Rtf|Html|Png|FileRefs
    ClipboardAck { seq: u32 },
    // 文件传输：控制流只走信令；数据块在独立 uni-stream 上传输
    // （FileChunkStream 帧：[u64 transfer_id][u64 offset][u32 len][data]），
    // 避免大流量阻塞控制流队头。
    FileOffer { … } FileAccept { … } FileProgress { … } FileComplete { … } FileCancel { … }
    Error { code },
    // 扩展（尾追加，兼容 §8）：
    NegotiateOffer { n },
    NegotiateReply { ack },
    FrameGeometry { width: u32, height: u32 },
    VideoPreferences { quality },
    TouchEvent { phase: TouchPhase, points: Vec<TouchPoint> },
    SystemAction { action: SystemAction },
    TrackpadGesture { display_id: u64, kind: GestureKind, phase: GesturePhase, delta: f32, velocity: f32 },
    MediaPause { paused: bool },
    NetworkHint { profile: NetworkProfile, max_bitrate_kbps: u32, congested: bool },
    RequestH264,
    VideoDelivery(VideoDelivery), // 34
    VideoRepair { frame_id: u64, missing: u64, remaining_ms: u16 }, // 35
    WatchTextInput { enabled: bool }, // 36
    TextInputFocus(TextInputFocus), // 37
    Gamepad(Option<GamepadState>), // 38
    WatchGamepad { enabled: bool }, // 39
    GamepadUnavailable, // 40
}

enum TextInputFocus { Inactive, Active([u16; 4]) }

struct GamepadState {
    buttons: u16, left_trigger: u8, right_trigger: u8,
    lx: i16, ly: i16, rx: i16, ry: i16,
}

struct VideoDelivery {
    frame_id: u64, bytes_after_first: u32, span_us: u32,
    complete_frames: u16, recovered_frames: u16, gaps: u16,
}
```
注：鼠标坐标为目标显示器像素空间（逻辑像素 × 缩放后）的 `f32`；移动端 `TouchEvent`（最多 10 个触点）采用相对当前视频帧区域的 `[0..=65535]` 归一化坐标 `u16`，并支持 `MOBILE_HOST` 导航与锁屏/通知栏等 `SystemAction`。`MOBILE_HOST` 会声明 `AUTOMATION | AUTOMATION_HANDOVER`，不声明 `AUTOMATION_DRIVER`（不在移动端开启 Browser Use）。声明 `TRACKPAD_GESTURES`（bit 15）时，控制端可通过 `TrackpadGesture` 转发双指缩放、旋转、智能缩放、页面导航及系统调度中心/桌面切换手势（`delta` 为增量变化量）。枚举变体只增不改义（§8）。

被控端声明 `TEXT_INPUT_FOCUS`（bit 29）且会话允许输入时，控制端可发送
`WatchTextInput { enabled: true }` 订阅输入焦点，发送 `false` 取消。默认不订阅。
macOS 被控端通过辅助功能查询当前共享显示器上的输入框或插入位置，每 250 毫秒
最多查询一次，媒体暂停时停止查询。仅在首次订阅、焦点变化或再次点击后发送结果。
`Active` 的四个值依次为左、上、右、下边界，相对共享显示器归一化至 `[0..=65535]`。
`Inactive` 表示当前没有可见输入焦点，或前台应用明确不提供输入焦点。查询超时等临时错误不发送结果。通知不含输入内容、
选择范围索引、应用身份或控件名称。旧版被控端不会收到订阅请求。

手柄的两个方向分别协商，均要求会话具有输入权限，默认关闭。

- 双方声明 `GAMEPAD`（bit 30）时，控制端可用 `Gamepad(Some(state))` 接入并更新一个虚拟手柄。
  Windows 被控端需要可用的 ViGEmBus，Linux 被控端需要能读写 `/dev/uinput`。macOS 被控端仅支持手柄回传和键盘映射。
  全零保持连接并松开所有按键，`Gamepad(None)` 断开。设备创建或写入失败时，被控端回复
  `GamepadUnavailable` 并停止注入，直到收到断开请求。控制端不会自动改发键盘事件。
- 双方声明 `LOCAL_GAMEPAD`（bit 31）时，控制端可用 `WatchGamepad` 单独订阅或取消被控端的实体手柄。
  被控端在订阅期间每隔至少 4 毫秒采样，首次订阅及状态改变时返回 `Gamepad`，无设备时返回 `None`。
  本机游戏直接接收硬件输入，远端收到的状态只用于本地手柄接口和显示，不回送。
- 按键位沿用 XInput 布局，bit 10 和 11 必须为零。左右扳机各取 0 到 255，两个摇杆的横轴向右为正，纵轴向上为正。
  相邻模拟量更新可合并，按键变化、扳机离开零位或跨越 30、摇杆回中或离开中心、设备断开均分开传递。
  媒体暂停或会话结束时，被控端停止采样并释放虚拟手柄。恢复后需要重新订阅。

原生会话的 `ClipboardSync` 由独立低优先级 bidi 流发送：`CLP1` 四字节魔数，
随后一条上述长度前缀消息，最后 FIN。每份快照最多 4 MiB、30 秒期限；每端同时
发送一份，待发送槽只保留最新快照。接收端在完整校验后交给同一会话的剪贴板处理，
`ClipboardAck` 仍走控制流。它与媒体、控制共用同一个双向认证的 RVP 连接，
不经过新的信任或认证路径。协商/配对完成后才接受这些附加 bidi 流。

当前桌面端与 host 的系统剪贴板桥接实现 **UTF-8 纯文本双向共享**，包括中文、
多行和 Emoji；RTF、HTML、PNG、FileRefs 仅有格式定义，尚未接入端到端共享。
移动端通过会话内剪贴板面板主动发送文本或复制电脑剪贴板，不自动读写 iOS 系统剪贴板。
仅在会话启用剪贴板能力时共享，LoginWindow 等未提供剪贴板桥接的环境不支持共享。

两端每 250 毫秒检测本地复制，连接建立时不互相覆盖已有内容。原生控制端收到
Command+V（含 Command+Option+Shift+V）时强制捕获当前文本，即使内容在连接前
已复制，也会在独立流发送并等待匹配 `ClipboardAck`，随后才按原顺序发送粘贴按键
与后续输入。此快照使用容量为 1 的可靠队列，不受后台最新快照替换；同一发送端的
`seq` 单调递增（允许 u32 回绕），迟到的旧快照不能覆盖已发送的粘贴内容。
等待最多 5 秒，超时关闭连接，由 host 释放所持输入，避免粘贴旧文本。
控制流仍可处理 Ping、断连等消息。普通自动同步仍跳过空文本，避免本地隐私清空操作
清掉对方剪贴板；主动粘贴空文本则显式同步空值。非文本、超过 4 MiB 或无法稳定读取
的本地剪贴板不会触发本次粘贴按下事件。

`ClipboardAck` 表示收到了消息，不代表未提供桥接或未授予能力的端点成功写入。
支持文本桥接的新版 host 在写入失败时结束会话，不确认后继续粘贴旧文本。
接收写入与轮询读取共用会话锁，按实际写入后的 changeCount 抑制回传；若写入期间
发生新的本地复制，则保留该变化并同步给对方。

### 6.4 自适应算法（发送端执行）
直连、QUIC relay、Cloudflare WSS relay 共用同一个端到端控制器。
- 双方声明 `DYNAMIC_VIDEO`（bit 9）时，控制端在 `SessionRequest` 前发送追加的 `VideoPreferences { quality }`，完整连接与快速恢复都应用本连接的档位。现有消息字段和枚举索引保持兼容；任一端不支持扩展时使用旧协商，最高 1080p / 60 fps。
- 每个连接可选低（480–720p）、标准（540–1080p）、高（540–1440p，2560×1440）、超高（540–2160p，3840×2160）。默认超高（Ultra）。档位约束上限，不固定实际分辨率；保持宽高比、适配纵向画面，小尺寸源不放大。此显示偏好保存在本机连接书签中，同步连接资料不覆盖本机偏好。
- 采集上限随档位设置，帧率跟随显示模式刷新率（含 macOS CGDisplayMode、Android 与 Windows/Linux 显示器刷新率查询），协议与采集支持最高 240 fps；未知/可变刷新率模式在 Apple 端以 120 fps、便携端以 60 fps 作为默认采集上限。实际性能受源更新、编码、传输、解码与显示能力限制，不保证任意设备达到上限。
- 接收端每 250ms 回报实际吞吐、平滑到帧抖动、未完成帧等待与解码耗时；无媒体活动时不制造健康样本。发送端每 250ms 合并 1000ms 内的接收端反馈、本地写入压力、BBR 拥塞窗口容量、排队延迟（`rtt - min_rtt`）、编码耗时与 QUIC 下行丢包率。
- 双方声明 `VIDEO_DATAGRAM` 和 `VIDEO_DELIVERY` 后，接收端在有完整 Datagram 帧的 250 ms 窗口内额外尝试上报一次。报告累计完整帧、XOR 恢复帧和未恢复缺口事件。选取首包之后数据字节数最多的一帧，用接收端单调时钟测量首个至最后一个数据分片的间隔。分子含 Datagram 头，排除首包和校验片。分片少于 4、经过恢复或没有可用计时的帧只贡献计数，零时长不参与估速。
- 发送端校验报告对应的近期帧，过滤重复、过期和无效样本。取最近 3 秒内最多 7 个有效速率样本的中位数，至少需要两个样本。广域网偶尔用一帧的自然发送突发配合已有 Ping/Pong 估算排空速度，保留原有拥塞控制。应用发送节奏、接收端调度、反向排队均可影响测量，结果仅作估计。
- 下行有足够 QUIC 计数和基础 RTT 时，优先采用本端下行损失率。若损失不超过 8%、排队低于 15 ms、抖动低于 10 ms、收到至少目标码率的 80%，且无近期未恢复缺口，则中等丢包只暂停升档。持续排队、写阻塞、接收端拥塞和编解码过载仍独立生效。
- 严重过载时，即使本地写入尚未阻塞，持续压力达到 500 ms 且下行估计低于目标的 90%，同时出现持续排队或至少 12% 丢包，可在 750 ms 冷却后按估计吞吐的 80% 快速降档。单次保留当前预算的至少四分之一。当丢包达到 35% 且估计不足目标三分之一时，压力观察和冷却分别缩短到 250 ms 和 500 ms，最低保留八分之一，仍遵守档位下限。
- 带宽骤降时，发送端在 Quinn BBR 确认收包时统计字节，取最近四个完整的 25 ms 窗口，至少三个窗口有数据且总量达到 4096 字节。当前采样至少发出 32 包，丢包计数占发送量 10% 至 100%，排队增加至少 15 ms，且确认速率同时低于媒体写入速率、损失修正后的发送速率和目标码率的三分之一时，可直接按严重过载降档，保留 500 ms 冷却。严重丢包后，连续两个至少发送 16 包且无新增丢包的窗口可以清除旧的高丢包估计。TCP 和缺少确认样本的连接沿用常规判断。
- 新一轮拥塞会清空旧的容量样本。恢复期用最近 3 秒内至多三次未限速的自然发送测量中至少两次支持的速率约束回升。同一帧的 Pong 和接收端报告只算一次。样本不足时只在前 4 秒参考拥塞时的排空速率。升档目标留出 18% 的头部和纠错空间。达到上限后继续用自然突发探测，确认带宽增加即可恢复升档。上限过低不会在升档时反向降档。
- 蜂窝与个人热点（`NetworkProfile::Cellular`）仅在切入时施加安全的初始探测码率（防止切网瞬间灌爆窄链路），网络健康时允许在 5G 下自由向上探测至会话上限；仅低数据模式（`NetworkProfile::Constrained`）强制维持 2 Mbps 节流上限。
- 交互感知动态平衡：静态阅读与局部更新时优先死守最高离散分辨率档位，并通过 VRR 降低无效刷新、集中每帧比特保证文字锐利；连续拖拽、滚动、手势或大面积运动时即时释放帧间预测动态帧率上限（必要时平滑切换离散档位以保障 30–60+ fps 跟手度），运动停稳约 200ms 后自动补发低 QP（`QP=20`）锐化 P 帧恢复文字清晰度。
- 两阶段快升与吞吐有界快降：常规写阻塞时结合已排空媒体吞吐执行有界引导降档（单步最多降 50%，有实测吞吐支撑的严重阻塞按 1s 周期快速收敛至真实容量且不过度下探）；链路恢复且存在真实活跃流量、低排队延迟与零丢包时，第一阶段按 1.25s 周期快速回升至拥塞前高水位或 BBR 安全容量（`1.5x–2.0x`），第二阶段按排队延迟梯度执行积极探测（`+35%`）或温和巡航（`+15%`）。静态画面仅依赖 1s 低频探测时保持 5s / `+25%` 的保守恢复节奏。
- H.264 在双方协商、恢复、切换显示模式及编码回退时，按 Level 5.2 每秒 2,073,600 个宏块的预算限制帧率。宽高分别向上取整到 16 像素，3840×2160 最高 60 fps，2560×1440 最高 144 fps。客户端也在回复中约束旧主机的高刷提议。
- 动态档位下，编码持续超预算或解码耗时超过 `max(8ms, 1.5 × 帧间隔)` 时，先把帧率上限降到当前的 70%，降至 15 fps 后仍过载才逐级降低分辨率。仅有编解码压力时保留码率预算。持续丢包、平滑抖动、发送阻塞或接收端拥塞提示则另行限制网络预算。通常累计 1s 压力后调整，两次调档至少间隔 2s，持续写阻塞可提前触发首次降档。
- 接收端按相邻帧时间戳差估计同步解码阻塞。在连续至少四帧且累计落后 180ms 后，成功排入关键帧请求才跳过依赖旧参考帧的视频，直到下一张关键帧。每次主动追帧至少间隔 2s。静态刷新、采集重启与网络等待会中断累计。
- H.264/HEVC 支持时设置 `MaxAllowedFrameQP=28`，AV1 quantizer 上限 100。量化上限导致的持续跳帧计入压力。
- 连续 5s 丢包 <0.5%、抖动 <10ms 且解码/发送健康后，码率 ×1.25，逐步恢复帧率与分辨率。无新证据、失效样本或调度长暂停中断健康/压力累计。高 RTT 或静态画面低吞吐不单独触发降档。
- 分辨率变化必须重建编码器并发送带 `KEYFRAME | CONFIG_CHANGED` 的独立可解码帧。接收端沿用原会话/媒体流并重建解码器，通过有序 `FrameGeometry` 确认正在显示的尺寸，避免输入坐标错位。

预算与量化上限是工程保护，不等同于任意字体/内容的可读性证明。实测边界、弱网首帧代价见 [清晰度报告](../validation/readable-quality-2026-09-20.md)。

### 6.5 时间戳与音画同步
- 各流 pts 为**发送端单调时钟**；握手时双端交换 `clock_base_us`（各自 boot-time 基准）仅供诊断，不做墙钟同步。
- 音画对齐在接收端：以视频最新渲染 pts 为参考轴，音频抖动缓冲动态伸缩（±5% 重采样微调，rubato）把偏差拉回 ±40ms 内。

## 7. 异常与恢复

### 7.1 丢包语义与恢复（按流类型）

QUIC 可靠流在流内有序重传。Datagram 允许丢失和乱序，接收端优先通过 XOR 在本地恢复，必要时按以下规则申请一次选择性补发。

- 顺序到达的帧立即交给解码器。有参考帧缺口时，结合 RTT 和近期乱序晚到时间等待 8 至 30 ms，最多缓存 8 帧。遇到更新的关键帧可直接切换参考链。
- 仅当双方同时声明 `VIDEO_DATAGRAM` 和 `VIDEO_REPAIR` 且使用 QUIC，RTT 不超过 38 ms 时，接收端可为当前缺失的下一帧请求补发。先给乱序和校验片留出时间，再按 `missing` 位图请求 1 至 4 个数据分片，第 i 位表示原始分片 i。整帧未到时无分片信息，直接沿用缺口恢复。补发等待上限为首片到达后 45 ms，剩余时间不足一次往返加余量时放弃。
- 主机仅缓存最近至多 8 帧、512 KiB 的原始数据分片，只响应 100 ms 内的帧，每帧最多一次，两次补发至少相隔 8 ms。发送队列超过 4 KiB、掩码越界或时间不足均忽略。补发使用原始 Datagram，入队最多等 2 ms。TCP 依赖自身可靠传输，不发 XOR 校验片和补发请求。
- 缺口到期时丢弃依赖旧参考的增量帧，按 200 ms 最小间隔请求关键帧。两项扩展分别协商，旧端都不支持时沿用 XOR 和关键帧恢复。

双方协商 `INPUT_COPY` 且会话允许输入时，控制端可通过同一条 QUIC 连接额外发送一次键盘事件、鼠标按钮事件或已协商的手柄报告副本。所有事件仍经原有可靠流发送。TCP、旧端以及未授权输入的接收端只处理原有通道。

手柄报告单独处理。Datagram 队列不超过 4 KiB 时，在开始可靠写入时立即尝试发送一个副本。下述 RTT、等待和批量发送策略仅适用于键盘及鼠标按钮。

- 最小 RTT 至少 120 ms，或当前 RTT 至少 25 ms 且最近 3 秒观察到丢包，才启用副本。可靠写入成功后，后台任务等待至少 5 ms 再尝试提交副本。每 25 ms 最多一包，最多等待入队 2 ms。事件积压超过 25 ms 或 Datagram 队列超过 4 KiB 时放弃副本。
- Datagram 为 `[0x04][u64 首序号，大端][1 至 8 个连续的完整控制帧]`，总长最多 384 字节。序号从每次会话协商结束后的 1 开始，合并移动事件后按实际控制流顺序递增。Ping、Pong、StatsReport、VideoDelivery 和 VideoRepair 不计数。独立剪贴板流也不参与计数。其余控制帧，包括未知控制帧，都占一个序号。
- 接收端只提前派发与已交付前缀连续的副本，最多保留 32 个待确认事件。副本不能跳过移动、画面几何变更等前序消息。原件随后到达时逐个核对并去重，内容冲突则终止会话。提前派发和普通输入共用权限、限流、自动化接管及断开后的松键清理逻辑。

| 流 | 丢包后果 | 处理机制 |
| --- | --- | --- |
| Control (bidi) | 丢包需要可靠重传，仍会增加延迟 | 最高流优先级；收发独立推进，发送阻塞不挡输入接收；只合并相邻同语义鼠标移动，保留按下、松开和坐标几何的顺序。会话终止时释放所持按键/按钮 |
| Video uni-stream | 重传期间后续帧被队头阻塞，到达时已"过时" | ① 发送端 **drop-before-send**：写缓冲积压 >2 帧（≈33ms@60fps）即丢弃待发的非关键帧、>8 帧触发降档——过期帧根本不进流；② 接收端检测**卡顿**（decode 队列空转后突发积压 / 帧到达间隔抖动超阈值）→ 发 `KeyframeRequest`，host 立刻插 IDR 收敛画质与延迟；③ VT 解码器异常时同样以最近 IDR 重置 |
| Audio uni-stream | 重传后包迟到 | 抖动缓冲按 playout deadline 丢弃 `seq` 已过播放头的包；真缺包走 Opus PLC（解码器内 concealment），并开启 inband FEC 提高连续丢包下的可懂度 |

补充约束：
- **丢包率信号来源**。对 Quinn 的 `path.lost_packets` 和 `path.sent_packets` 差分并平滑，丢包可能在后续窗口才被确认。发送字节来自 `udp_tx.bytes`，与实际媒体写入量和接收端反馈交叉检查。音频序号仅用于缓冲排序统计。
- **IDR 代价**：一次强制 IDR 约增加 100–300kbps 瞬时码率，`KeyframeRequest` 最小间隔在传统有序流模式下限流 500ms，在 `VIDEO_DATAGRAM` 混合实时模式下限流 200ms，防止恶性循环。
- **混合实时 Datagram 模式（`VIDEO_DATAGRAM = 1 << 22`）**：双方协商启用后，delta 帧改走 QUIC Datagram（`STREAM_TYPE_VIDEO_DATAGRAM = 0x03`）配合自适应分组 XOR FEC（单包丢失 0 RTT 恢复），关键帧继续走可经 `RESET_STREAM(1)` 快速替换的 QUIC uni-stream，兼顾高丢包弱网下的零队头阻塞与多包大关键帧的选择性重传可靠性；未声明该扩展的旧端仍走单条可靠 uni-stream。

### 7.2 QUIC 与原生 TLS 1.3 TCP 双载波参数建议
- **QUIC 主路径参数**：`idle_timeout=10s, keep_alive=1.5s, initial_rtt=100ms`（初始 PTO 约 300ms，降低弱网握手首包丢失重传等待；收到首个 ACK 后即按实测 RTT 更新）。控制端对连续 4.0s 有出站 QUIC 探测包而零入站 UDP 包的静默黑洞路径主动触发快速重连，无需苦等 10s 空闲超时。RVP 与原生 QUIC relay 使用 Quinn BBR，保留拥塞控制与 pacing。
- **原生双向 TLS 1.3 TCP 同端口多路复用（`TcpMuxConnection`）**：使用与 QUIC 完全相同的设备身份证书、`ALPN = "RVP/1"` 与双向证书指纹校验，在 9 字节帧头（`[u8 tag][u32 id_or_code][u32 len]`）上实现优先级抢占调度：控制帧、配对帧、心跳 `PING/PONG` 与音频流（`priority >= 0`）在大关键帧每 16 KiB 分块及增量帧每 1.3 KiB 分片边界处零等待抢占发送；TCP 模式下自动关闭冗余 XOR FEC 校验片，同时保留动态 `set_send_window` 媒体发送窗口背压、入核前 45ms 超时过期增量帧主动丢弃与 `STREAM_RESET(VIDEO_STREAM_GOP_RESET)` 关键帧流重置语义。
- **跨协议阶梯竞速与中继双载波回退**：直连建连（含首次连接证书指纹探测确认）默认 `t = 0ms` 发起 QUIC，若 `350ms` 内 QUIC 尚未完成握手或发生非证书类传输失败，则并发发起同端口原生 TLS 1.3 TCP 竞速；自托管 `removent-relay` 同时在同一端口监听 QUIC（UDP）与 TLS 1.3 WebSocket（TCP）并共享房间路由表（支持 QUIC 主机与 WebSocket 客户端跨载波桥接互通），当 QUIC 中继在 `400ms` 内受阻时自动回退至严格校验 `server_fingerprint` 的 TLS 1.3 WebSocket。
- **增量帧发送节奏**。广域网按估计速率安排视频分片，允许 3.5 ms 突发余量。未发送队列目标取约 10 ms 的数据量，限制在 4 至 96 KiB，估计不足时使用 32 KiB。局域网跳过应用层节奏控制。排队和发送共享每帧 45 ms 的期限，数据齐全时可放弃余下校验片，数据未发完则等待新关键帧。TCP 在支持的平台上尝试将 `TCP_NOTSENT_LOWAT` 设为 16 KiB，作为可写唤醒提示。
- **流优先级与缓冲边界**：控制流优先级 `10`，音频 `0`，视频 `-10`，剪贴板 `-20`。初始发送内存预算 512 KiB；被控端根据已选码率 × 基础 RTT + 32 KiB 调整为 64 KiB 至 2 MiB，不使用排队膨胀后的 RTT。内层 RVP QUIC 连接启用 RFC 9221 Datagram（接收缓冲 512 KiB、发送缓冲 256 KiB）。可靠视频流按 4 KiB 粒度写入，每 16 KiB 让出一次异步调度，兼顾 Quinn 重传块粒度与 4K 高刷场景的低调度开销。relay 的外层 DATAGRAM 收发队列各 32 KiB；WebSocket 每方向 16 条消息、单条最多 2056 字节。这些边界降低积压，不消除公网传播、QUIC 重传或 WebSocket/TCP 队头阻塞。实测方法与限制见 [弱网评估](../validation/wan-latency-2026-09-20.md) 和 [增量视频弱网对照](../validation/rvp-transport-2026-12-30.md)。

### 7.3 错误码（Error 消息复用）
`VersionMismatch / Unauthorized / Busy / DisplayGone / PermissionLost / Internal`——UI 必须为每个码准备人话文案。

### 7.4 快速恢复与运营商 UDP QoS 热切流
断线或载波切换时 client 用 `resume_token` 重连：跳过配对与准入。`RESUME_WINDOW_SECS = 60`（60s）有效窗口从**会话结束**（最后一次见到该 peer）起算，活跃会话期间恢复条目始终保持有效而不提前过期。
- **两阶段幂等令牌轮换**：每次恢复签发新 token 时，仅当客户端通过握手后的真实会话控制流量证明已收到新 token 后才提交该代轮换；若重连在弱网握手途中反复中断，客户端持有的上一代有效 token 持续保留不被提前作废；提交后的上一代 token 仍按单次容错语义保留一次，防止轮换尾包丢失导致失联。
- **同身份有效令牌秒级抢占半开旧会话**：切网（如 Wi-Fi 切 5G、NAT 重绑定或从退化的 QUIC 热切至同端口 TCP）后，若被控端旧连接尚未达到 10s `idle_timeout` 而同一认证证书（`peer_fp`）携带当前会话的有效 `resume_token` 重连到达，被控端立即取消并清理旧半开会话、释放按键持有状态并无缝接管至新连接，无需返回 `Busy` 等待旧连接超时；未携带有效恢复令牌的新连接或其他设备连接仍立即返回 `Busy`。
- **运营商 UDP QoS 实时退化检测与无感切 TCP**：活跃 QUIC 会话若连续 4 个 1s 窗口观测到严重上行 QUIC 丢包（`>= 12%`）或下行 FEC 仍无法恢复的参考链断帧限速（未恢复断帧占比 `>= 15%`），或连续发生两次静默 UDP 黑洞中断，控制端将自动标记 `prefer_tcp` 并主动关闭退化的 QUIC 连接，在 `0ms` 退避下携带 `resume_token` 直接通过同端口原生 TLS 1.3 TCP（或中继 TLS 1.3 WebSocket）在 1 RTT 内无感接管会话。

## 8. 版本演进纪律

1. `PROTO_VERSION` 递增当且仅当不兼容：删除/改变既有字段语义、必填项新增。
2. 枚举只追加变体；新增消息走未占用编号段；接收端遇到未知变体必须**跳过而非报错**（len 前缀天然支持）。
3. 媒体二进制头保留 `flags` 扩展位；codec_id 预留 AV1。
4. 发布流程中 `latest.json` 附带 `min_compatible_proto`，升级器据此提示两端需同升的场景。


## Computer Use 扩展（AUT1）

双方实现 `feature_bits::AUTOMATION`（bit 10）时，控制端可以在已认证、准入并完成协商的 RVP 连接中打开自动化 bidi 流。单个流包含一个请求和一个响应，优先级低于控制流，不改变现有 postcard 枚举布局。唯一 bidi 接收器分流 `CLP1` 与 `AUT1`，并限制并发头部读取数量及期限。

请求：四字节 ASCII `AUT1`，随后是 UTF-8 JSON `Request { version: 1, operation_id, command, control_revision? }`，以流 FIN 结束。响应：JSON `Response { version: 1, operation_id, result: { Ok: value } | { Err: { code, message } } }`，以 FIN 结束。请求最大 128 KiB，响应最大 24 MiB。具体类型和参数上限以 `packages/proto/src/automation.rs` 为准。未知字段、版本或无效参数不能派发到执行器。

`AUTOMATION_HANDOVER`（bit 11）另行声明控制权切换能力，支持 `control_status`、`resume_control { revision }` 和可选的 `control_revision`。连接旧 host 时省略该字段，并在本地拒绝其不支持的控制权请求。所有 revision 为 JavaScript 可精确表示的非负整数。host 初始 revision 为 0；旧请求缺省为 0，首次接管后必须显式恢复并使用新 revision 才能继续变更。MCP 客户端只在自己的 `resume_control` 成功后更新缓存，不因状态查询而自动取得新控制权。

bit 10 只表示协议实现。被控端还必须确认认证证书在 `automation_allowed_peers` 中、会话获得 input 授权且不是登录窗口服务。此授权独立于旧 input/clipboard 能力，默认关闭。主机设置变更走现有 daemon reload，撤销授权会终止旧会话。macOS 权限在执行时重新检查。

执行器按会话串行运行，等待队列最多 4 个。每会话最多记录 4096 个变更操作，期间不驱逐去重结果；同 ID 同内容返回原结果，不同内容返回 `operation_conflict`。达到上限返回 `session_limit`，不能静默重放。客户端传输超时报告 `outcome_unknown`，不会自动重连或补发。取消通过 QUIC STOP_SENDING、连接关闭及被控端 cancellation token 传播。原生系统调用可能无法立即终止，因此最多保留一个原生工作线程；它仍在停止时新会话不能再分配工作线程。

RVP viewer 的有效键鼠/滚动输入在注入前递增 revision、暂停自动化并取消活动变更。host 等待执行器结束输入释放；超过 2 秒关闭会话，不继续派发人工输入。接管 guard 保持到人工输入实际派发结束，避免慢速释放期间的恢复请求抢先执行。`control_status` 绕过普通动作队列，返回 `mode`、`revision`、`active_operation`、`input_held`、`input_pending` 和 `can_resume`。恢复要求调用者持有当前 revision、没有活动原生变更、待派发或未释放的人工输入，并且最后一次人工输入派发结束后至少经过 500ms；恢复成功再次递增 revision。排队请求还校验入队时的 revision，迟到的请求校验携带的 revision，避免旧动作跨过接管与恢复执行。暂停不阻止读取，但读取期间 revision 改变会丢弃该观察。每次 revision 改变都会作废坐标观察和 AX 引用。被控端的本地输入接管见下文。

去重键绑定 operation ID 与 command，不包含控制 revision；重试同一操作只取原结果。被取消、接管打断或拒绝的变更同样记入去重表。接管的执行取消令牌是 RPC 令牌的子令牌，允许原 RPC 返回 `control_changed`，而不是因人工接管静默断流。该结果不能保证接管前的输入或已经进入系统的 AX 调用没有产生效果。

`executed` / `native_api_returned` 只表示原生 API 调用完成，不等于应用业务动作成功。图像或树观察必须单独验证结果。截图启动新的 ScreenCaptureKit 流，不使用动作前的视频缓存；返回的 observation 保存图像像素与显示器 points 的映射，保留最近 8 个且 60 秒过期。显示器布局改变会使其失效。AX 引用包含随机会话范围，绑定进程实例，并在新快照或 60 秒后失效。

### 被控端本地输入接管

原生执行器只在获准的用户会话中创建 Session 级只读事件 tap，监视普通键鼠和滚动；不拦截、延迟或重放物理事件。自有输入按进程内随机 user-data 标记与来源 PID 识别并排除，其他未标记的本地输入（包括其他自动化）会递增控制 revision、暂停并取消 agent。来源标记不是认证机制。该监听只保留有界的按键/按钮持有位，不读取字符，不保存事件历史。

`control_status` 增加 `viewer_input_held`、`local_input_held`、`last_input_source`（viewer/local/monitor）和 `local_input_monitor { state, reason }`。两类持有状态独立，`input_held` 为两者的或。本地监听器调用独立同步入口取消活动变更，不经过原生动作队列；坐标与 AX 引用仍随 revision 失效。清理 agent 输入时保留已观察到的本地同键、同按钮及修饰键持有状态，Unicode 取消仍发送带原字符的匹配 key-up。

CGEventTapCreate 可能静默移除未获许可的事件位，因此启动时通过前后 tap 清单识别本进程新建的唯一监听，校验完整事件掩码；清单不完整或身份不唯一时不报告 ready。使用同一个 tap 保持键鼠事件顺序。监听就绪前、权限不足、安全输入启用、tap 被禁用或心跳中断时，不允许原生变更或恢复。初始持有状态来自物理 HID 状态采样；已有持有状态会暂停自动化。监听启动期限为 2 秒，运行检查周期为 100ms，心跳有效期为 500ms；延迟恢复的线程和心跳也不能跨过监听空档重新标记 ready。运行故障会取消活动变更，状态和允许的只读观察仍可用。解决原因后必须重连以重新采样；这些周期不承诺硬实时响应。

监听线程和原生动作线程共享同一原生会话名额，任一未退出时不能重复创建新的原生会话。会话取消或工作线程退出会停止事件监听与 watchdog；OS 回调只在自己的 run loop 上执行，退出前注销 tap。被控端的真实物理事件已由系统派发，因此不能像 RVP viewer 那样等待 agent 释放后才派发，也不能撤回已进入系统的 AX 调用。当前监听不覆盖系统媒体键等非普通键鼠事件。

事件 tap 的位置、只读选项、权限掩码及生命周期遵循 [Apple CGEventTapCreate 文档](https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate(tap:place:options:eventsofinterest:callback:userinfo:))；代码只做权限预检，不触发授权提示。

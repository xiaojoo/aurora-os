# ADR-385：KEXINIT 算法协商 —— SSH 协议层的最后一块

状态：**提议**（2026-12-07）
关联：ADR-381（wire/kex）、ADR-382（cipher）、ADR-383（kdf/auth/channel）、ADR-384（H）；
`crates/host-ssh`。

> 写作纪律：每条结论标【实测】。规格逐条引自 RFC 4253 §7.1 原文。

## 1 KEXINIT 是协议层的最后一块

ADR-384 §5 未决 3 记着「`KEXINIT` 报文本身没做（算法协商）」。
没有它，`I_C`/`I_S`（exchange hash 的第 3、4 个字段）**没有真实来源** ——
ADR-384 的判据里用的是合成值。

补上它之后：`KEXINIT` → `H` → KDF 的链路就有真实输入了。

## 2 报文形状（RFC 4253 §7.1 原文）

```text
byte         SSH_MSG_KEXINIT (20)
byte[16]     cookie (random bytes)
name-list    kex_algorithms
name-list    server_host_key_algorithms
name-list    encryption_algorithms_client_to_server
name-list    encryption_algorithms_server_to_client
name-list    mac_algorithms_client_to_server
name-list    mac_algorithms_server_to_client
name-list    compression_algorithms_client_to_server
name-list    compression_algorithms_server_to_client
name-list    languages_client_to_server
name-list    languages_server_to_client
boolean      first_kex_packet_follows
uint32       0 (reserved)
```

`name-list` 是「4 字节长度 + 逗号分隔的名字」（RFC 4251 §5）。

## 3 **协商规则**（三个不同的算法，规则不同）

| 算法 | 规则 |
|---|---|
| `kex_algorithms` | **先按猜测**（双方首项相同则用它），否则按客户端顺序找第一个服务端也支持的 |
| 其余（cipher / mac / compression） | **客户端顺序找第一个服务端也支持的** |

**这个差别容易漏**：KEX 有「猜测」机制（`first_kex_packet_follows`），其余没有。

## 4 本 crate 支持的算法（刻意收窄）

| 类别 | 只支持 |
|---|---|
| kex | `curve25519-sha256` |
| host key | `ssh-ed25519` |
| cipher | `chacha20-poly1305@openssh.com` |
| mac | 空（chacha20-poly1305 是 AEAD，不需要单独 MAC） |
| compression | `none` |

**收窄是有意的**：每种算法都对应一条已实现的判据（ADR-381..384）。
多支持一种就要多一组判据，而本仓库的纪律是「每条都要能咬」。

## 5 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| K1 | `KEXINIT` 编码后第 1 字节是 20，后 16 字节是 cookie | 报文号错 ⇒ 红 |
| K2 | 10 个 `name-list` 的位置正确、逗号分隔 | 少一个 list ⇒ 解析错位 ⇒ 红 |
| K3 | 编解码往返：10 个列表内容一致 | 某列表被截断 ⇒ 红 |
| K4 | `reserved` 字段必须是 0 | 写非 0 ⇒ 红 |
| K5 | **协商：客户端顺序优先** | 用服务端顺序 ⇒ 红 |
| K6 | **协商：无交集 ⇒ 失败**（不是静默取第一个） | 静默取 ⇒ 红 |
| K7 | **`kex` 有猜测机制：首项相同则用首项** | 忽略猜测 ⇒ 红 |
| K8 | `I_C`/`I_S` 能喂进 `exchange_hash`（与 ADR-384 串起来） | 编出的报文喂不进去 ⇒ 红 |

**K5/K6/K7 是协商逻辑的核心**，K8 是端到端串联。

## 6 未决

1. **仍然没有真的连过 OpenSSH** —— 缺 TCP 接线与完整报文序列。
2. **host key 签名没做**（ADR-384 未决 2 继续开着）。
3. **不做算法扩展**：只认 `curve25519-sha256` / `ssh-ed25519` /
   `chacha20-poly1305@openssh.com` / `none`。对端只报别的算法 ⇒ 连接失败（这是正确行为）。
4. 真机 0/51。

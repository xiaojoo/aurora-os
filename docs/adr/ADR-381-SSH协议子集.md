# ADR-381：WP-4 远程管理面 —— SSH 协议子集（使用者裁决 B）

状态：**已采纳**（2026-12-07；使用者裁决：B + 三个 dalek/aead 依赖）
关联：ADR-380（选型裁决请求，本文是它的答复）；《服务器版完整化》§7；
`crates/host-ssh`（新）。

> 写作纪律：每条结论标【实测】。

## 1 裁决

使用者 2026-12-07 裁决：**方案 B（SSH 协议子集）**，
允许新增密码学产品依赖 `x25519-dalek` + `ed25519-dalek` + `chacha20poly1305`。

ADR-380 提的三件事都有答案了：

| 问题 | 裁决 |
|---|---|
| 选 A / B / C | **B** |
| 是否允许新增密码学依赖 | **允许**（三个） |
| C 的第二台仪器怎么办 | 不适用（选了 B） |

## 2 依赖（实测能拉下来）

【实测】`cargo build -p host-ssh` 成功，拉下 11 个传递依赖：

```text
block-buffer / cipher / aead / ed25519 / inout / signature / poly1305
chacha20poly1305 / curve25519-dalek-derive / opaque-debug / universal-hash / generic-array
```

**全部纯 Rust，无 C 依赖** —— 符合 AGENTS.md 的「不为引入 C 而引入 C」。

## 3 crate 边界

`host-ssh` **只做协议逻辑**：报文编解码、KEX 状态机、认证状态机。
不做 socket、不做线程、不做文件系统。

理由：这样它既能被宿主机 `cargo test` 跑（**第二台仪器**），
也能被将来的用户态 SSH 服务用（`no_std` 友好，`#![forbid(unsafe_code)]`）。

## 4 本片交付范围

| 模块 | 内容 | 状态 |
|---|---|---|
| `wire` | 报文编解码（长度前缀 + 填充，RFC 4251 §5/§6） | ✅ 本片 |
| `kex` | curve25519-sha256（RFC 8731） | ✅ 本片 |
| `auth` | Ed25519 公钥认证（RFC 4252） | ⏸ 下一片 |
| `channel` | 会话通道（RFC 4254） | ⏸ 下一片 |
| 传输加密 | chacha20poly1305（RFC 4253 §6.3） | ⏸ 下一片 |

## 5 为什么 KEX 只做一种算法

`curve25519-sha256`。**不做** `diffie-hellman-group*`（大素数，慢且实现复杂）
也不做 `ecdh-sha2-nistp256`（要另一条曲线）。

**为什么这样够**：OpenSSH 8.0+ 默认首选就是 `curve25519-sha256`。
只支持一种算法时协商会退到它 —— 而它本来就是首选，**不会降级**。

## 6 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| N1 | `encode` 的输出 `(4 + packet_length) % 8 == 0` | 不填充到 8 对齐 ⇒ 红 |
| N2 | `padding >= 4` | 填 0 字节 ⇒ 红 |
| N3 | `encode` → `decode` 往返得到原 payload | 差一字节 ⇒ 红 |
| N4 | 超过 `MAX_PACKET` 拒绝 | 放行 ⇒ 红 |
| N5 | `padding < 4` 的报文被拒 | 放行 ⇒ 红 |
| N6 | `put_string` / `get_string` 往返一致 | 长度字段错 ⇒ 红 |
| N7 | KEX 双方算出**同一个**共享秘密 | 一方用错私钥 ⇒ 红 |
| N8 | 全零公钥（低阶点）被拒（RFC 7748 §6.1） | 放行 ⇒ 红 |

**N7 是核心**：两方各自 `new` → 交换公钥 → `accept` → `shared_secret`，两边必须相等。

## 7 未决

1. **`auth`/`channel`/传输加密没做** —— 本片只到 KEX。
2. **没有真的连过 OpenSSH** —— 本片只证「原语与线格式对」，
   要证「OpenSSH 能连」还需要 TCP 接线 + 完整报文序列，那是下一片。
3. **CSPRNG 未接**：`Kex::new` 收调用方给的 32 字节，本 crate 不做 RNG。
   内核侧接 `rand.rs`、宿主机侧接 `getrandom` —— 那是调用方的事。
4. 真机 0/51。

# ADR-383：WP-4 第三片 —— KDF、认证与会话通道

状态：**提议**（2026-12-07）
关联：ADR-381（wire + kex）、ADR-382（cipher）；`crates/host-ssh`。

> 写作纪律：每条结论标【实测】。

## 1 三块要补的缺口（ADR-382 §6 自己列的）

| 缺口 | 本片 |
|---|---|
| KDF 没做 | `kdf` 模块：RFC 4253 §7.2 的密钥派生 |
| `auth` 没做 | `auth` 模块：Ed25519 验签 + `USERAUTH` 报文 |
| `channel` 没做 | `channel` 模块：RFC 4254 的报文类型与常量 |

## 2 KDF（RFC 4253 §7.2）

【实测】原文：

```text
K1 = HASH(K || H || X || session_id)   (X 是 "A".."F")
K2 = HASH(K || H || K1)
K3 = HASH(K || H || K1 || K2)
key = K1 || K2 || K3 || ...
```

**两个容易错的点**：

1. **`K` 按 `mpint` 编码**（原文：「Here K is encoded as mpint」）——
   不是裸的 32 字节。`mpint` 是 SSH 的任意精度整数编码：4 字节长度 + 大端字节，
   **最高位为 1 时前面补一个 0x00**。少了这个补零，派生出的密钥全错。
2. **`H` 是原始字节**，不编码。`session_id` 也是原始字节（第一次 KEX 的 `H`）。

六个标签：`A`/`B` 是 IV，`C`/`D` 是加密密钥，`E`/`F` 是完整性密钥。
client→server 用 `A`/`C`/`E`，server→client 用 `B`/`D`/`F`。

## 3 认证（RFC 4252）

只做 **`publickey`** 方法（不做 `password`/`keyboard-interactive`）。

报文序列：

```text
client → SSH_MSG_USERAUTH_REQUEST(50)  method="publickey" has_sig=FALSE
server → SSH_MSG_USERAUTH_PK_OK(60)
client → SSH_MSG_USERAUTH_REQUEST(50)  method="publickey" has_sig=TRUE + signature
server → SSH_MSG_USERAUTH_SUCCESS(52) 或 FAILURE(51)
```

**签名的内容**（RFC 4252 §7）：

```text
string    session identifier
byte      SSH_MSG_USERAUTH_REQUEST (50)
string    user name
string    service name
string    "publickey"
boolean   TRUE
string    public key algorithm name
string    public key blob
```

## 4 会话通道（RFC 4254）

本片只做**报文类型常量与最小编解码**，不做完整的通道状态机（那要等 TCP 接线）。

## 5 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| D1 | `mpint` 编码：最高位为 1 时补 `0x00` | 不补 ⇒ 红 |
| D2 | `mpint` 编码：值为 0 时是**零长度** | 编成 `00 00 00 01 00` ⇒ 红 |
| D3 | 同一输入派生结果**稳定**（同进程两次相同） | 含随机 ⇒ 红 |
| D4 | 六个标签派生出的密钥**两两不同** | 标签被忽略 ⇒ 全相同 ⇒ 红 |
| D5 | 密钥长度超 HASH 输出时**正确扩展**（K2/K3 链） | 只取 K1 ⇒ 后段为 0 ⇒ 红 |
| D6 | Ed25519 验签：正确签名通过、错误签名拒绝 | 恒真 ⇒ 红 |
| D7 | 验签用 `verify_strict`（拒绝弱公钥） | 用 `verify` ⇒ 弱公钥通过 ⇒ 红 |
| D8 | 签名内容按 RFC 4252 §7 的字段顺序拼 | 少一个字段 ⇒ 真签名也失败 ⇒ 红 |

**D1 与 D8 是最容易错的**：前者是编码细节，后者是字段顺序。

## 6 未决

1. **仍然没有真的连过 OpenSSH** —— 缺 TCP 接线与完整报文序列。
2. **`H`（exchange hash）的算法没做** —— 它要按 RFC 4253 §8 对 KEX 的全部报文做 HASH，
   本片只做「给定 K 与 H 的派生」。
3. **`channel` 只做常量与最小编解码**，不做状态机。
4. **不做 `password` 认证**。
5. 真机 0/51。

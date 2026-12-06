# ADR-384：exchange hash（H）—— 让 KDF 真能用

状态：**提议**（2026-12-07）
关联：ADR-383 §6 未决 2（本文补它）、ADR-381（kex）、ADR-382（cipher）；
`crates/host-ssh`。

> 写作纪律：每条结论标【实测】。规格逐条引自 RFC 原文。

## 1 为什么没有 H，KDF 就是死的

ADR-383 的 `kdf::derive` 收 `h` 作为参数，但**没人能算出合法的 `h`**：

```text
K1 = HASH(K || H || X || session_id)
                ^ 这个 H 从哪来？
```

`H` 是 exchange hash，**签名也签它**（RFC 4253 §8：「The signature algorithm MUST be
applied over H」）。没有它，KDF 派生不出正确的密钥，认证也签不出对的东西。

## 2 **curve25519-sha256 的 H 与 DH group 的 H 形状不同**（本文最重要的一条）

【实测】RFC 4253 §8（DH group）的 H：

```text
string V_C, string V_S, string I_C, string I_S, string K_S,
mpint  e, mpint f, mpint K
```

【实测】RFC 8731 §3 说「the structure of the exchange hash are identical to Section 4 of
RFC 5656」；而 RFC 5656 §4 的 H 是：

```text
string V_C, string V_S, string I_C, string I_S, string K_S,
string Q_C, string Q_S, mpint K
```

**差别**：DH group 的 `e`/`f` 是 **mpint**，而 curve25519 的 `Q_C`/`Q_S` 是 **string**。

**为什么这很危险**：X25519 的公钥是 32 字节，最高位**可能是 1**。
若误按 `mpint` 编码，会多补一个 `0x00` 字节 ⇒ 哈希输入变成 33 字节 ⇒
**H 完全不同** ⇒ 派生密钥错 ⇒ 握手失败，而且**看不出是哪一步错的**。

只有 `K`（共享秘密）是 `mpint` —— 它才需要补零规则。

## 3 实现

新增 `kex::exchange_hash(...)`，按 RFC 5656 §4 的顺序拼 8 个字段后 HASH。

同时把 `Kex` 补成能跑的完整流程：

| 步 | 内容 |
|---|---|
| ① | `Kex::new` 生成临时密钥对（已有） |
| ② | 交换 `Q_C`/`Q_S`（已有 `public_bytes` / `accept`） |
| ③ | **算 H**（本片新增） |
| ④ | 用 H 做 `session_id`，喂给 KDF（ADR-383 已有） |

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| H1 | `Q_C`/`Q_S` 按 **string** 编码（32 字节 + 4 长度 = 36） | 按 mpint ⇒ 最高位为 1 时 37 ⇒ 红 |
| H2 | 字段顺序与 RFC 5656 §4 逐字节一致 | 换两个字段 ⇒ 红 |
| H3 | **同一个 K/Q 双方算出同一个 H** | 字段顺序不同 ⇒ 两边不同 ⇒ 红 |
| H4 | `K` 按 **mpint** 编码（最高位为 1 时补零） | 按 string ⇒ 红 |
| H5 | 改任一字段 ⇒ H 变化 | 某字段没进哈希 ⇒ 改了 H 不变 ⇒ 红 |
| H6 | **端到端**：双方 KEX → 算 H → 派生密钥 ⇒ 两边的 `K_1`/`K_2` 相同 | 任一步错 ⇒ 不同 ⇒ 红 |

**H1 与 H4 是本片的核心**：它们分别咬住「Q 用 string」与「K 用 mpint」这两条相反的规则。
**H6 是端到端**：它把 KEX + H + KDF 串起来，是「KDF 真能用」的直接证据。

## 5 未决

1. **仍然没有真的连过 OpenSSH** —— 缺 TCP 接线与 `KEXINIT` 协商（`I_C`/`I_S` 的真实内容）。
   本片的 `I_C`/`I_S` 是调用方给的字节，判据里用合成值。
2. **host key 签名（`K_S` + 服务端签名）没做** —— 本片只算 H，不验服务端签名。
3. **`KEXINIT` 报文本身没做**（算法协商）。
4. 真机 0/51。

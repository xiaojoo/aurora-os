# ADR-439：`Activation` 接进监督者 —— WP-7 §10.2 第三项收口

状态：**已采纳**（2026-12-08；`check 41/41`、`aurora-user-runtime 12/12`）
关联：ADR-405（`Activation` 判定层已实现）、ADR-434（定时任务同形）、WP-7 §10.2。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么（实测）

ADR-405 已经交付了套接字激活的**判定层**：

| 项 | 位置 |
|---|---|
| `Activation { Always, OnConnect }` | `host-svc-unit/src/lib.rs:973` |
| `parse_activation(bytes)` | `:944`（原 `:988`，行号随本片变动）|
| `should_start(act, pending) -> bool` | `:967` |

**判据也齐全**（A1–A5，`host-svc-unit` 里 6 条）。

**但产品路径从未使用它们**：

```
$ grep -r "activation|should_start" user/runtime/src/supervise.rs
  → （空）
```

`supervise.rs` **完全不认识 `Activation`**。于是「按需启动」只是一个**能算但没人用**的判定。

**这与 ADR-434（定时任务）是同一形状**：零件齐备、判据齐全、产品路径没接。

## 2 本片做什么

`Svc` 加 `activation: Activation`；监督循环启动前问 `should_start`：

```rust
if !should_start(svc.activation, pending_conns) {
    // 不启动，保持 Stopped，等下一次轮询
    return;
}
```

`Supervisor::add_activated(unit, activation)` 提供入口。

## 3 **本片不做「真的等连接」**

`pending_conns` 从哪来？本片**由调用方传入**（`Supervisor::tick(pending)`）。

| 前提 | 现状 |
|---|---|
| 内核 socket 层能报「这个端口有几个待 accept」 | ❌ 没有这个查询 |
| 监督者能拿到那个数 | ❌ 依赖上一条 |

**本片诚实的边界**：把「判定点」接进循环，`pending` 由调用方给。
真实 `pending` 需要内核侧新查询 —— 那是下一片，且它不新增 syscall 号（是现有 socket 的查询）。

## 4 判据（能红）

| # | 判据 | 负样本 |
|---|---|---|
| **C1** | **`Always` 服务在 `pending=0` 时**仍启动**（不误伤常驻）| 不启动 ⇒ 红 |
| **C2** | **`OnConnect` 服务在 `pending=0` 时**不启动** | 启动 ⇒ 红 |
| **C3** | **`OnConnect` 服务在 `pending>0` 时**启动** | 不启动 ⇒ 红 |
| C4 | 未声明 `activation` 的服务默认 `Always` | 默认 OnConnect ⇒ 红 |

**C1 与 C2 是一对**：一个防「一刀切按需」，一个证「按需真的生效」。
**只有 C2 没有 C1，把默认改成 OnConnect 也能全绿** —— 那会让所有服务都不起。

## 5 未决

1. **真实 `pending_conns` 查询** —— 需要内核 socket 层新查询（不新增 syscall 号）。
2. **端口所有权移交** —— 父进程 listen、子进程 accept，需要 fd 传递；动 capability 语义，
   **必须先起草 ADR**。
3. 真机 0/51。

## 6 实测结果（本片完成后补记）

### 6.1 正向

```
aurora-user-runtime: 12 passed; 0 failed   （原 8 + 新增 4）
check: 41/41
```

### 6.2 四条判据

| # | 判据 |
|---|---|
| **C1** | **`Always` 在 `pending=0` 时仍启动** |
| **C2** | **`OnConnect` 在 `pending=0` 时不启动** |
| **C3** | **`OnConnect` 在 `pending>0` 时启动** |
| C4 | 未声明 `activation` 的服务默认 `Always` |

**C1 与 C2 是一对**：一个防「一刀切按需」，一个证「按需真的生效」。
**只有 C2 没有 C1，把默认改成 OnConnect 也能全绿** —— 那会让所有服务都不起。

### 6.3 负样本（C2 精确变红）

让 `should_start` 恒为 `true`（忽略激活方式）：

```
test supervise::tests::c2_onconnect_waits_without_pending ... FAILED
test result: FAILED. 11 passed; 1 failed; 0 ignored
```

**只有 C2 变红** —— C1/C3/C4 不受影响。

### 6.4 一个重要的自我纠正（必须记）

本片起初以为「套接字激活完全没实现」，于是直接去加 `listen` 字段与新 `Activation` 枚举
—— **编译报 `Activation` 重复定义**。

查下去发现 **ADR-405 已完整实现了它**：`Activation::{Always, OnConnect}`、
`parse_activation`、`should_start`，判据 A1–A5 齐备。

**我的错在「没先搜仓库就动手」** —— 而且这已经是本会话**第二次**犯同一个错
（ADR-418 当时也是没查就诊断 `cc.snd_una`）。

**真正的缺口是「判定层齐备但产品路径不认识它」**：

```
$ grep -r "activation|should_start" user/runtime/src/supervise.rs
  → （空）
```

**这与 ADR-434（定时任务）是同一形状**：零件齐备、判据齐备、产品路径没接。

### 6.5 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 41/41 | **41/41** |
| `aurora-user-runtime` | 8/8 | **12/12** |
| `host_tests`（基线）| 707 | **711** |
| `should_start` 产品调用 | ❌ 只有测试 | **✅ `start_all_pending` 里** |

### 6.6 未决

1. **真实 `pending_conns` 查询** —— 需要内核 socket 层新查询（不新增 syscall 号）。
2. **端口所有权移交** —— 需 fd 传递，动 capability 语义，**必须先起草 ADR**。
3. 真机 0/51。

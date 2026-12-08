# ADR-647：**`host-ui` 不在 workspace 里** —— 所以§9.2 的前置要求本机验不了

状态：**已采纳（发现记录；代码未改）**（2026-12-09；`check 50/50`）
关联：**ADR-646（§1.5）**、AUI 文档 §9.2。

> 写作纪律：每条结论标【实测】。

## 1 本片想做§9.2 的前置要求

**§9.2 写着：**

> **前置要求**：迁移前先把 main.rs:3 的 crate 级 allow 拆成模块级，
> 否则新 crate 会继承一个“lints 全部关闭”的起点。

**实测：`main.rs:3` 确实有那一行。**

```rust
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
```

### 1.1 它掩盖了多少东西【实测】

```
editor.rs  unwrap 1
files.rs   unwrap 8
mail.rs    expect 1
maps.rs    expect 1
合计 11 处
```

**只有 4 个文件用了它们 —— 所以拆成模块级是可行的。**

## 2 **但我无法验证那个拆分**【实测】

**试着删掉那一行后构建：**

```
$ cargo build -p host-ui
error: package ID specification `host-ui` did not match any packages

$ cargo build --manifest-path crates/host-ui/Cargo.toml
error: current package believes it’s in a workspace when it’s not
```

### 2.1 根因

```toml
# Cargo.toml:3  members = [...]
#   里面有 11 个 aui-* crate，**但没有 host-ui**

# crates/host-ui/Cargo.toml
[lints]
workspace = true      # **它声称继承 workspace，却不在 members 里**
```

**那是一个矛盾：它声称属于一个它不在里面的 workspace。**

## 3 **按纪律回退**

**我把那行 `allow` 改回去了 —— 因为一个无法构建验证的修改不能当交付。**

**而且过程中我制造了一个重复行（第 3 行与第 5 行都是 allow），已修。**

```
$ git diff --stat crates/host-ui/src/main.rs
（空）—— 已恢复原状
```

## 4 读数

```
check: 50/50
本片净交付: 0 行代码
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **§9.2 前置要求确实未满足** | ✅ **已实测（main.rs:3）** |
| **它掩盖了 11 处** | ✅ **已实测** |
| **`host-ui` 不在 workspace members 里** | ✅ **已实测** |
| **本机无法构建验证 host-ui** | ✅ **已实测** |
| **代码已回退** | ✅ **已实测（git diff 为空）** |
| **本片净交付** | **0 行** |

## 6 **一个必须说清楚的事**

**本片没有交付代码，但它发现了一个阻挡§9.2 的硬事实。**

| 层次 | 状态 |
|---|---|
| §9.2 要求什么 | ✅ **已知** |
| **为什么现在做不了** | ✅ **已实测（host-ui 不在 workspace）** |

## 7 一个方法论

**「代码改动」与「可验证的代码改动」是两件事。**

| 前提 | 本片 |
|---|---|
| 能构建 | ❌ **host-ui 不在 workspace** |
| 能测试 | ❌ **同上** |
| **能 grep** | ✅ **所以只能「数」，不能「改」** |

**而本会话已经因「改了无法验证的东西」回退过两次（ADR-614、ADR-629）。**

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **把 `crates/host-ui` 加进 workspace members** | 那样才能构建与测试它 |
| 2 | 然后才能做 §9.2 的 crate 级→模块级拆分 | 否则改了不知道对不对 |
| 3 | 之后才能做 §9.1 的第一次真实迁移 | §9.2 是它的前提 |

**第 1 条属于「改 crate 结构」—— 按 AGENTS.md 要停下来问。**

## 9 未决

1. **`host-ui` 不在 workspace members**（需决策）。
2. **§9.2 前置要求未满足**。
3. **§9.1 第一次迁移未开展**。
4. **`aui-logic` crate 不存在**（§9.1 建议建它，但那是拆 crate）。
5. **`ExecStats.pixels` 恒为 0**（ADR-639 未修）。
6. **三棵树进真用户程序未完成**（ADR-632）。
7. **§4.9 T0–T6 未开展**。
8. **`t_elf_load_run` / `t_heapprobe_heap` FAIL**（既有）。
9. **Alt-Tab 仍未接**。
10. 真机 0/51。

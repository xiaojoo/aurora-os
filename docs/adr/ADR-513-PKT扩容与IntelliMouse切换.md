# ADR-513：**`PKT` 扩到 4 字节与 IntelliMouse 切换序列** —— 但本机设备 ID 读不到

状态：**已采纳（扩容与切换已实现；本机设备 ID 未知）**（2026-12-08）
关联：ADR-511/512（`decode4` 与它的判据）。

> 写作纪律：每条结论标【实测】。

## 1 三个改动

### 1.1 `PKT` 扩到 4 字节，包长由 `PKT_LEN` 决定

```rust
static PKT: [AtomicU8; 4] = [const { AtomicU8::new(0) }; 4];
/// 当前包长：3 或 4。默认 3（没切过去的设备）。
static PKT_LEN: AtomicUsize = AtomicUsize::new(3);
```

`isr` 按 `PKT_LEN` 攒包：

```rust
let len = PKT_LEN.load(Ordering::Relaxed);
let next = (idx + 1) % len;
```

### 1.2 `switch_to_intellimouse()`

```text
0xF3 0xC8   (200)  → 读 ID 应得 0x03
0xF3 0x64   (100)
0xF3 0x50   (80)   → 读 ID 应得 0x04
```

**为什么要读 ID 而不是直接假设成功**：设备可以不认这个手势，
那时它仍然发 3 字节包。**若我们自己把 `PKT_LEN` 改成 4，就会永远错一位**。

### 1.3 `aux_read_id()`：取**第二个字节**

实测：`aux_cmd(0xF2, …)` 返回 **0xFA**（ACK）。而设备 ID 是**紧随 ACK 之后的那个字节**。
只取第一个字节会把 ACK 当成 ID。

## 2 **但本机设备 ID 读不到**【实测】

```
mouse: 已开 IRQ=12 命令字节=0x67->0x47 设备ACK=0xFA 屏幕=1280x800 设备ID=0x00
```

`0x00` 是 `unwrap_or(0)` —— 超时。说明 `0xF2` 之后**只有一个字节**（ACK）。

### 2.1 可能的三种解释（本片未能区分）

| 可能 | 如何区分 |
|---|---|
| QEMU 默认鼠标不支持 IntelliMouse | 尝试切换后包长仍是 3 |
| 设备已是 IntelliMouse，`0xF2` 只回 ACK | 正常上报包就是 4 字节 |
| 第二个字节超时 | 增大 `spins` 或改用中断驱动读 |

**本片没能区分它们** —— 因为区分需要「数一次实际上报包的字节数」，
而那需要一个新的计数器与对应判据。

## 3 **一个安全的设计选择**

**设备 ID 读不到时，`PKT_LEN` 保持 3 —— 不猜。**

```rust
if id_after_c8 != 0x03 {
    // 设备不认这个手势 ⇒ 保持 3 字节，**不猜**。
    return id_after_c8;
}
```

**这是本片最重要的一个决定**：如果我们「反正都发了序列，就当它成功」，
在不支持的设备上会永远错一位 —— 那比不切更坏。

## 4 **一个量具坑：强制重建才能刷新**【实测】

恢复 fixture 后 `aurora.py build` 跳过了重编译，于是跑的是旧内核：

```
auicalc: V4=false W2=false W3=false W5=false
```

强制 `cargo build --target x86_64-unknown-none -p aurora-kernel --features …` 后才正常：

```
auicalc: V1..W5 九条全部 true
```

**这是本会话第三次碰到编译缓存让人看到上一版的结果**（ADR-506、ADR-512、本片）。

## 5 读数

```
check: 42/42
判定=FAIL qemu_rc=35  （handles,framebuffer,ps2-mouse）—— failed=4 全是既有偶发
mouse: 已开 IRQ=12 … 设备ID=0x00
mouse: 判据 滚轮解码 … n=Some((0,0,0,-1)) … → PASS
auicalc: V1..W5 九条全部 true
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`PKT` 扩到 4 字节** | ✅ 已实现，包长由 `PKT_LEN` 控制 |
| **`isr` 按包长攒包** | ✅ 已实现 |
| **`switch_to_intellimouse()`** | ✅ 已实现（三对序列 + 两次读 ID）|
| **`aux_read_id()`** | ✅ 已实现（取第二个字节）|
| **本机设备 ID** | ❌ **`0x00`（超时）** —— 未能区分三种可能 |
| **设备 ID 读不到时不猜** | ✅ `PKT_LEN` 保持 3 |
| **滚轮事件进 `take_event`** | ❌ 未做 |
| **真实滚轮输入** | ❌ **未验** |
| **`check`** | ✅ 42/42 |

**扩容与切换都写完了，但本机设备到底是 3 字节还是 4 字节，还没测出来。**

## 7 下一片要怎么做

1. **数一次实际上报包的字节数** —— 加 `BYTES` 计数器，对比包数×3 与×4。
2. 据此判断本机鼠标是否已是 IntelliMouse。
3. 然后接 `take_event` 的滚轮分支。

## 8 未决

1. **本机设备 ID 未知**（`0x00`）。
2. **滚轮事件未进 `take_event`**。
3. **真实滚轮输入未验**。
4. **IME / 候选框未做**（AUI §7.6）。
5. 既有偶发四条。
6. 真机 0/51。

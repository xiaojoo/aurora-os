# ADR-367：scroll_up 的独立判据 —— 三道闸各有各的证人

状态：**已采纳**（2026-12-06；QEMU 正向 `364764f5e055` 全绿、负样本 `354c5dc9660f` 精确红）
关联：ADR-366（本文补它 §6 未决 1）、ADR-355（互斥红线的原始判据）；
`kernel/src/ktests/display/mod.rs`、`kernel/src/display/fbcon.rs`。

> 写作纪律：每条结论标【实测】。

## 1 补的是哪个缺口

ADR-366 §6 未决 1 如实写过：`scroll_up` 也有同一道闸（`fbcon.rs:4716`），
但它**没有独立判据**，今天靠 `print_line`/`put_char` 那两条间接覆盖。

**间接覆盖不是覆盖。** `scroll_up` 的注释自己就写着为什么它需要单独一条：

```rust
// ADR-355 §2.3：图形栈持有显示时不滚动（它会直接搬像素，绕过 put_char）。
```

它**绕过 `put_char`** —— 所以 `put_char` 的判据拦不住它。这是三层闸里唯一不经过 `put_char` 的那道。

## 2 判据

ACQUIRE 期间三个入口各试一次，都必须"没画"；RELEASE 之后都必须恢复：

```rust
let painted      = t.print_line(&f, 1, "D3 ACQUIRE GUARD");  // 必须 0
let put_blocked  = !t.put_char(&f, 0, 3, X);                 // 必须 true
let scroll_blocked = !t.scroll_up(&f);                        // 必须 true
let gated = painted == 0 && put_blocked && scroll_blocked;

let scroll_after = t.scroll_up(&f);   // RELEASE 后必须 true
let resumed = rel_ok && painted_after > 0 && scroll_after && !gfx_owns_display();
```

## 3 实测

正向（ELF `364764f5e055`）：

```text
disp-live: D3 ACQUIRE 期间 print_line=0格 put_char放行=false scroll_up放行=false（三道都必须拦住）；
           D4 RELEASE 后 print_line=159格（必须 >0）
disp-live: D1未持有拒=true ACQUIRE=true D2填色present=true(搬16384B)
           D6小于整帧1/10=true D3闸关=true D4归还后开=true ⇒ true
ktests: total=156 passed=156 failed=0   判定=PASS
```

**负样本（只删 `scroll_up` 的闸，ELF `354c5dc9660f`）**：

```text
disp-live: D3 ACQUIRE 期间 print_line=0格 put_char放行=false scroll_up放行=true（三道都必须拦住）
disp-live: D3闸关=false D4归还后开=false ⇒ false
ktests: total=156 passed=155 failed=1   判定=FAIL
```

**`scroll_up放行=true` 精确点名被删的那一道**，`print_line` 与 `put_char` 两道仍被拦住 ——
说明这条判据**不是靠另外两条兜底**。

还原后同一 ELF 哈希回到 `364764f5e055`、全绿。

## 4 三道闸的判据矩阵

| 闸 | 位置 | 判据 | 删它会不会红 |
|---|---|---|---|
| `print_line` | `fbcon.rs:4642` | `painted == 0` | 会（但 `put_char` 兜底，需配合下一行） |
| `put_char` | `fbcon.rs:3729` | `put_blocked` | **会**（实测 `run-22065`） |
| `scroll_up` | `fbcon.rs:4716` | `scroll_blocked` | **会**（实测本轮） |

**`print_line` 那条是唯一需要"配合"的**：它内部逐字调 `put_char`，所以单删它时 `put_char` 兜底、
`painted` 仍是 0。这不是判据弱，是**实现本身就是双层的** —— 判据只覆盖了外层。
ADR-366 §5 记过这个形状。

## 5 未决

1. D4 的"文本真的重新出现"仍只有内核侧返回值，没有宿主机 PPM 的像素证据。
2. 真机 0/51。

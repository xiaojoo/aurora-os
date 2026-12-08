# ADR-535：**真实扫描码驱动的 GRAB 链已通** —— 把 ISR 剩下的那段也抽出来

状态：**已采纳**（2026-12-08；`check 42/42`、**两组判据全部通过**）
关联：ADR-534（判断函数）、ADR-533（四条已实现）、AUI §10.1（G5）。

> 写作纪律：每条结论标【实测】。

## 1 ADR-534 留下的缺口

ADR-534 验的是判断函数 `capture_claims(capturing, c)`。

**但「真实按键事件驱动」这条链没验** —— 因为 `kbd_isr` 仍然从端口读，
没有注入入口。

## 2 修法：把 `sc` 之后的全部处理抽出来

抽出前，`kbd_isr` 是这个形状：

```rust
pub fn kbd_isr() -> bool {
    ... 看状态 ...
    let sc = in8(KBD_DATA);
    BYTES.fetch_add(1, Ordering::Relaxed);
    ... 一百多行：Ctrl / step / 分账 / 入环 / CAPTURE ...
}
```

抽出后：

```rust
pub fn kbd_isr() -> bool {
    ... 看状态 ...
    let sc = in8(KBD_DATA);
    BYTES.fetch_add(1, Ordering::Relaxed);
    feed_scancode(sc);       // ← **用例与它同一个函数**
    true
}

pub fn feed_scancode(sc: u8) {
    ... 原来那一百多行（只改了 `return true` → `return`）...
}
```

**语义逐字不变。** 这与 ADR-534 同一个手法，只是范围更大。

## 3 **两组判据全部通过**【实测】

```
grab:  判据 A=true B=true C=true D=true E=true    ← ADR-534（判断函数）
grab2: 判据 A=true B=true C=true D=true E=true    ← ADR-535（真实扫描码链）
ktests: total=179 passed=172 failed=7
```

### 3.1 第二组喂的是真实扫描码

| 键 | PS/2 set-1 make 码 |
|---|---|
| Esc | `0x01` |
| Enter | `0x1C` |
| `a` | `0x1E` |

| 判据 | 它咬什么 |
|---|---|
| A | 未捕获时 Esc **进环** |
| B | 捕获时 Esc **不进环、进 UI 槽** |
| C | 捕获时 Enter 也归 UI |
| **D** | **捕获时普通字符仍进环**（否则整个键盘被独占）|
| E | RELEASE 后 Esc 回到环里 |

**A–E 现在跑的是真实扫描码经 `step()` 解码、过 `capture_claims()`、
再分账入环的完整链。**

## 4 一个细节：`return true` 必须变成 `return`

抽出时碰到一个真实的编译错：

```
error[E0308]: mismatched types
   | pub fn feed_scancode(sc: u8) {
   |     help: try adding a return type: `-> bool`
```

`Code::Char` 分支里有一句 `return true;` —— 它原来返回给 `kbd_isr`。

**抽出之后它就是一个裸 `return;`**。这一点很容易漏（它在一百多行的中间）。

## 5 读数

```
check: 42/42
grab:  判据 A=true B=true C=true D=true E=true
grab2: 判据 A=true B=true C=true D=true E=true
ktests: total=179 passed=172 failed=7
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **真实扫描码驱动的 GRAB 链已通** | ✅ **已实测（grab2 五条全部通过）** |
| **`feed_scancode` 与 ISR 同一个函数** | ✅ 语义逐字不变 |
| **`check`** | ✅ 42/42 |
| **真硬件中断路径** | ❌ **未验** —— 本片喂扫描码，不过 `in8` |
| **58 的已知局限** | ❌ 只有一个布尔，没有「是哪个进程抢的」 |
| **G5 的指针抓取** | ❌ 本片只验了键盘焦点 |

**从「判断函数对了」到「真实扫描码链对了」，差的就是这一步。**

## 7 一个方法论

**两片做的是同一件事：把「写在不可测位置的判断」往外挪。**

| 片 | 挪了什么 | 挪到哪 |
|---|---|---|
| ADR-534 | `CAPTURE && (c == 0x1B \|\| c == 0x0D)` | 一个纯函数 |
| **ADR-535** | **整个「得到扫描码之后」** | **`feed_scancode(sc)`** |

**第一步验的是「形式对不对」，第二步验的是「整条链对不对」。**

**两步都不能省**：只有第一步，你不知道调用方接对了没有；
只有第二步，你不知道哪一格出错时该怪谁。

## 8 未决

1. **真硬件中断路径未验** —— 本片喂扫描码，不过 `in8`。
2. **58 的已知局限**：只有「UI 抢到了」一个布尔，没有「是哪个进程抢的」。
3. **G5 的指针抓取未验** —— 本片只验了键盘焦点。
4. G11 第二条的 1/10 阈值仍未真验。
5. 两套换行实现仍未合并（ADR-522）。
6. 字形表仍只有 848 项（ADR-519）。
7. 真机 0/51。

# ADR-542：**一个真实回归：不带 `ps2-kbd` 的档构建不起来了**

状态：**已采纳**（2026-12-08；**`cfg` 缺失已修，但夹具欠账仍开**）
关联：ADR-534/535（它们引入了这个回归）、ADR-541（夹具欠账）。

> 写作纪律：每条结论标【实测】。**没修好就写没修好。**

## 1 **回归：构建直接失败**【实测】

```
& cargo build --target x86_64-unknown-none -p aurora-kernel --features handles,framebuffer,ps2-mouse
error[E0432]: unresolved import `crate::input::kbd`
error[E0432]: unresolved import `crate::input::kbd`
```

**不带 `ps2-kbd` 的档根本编不过。**

### 1.1 根因

ADR-534 与 ADR-535 各新增了一个用例，两个都写着：

```rust
fn t_input_grab_semantics() -> bool {
    use crate::input::kbd;    // ← `kbd` 只在 `ps2-kbd` 下存在
```

**而没有 `#[cfg(feature = "ps2-kbd")]`。**

两个用例只在带 `ps2-kbd` 的档里跑过 —— 那个档一直是绿的，
**而基线档从未被重建过。**

## 2 修法

两个函数与它们的 `ktest!` 都加上同一个门控：

```rust
#[cfg(feature = "ps2-kbd")]
fn t_input_grab_semantics() -> bool { ... }

#[cfg(feature = "ps2-kbd")]
ktest!(KT_INPUT_GRAB_SEMANTICS, t_input_grab_semantics);
```

### 2.1 为什么必须两处都加

只给函数加、不给 `ktest!` 加 → `ktest!` 引用一个不存在的函数 ⇒ 还是编不过。
只给 `ktest!` 加 → 函数本身仍引用 `kbd` ⇒ 同样编不过。

**两处都要。**

## 3 **修完之后：构建通了，但夹具是旧的**【实测】

```
构建：✅ 不再报 unresolved import
```

**但 AUI 判据仍然红：**

```
auicalc: handled=0 clicks=0
auicalc: V1=true V2=true V3=true V4=false W1=true W2=false W3=false W4=true W5=false W6=false W7=false
```

### 3.1 根因：**ADR-541 提交时漏了夹具**

```
HEAD fixture  33608 字节   entry=0x100000000
当前源码构建 158352 字节   entry=0x100000170
same? False
```

**仓库里的 `auicalc.elf` 还是 ADR-541 之前的那份。**

ADR-541 的 `git show --stat` 只列了 `user/auicalc/src/main.rs` 一个文件 ——
**夹具更新在工作目录里有，但提交时漏掉了。**

## 4 **本片没有修好这个夹具欠账**

实测过三次，三次结果不同（同一 ELF 哈希 `604fc301b5c7`）：

| 次 | 结果 |
|---|---|
| 1 | `V1..W7 全 true`，`clicks=1` |
| 2 | `prog=0 done=0x0`（全 0）|
| 3 | `prog=25 done=0x0`，`clicks=0` |

**同一个二进制三次结果不同 ⇒ 这是既有的偶发，不是本片引入的。**

但**夹具与源码不一致是确定的**，而它让基线档的判据不可信。

**本片不把它算作已修。**

## 5 读数

```
构建（handles,framebuffer,ps2-mouse）：✅ 不再报 unresolved import
ktests: total=175 passed=170 failed=5   ← 夹具旧，AUI 判据仍红
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **`cfg` 缺失已修** | ✅ **已实测（构建不再报错）** |
| **夹具与源码不一致** | ❌ **已实测（33608 vs 158352）** |
| **基线档 AUI 判据全绿** | ❌ **未达到** |
| **`check`** | 未跑（基线不稳）|
| **含 `ps2-kbd` 的档** | ❌ 未重验 |

**本片修好了一个构建回归，但夹具欠账仍开。**

## 7 一个方法论

**两片的用例只在带 `ps2-kbd` 的档里跑过。**

`cfg` 漏了不会让那个档红 —— 它只会让**另一个档**编不过。
而我一直只跑带 `ps2-kbd` 的档。

**「只跑一个档」会让跨档缺陷难以暴露。**

## 8 未决

1. **`auicalc.elf` 夹具与源码不一致** —— 需重建并提交。
2. **基线档 AUI 判据未全绿**。
3. **`check` 未跑**。
4. **含 `ps2-kbd` 的档未重验**。
5. **`auicalc` 未走 `route_pointer`**（本片尝试失败，已回退）。
6. 58 的已知局限。
7. G11 第二条的 1/10 阈值仍未真验。
8. 两套换行实现仍未合并（ADR-522）。
9. 字形表仍只有 848 项（ADR-519）。
10. 真机 0/51。

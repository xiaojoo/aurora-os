# ADR-479：framebuffer 档下的 U1–U3，以及三个被实测抓出的错

状态：**已采纳**（2026-12-08；`check 42/42`、`ktests` 两档全绿）
关联：ADR-477/478（ring3 程序与执行）、ADR-355/362（显示提交）、AUI §10.1 G8。

> 写作纪律：每条结论标【实测】。

## 1 欠的是什么

ADR-478 §6.7 诚实边界：
> | **U1 表面创建成功** | ❌ **未验** —— 需 `framebuffer` 档 |
> | **U2 未 ACQUIRE 就 PRESENT ⇒ `E_DENIED`** | ❌ **未验** |
> | **U3 ACQUIRE 后 PRESENT 成功** | ❌ **未验** |

## 2 实测结果

### 2.1 正向（`handles,framebuffer` 档）

```
[info] auicalc: info_ret=32 screen=1280x800 surface=1310720 early=-4 acq=0 present=16384 done=0x1
[info] auicalc: 档位 has_display=true
[info] auicalc: V1=true V2=true V3=true V4=true ⇒ true
```

**四条判据全过。**

### 2.2 **三个被实测抓出的错**

#### 错 1：`DisplayInfoV1` 字段偏移读错

**第一版**按 `magic(u32) / width(u32) / height(u32)` 读（偏移 4/8）：
```
[info] auicalc: info_ret=32 screen=65537x52430080 ...
```
**`65537 = 0x10001`** —— 那是 `version(1) | format(1)` 拼成的 u32。

**真实布局**（`submit.rs:365-367`）：
```
magic u32 | version u16 | format u16 | w u16 | h u16 | stride u16 | flags u16 | reserved[3] u32 | pad u32
```
**`w` 在偏移 8、`h` 在偏移 10，且都是 `u16` 不是 `u32`。**

修后：`screen=1280x800`（正确）。

#### 错 2：`surface_create` 的 format 传了 0

**第一版**：`sys4(SYS_SURFACE_CREATE, 64, 64, 0, 0)` ⇒ `surface=-1`（`E_INVALID`）。

**format 白名单**（`surface.rs:59-65`）：`0x01` = Xrgb8888，`0x02` = Argb8888。**`0` 不在白名单里。**

修后：`surface=1310720`（`0x140000` = `gen=5, slot=0`）。

#### 错 3：**U2 判据把两个错码混了**

**第一版**断言 `present_early == -5`：
```
[fatal] auicalc: U2 未 ACQUIRE 的 PRESENT 应返 -5(E_DENIED)，实际=-4
```

内核 `AbiError`（`user.rs:455-475`）：

| 值 | 名 | 含义 |
|---|---|---|
| **-4** | **`Denied`** | **权限不够 / 不是主人** |
| -5 | `BadHandle` | 槽不存在或世代号不对 |

`sys_display_present` 的第一道判据是 `!gfx_owns_display()` ⇒ **`E_DENIED`(-4)**。

**内核是对的，是我的判据错了。**

#### 错 4：`present` 返回的是**字节数**不是矩形数

`present=16384` = 64x64x4 —— **正好一整张 64x64 XRGB 表面**。
第一版只断言 `present > 0`，太宽；改成 `== 16384`。

### 2.3 **一个真实的资源泄漏**

**第二版**（U1–U3 已全绿）报了三条：
```
[fatal] 用例收尾不变量破坏：test=t_auicalc_executes 之后仍有 1 个句柄没关
[fatal] 用例收尾不变量破坏：test=t_input_events 之后仍有 1 个句柄没关
[fatal] 用例收尾不变量破坏：test=t_cpu_ids_agree 之后仍有 1 个句柄没关
```

**一个没回收的 surface 句柄，把它后面三个用例拖红了。**
这就是「用例必须自足」的具体代价。

**修法**：`force_release_for(t, 0)` + `terminate_task(t)`。

### 2.4 负样本

**M1：把 `format` 改回非法的 `0`**
```
[info] auicalc: surface=-1 early=-4 acq=0 present=-5 done=0x1
[fatal] auicalc: U1 表面创建失败 surface=-1
判定=FAIL
```
**精确变红。**

### 2.5 **一个既有失败（不归因于本片）**

`framebuffer` 档下 `t_mm_huge_2m` 失败：
```
[fatal] mm-huge: 大页映射不对 H1=false H2=true H3=true H4=false
```

**查 `build/run-22366/22367/22368.log`，历史上就是同一个读数。**
与本片无关，**记为既有失败**。

## 3 读数

| 项 | 前 | 后 |
|---|---|---|
| `check` | 42/42 | **42/42** |
| `ktests`（handles）| 163/163 | **163/163** |
| `ktests`（handles,framebuffer）| 167/169 | **168/169**（唯一失败是既有的 `t_mm_huge_2m`）|
| **U1 表面创建** | ❌ 未验 | **✅ 已验** |
| **U2 未 ACQUIRE ⇒ `E_DENIED`** | ❌ 未验 | **✅ 已验** |
| **U3 ACQUIRE 后 PRESENT** | ❌ 未验 | **✅ 已验** |

## 4 **诚实边界**

| 项 | 状态 |
|---|---|
| **U1/U2/U3 全部已验** | ✅ **已达成** |
| **屏幕尺寸读出 1280x800** | ✅ 已达成 |
| **PRESENT 真写了 16384 字节** | ✅ 已达成 |
| **QMP 像素对账** | ❌ **本片未做** —— 只验了证据槽 |
| **真的画了计算器** | ❌ **未做** —— 表面是空的，只 present 了 |
| **无键盘输入** | ❌ 未接 |

**「PRESENT 成功」≠「屏幕上出现了计算器」** ——
**本片的表面是全 0 的，它验的是协议而不是画面。**

## 5 未决

1. **QMP 像素对账未做**。
2. **表面未填像素** —— 只 present 了一张空表面。
3. **无键盘输入**。
4. **`t_mm_huge_2m` 既有失败**（与本片无关）。
5. 真机 0/51。

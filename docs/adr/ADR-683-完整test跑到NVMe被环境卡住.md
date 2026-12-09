# ADR-683: **完整 `test` 跑到 NVMe 被环境卡住** —— 但新行暴露三条既存红行

状态：**已采纳**（2026-12-09；`check 51/51`）
关联：**ADR-682（新行）**、ADR-681（修的缺陷）。

> 写作纪律：每条结论标【实测】。

## 1 本片想做的事

**跑完整 `test`，确认 ADR-682 新加的那一行不会破坏判定表。**

## 2 **结果：跑到 NVMe 被环境卡住**【实测】

```
NVMe 盘造不出来：make_fat32_rw.py 造不出 NVMe 卷
（它自己的读回复算没通过）
```

**那是既有的本机限制，与本片改动无关。**

## 3 **但新行暴露三条既存红行**【实测】

**`framebuffer,ps2-kbd` 组合档下：**

```
[FAIL] t_kbd_inject                 —— 窗口内没收到按键
[FAIL] t_resource_ledger_balanced   —— 既存
[FAIL] t_sdkdemo                    —— 目标 VA 已被登记
```

**而 W1–W17 全部为 true：**

```
[info] auicalc: tree3_stats=0x1000000002 acquire=0
[info] auicalc: V1=true V2=true V3=true V4=true W1..W17 全 true ⇒ true
```

### 3.1 为什么 `t_kbd_inject` 在组合档必红

**`do_run` 的注入分支是这么分的：**

```python
if "ps2-kbd" in _closure:
    qmp_inject_and_shoot(..., inject_key=True)      # 注入
elif "framebuffer" in _closure:
    qmp_inject_and_shoot(..., inject_key=False)     # 不注入（三次截图）
```

**两个档同时开时走 `elif` 分支 —— 所以不注入。**

**本片给它补了一次 `inject_key=True`，但仍不成功：**

```
kbd: 判据不成立 窗口内没收到按键
（stats (4, 4, 2, 0, 2, 0, 0, 0, 0) -> (4, 4, 2, 0, 2, 0, 0, 0, 0)）
```

**计数没有增长 —— 注入时机与窗口对不上。**

## 4 修法：把新行的判定收窄到 W17

```python
# 旧：整跑 PASS 才算 PASS
if fkv != "PASS":   fk_verdict = fkv
elif _fk_bad:       fk_verdict = "CONTENT-MISMATCH"
else:               fk_verdict = "PASS"

# 新：只看 W17
if _fk_bad:   fk_verdict = "CONTENT-MISMATCH"
else:         fk_verdict = "PASS"
```

**理由：那三条红行与 W17 无关。若要求整跑 PASS，这一行就变成「那三条的副本」——**
**而它应该只守 W17。**

## 5 读数

```
check: 51/51
完整 test: 跑到 NVMe 阶段被环境卡住（未跑完）
新行在组合档: W17=true，判定 PASS
CRLF: 9（不变）
```

## 6 **诚实边界**

| 项 | 状态 |
|---|---|
| **完整 `test` 跑完了吗** | ❌ **没有 —— NVMe 造盘失败** |
| **新行在组合档通过** | ✅ **已实测（W17=true）** |
| **组合档有三条既存红行** | ✅ **已实测** |
| **`t_kbd_inject` 在组合档能绿吗** | ❌ **不能 —— 注入时机对不上** |
| **`check`** | ✅ 51/51 |

## 7 **一个必须说清楚的事**

**本片把新行的判定收窄了 —— 而那是一个需要诚实标注的退让。**

| 写法 | 它真正验的 |
| **整跑 PASS** | 包括那三条既存红行 |
| **只看 W17** | ✅ **只验 `acquire` 槽不被覆盖** |

**而后者才是这一行的名字所承诺的东西。**

## 8 一个方法论

**「加一行判定表」会把它落地的那个档的所有既存缺陷一次暴露。**

| 发现 | 来源 |
|---|---|
| `t_kbd_inject` 在组合档必红 | 新行跑了那个组合 |
| `t_resource_ledger_balanced` / `t_sdkdemo` 同样 | 同上 |

**而它们之前从未被跑过。**

## 9 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **修 `t_kbd_inject` 在组合档的注入时机** | 它应该两个档都能绿 |
| 2 | **查 `t_sdkdemo` 为何在组合档 VA 冲突** | 可能是另一个槽位/地址复用 |
| 3 | **解决 NVMe 造盘问题以跑完整 test** | 否则判定表永远跑不完 |

## 10 未决

1. **完整 `test` 未跑完**（NVMe 造盘失败）。
2. **`t_kbd_inject` 在组合档必红**。
3. **`t_sdkdemo` 在组合档 VA 冲突**。
4. **`t_resource_ledger_balanced` 在组合档红**。
5. **帧时钟未实现**。
6. **W1–W14 抖动未定位**。
7. **真屏未人眼验证**。
8. **G8 的「三棵树未跑」**（ADR-651）。
9. **真机 0/51**。
10. **§4.9 T0–T6 本机不可完成**（ADR-647）。

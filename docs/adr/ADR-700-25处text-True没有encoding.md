# ADR-700: **25 处 `text=True` 没有 `encoding`** —— 全部补上

状态：**已采纳**（2026-12-09；`check 53/53`、**无编码环境下全绿**）
关联：**ADR-699（发现它）**。

> 写作纪律：每条结论标【实测】。

## 1 扫描结果【实测】

```
text=True 且带 encoding:      17
text=True 但没有 encoding:  25
```

**而那 25 处大多是 `capture_output=True, text=True, cwd=str(ROOT)` —— 抓 cargo 输出的。**

## 2 修法

```python
capture_output=True, text=True, encoding="utf-8", errors="replace", cwd=str(ROOT)
```

**批量修了 25 处，重扫结果：**

```
still missing: 0
```

## 3 **验证：无编码环境下全绿**【实测】

**把 `PYTHONIOENCODING` 与 `PYTHONUTF8` 都清空，跑三道依赖 `cargo metadata` 的门禁：**

```
check_unsafe_registry   -> OK
check_crates_listed     -> OK
check_capacity_baseline -> OK
check_module_interfaces -> OK
```

**修之前 `check_unsafe_registry` 在同一环境下抛 `TypeError`。**

## 4 读数

```
check: 53/53
CRLF: 9（不变）
text=True 缺 encoding: 25 → 0
无编码环境: 三道 cargo 门禁全 OK
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **25 处已补** | ✅ **已实测（重扫 0）** |
| **无编码环境下门禁不崩** | ✅ **已实测** |
| **`check`** | ✅ 53/53 |
| **是否所有子进程都安全了** | ❌ **只扫了 `tools/aurora.py`** |
| **其他 tools/*.py** | ❌ **未扫** |

## 6 **一个必须说清楚的事**

**本片只扫了 `tools/aurora.py` 一个文件。**

| 范围 | 状态 |
|---|---|
| `tools/aurora.py` | ✅ **已扫且已修** |
| `tools/` 其他 `.py` | ❌ **未扫** |
| **crates/*/build.rs** | ❌ **未扫** |

**而那些地方同样可能有 `subprocess.run(text=True)`。**

## 7 一个方法论

**「一个文件里的 25 处」是一个比例，不是一个总数。**

| 数 | 含义 |
|---|---|
| 17 已带 + 25 未带 | **同一个文件里两种写法并存** |
| 而两种都能跑通（带环境变量时）| **那就是假绿的温床** |

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **扫 `tools/` 全部 `.py`** | 本片只扫了一个 |
| 2 | **扫 `crates/*/build.rs`** | 同一类 |
| 3 | 解决 NVMe 造盘 | 判定表跑不完 |

## 9 未决

1. **其他 tools/*.py 未扫**。
2. **build.rs 未扫**。
3. **完整 `test` 未跑完**（NVMe 造盘）。
4. **帧时钟未实现**。
5. **W1–W14 抖动未定位**。
6. **真屏未人眼验证**。
7. **G8 的「三棵树未跑」**（ADR-651）。
8. **真机 0/51**。
9. **§4.9 T0–T6 本机不可完成**（ADR-647）。
10. **目标文档剩下计数未纳入**。

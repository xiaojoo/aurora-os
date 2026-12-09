# ADR-701: **AST 扫了全部 tools** —— 4 处缺 encoding，以及一个 manifest 坑

状态：**已采纳**（2026-12-09；`check 53/53`）
关联：**ADR-700（只扫了一个文件）**。

> 写作纪律：每条结论标【实测】。

## 1 AST 扫描结果【实测】

```
tools/ 下 .py 文件:              37
subprocess 调用带 text=True:     48
**缺 encoding:                      4**
```

**四处：**

| 文件 | 行 |
|---|---|
| `tools/fetch.py` | 104 |
| `tools/ui_desktop.py` | 136 |
| `tools/ui_desktop.py` | 164 |
| `tools/s5/verify_elf.py` | 248 |

**而 ADR-700 只扫了 `tools/aurora.py` 一个文件。**

### 1.1 为什么用 AST 而不是正则

**AST 能处理跨行与关键字参数顺序；正则不行。**

## 2 修法

```python
subprocess.run(cmd, capture_output=True, text=True,
               encoding="utf-8", errors="replace")
```

**重扫：`total text=True: 48, missing: 0`。**

## 3 **一个 manifest 坑**【实测】

**改完 `tools/s5/verify_elf.py` 后，`check-sbom` 报红：**

```
S5 tools/s5 文件集合或 SHA-256 与 source-manifest.json 不同
```

### 3.1 第一次修错了

**我用原始字节的 SHA-256 去更新 manifest，但仍红。**

**因为它的判据是：**

```python
actual = {p.relative_to(root).as_posix():
          hashlib.sha256(p.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
          for p in root.rglob("*") if p.is_file() ...}
```

**它把 CRLF 归一化成 LF 再算 —— 因为「Windows 检出会把 `* text=auto` 的文件写成 CRLF」。**

| 算法 | 值 |
|---|---|
| 原始字节 | `c3b79c4c...` ❌ |
| **CRLF→LF 归一化** | `dda2c82a...` ✅ |

**改成归一化后 `match now: True`。**

## 4 读数

```
check: 53/53
text=True 缺 encoding（全 tools/）: 4 → 0
framebuffer: W1..W17 全 true
default: t_auicalc_container -> ok, t_auicalc_executes -> ok
```

## 5 **诚实边界**

| 项 | 状态 |
|---|---|
| **AST 扫了 37 个 .py** | ✅ **已实测** |
| **4 处已修** | ✅ **已实测（重扫 0）** |
| **manifest 已更新** | ✅ **已实测（match True）** |
| **`check`** | ✅ 53/53 |
| **`crates/*/build.rs`** | ❌ **未扫**（Rust 侧）|

## 6 **一个必须说清楚的事**

**「改一个受清单管的文件」会连带触发一道你不知道的门禁。**

| 改什么 | 会触发 |
|---|---|
| `tools/aurora.py` | `check-doc-counts`（行数）|
| **`tools/s5/*.py`** | **`check-sbom`（SHA-256 清单）** |

**而那两道门禁都是对的 —— 它们在提醒「你改了一个有摘要约束的文件」。**

## 7 一个方法论

**「摘要按内容算」与「摘要按原始字节算」差一个 `replace`。**

| 算法 | 两个平台上 |
| 原始字节 | **同一份源码给两个答案** |
| **CRLF→LF 归一化** | ✅ **一个答案** |

## 8 **下一片该怎么做**

| # | 做法 | 为什么 |
|---|---|---|
| 1 | **扫 `crates/*/build.rs` 的 Rust 子进程调用** | 本片只扫了 Python |
| 2 | **把 AST 扫描变成一道门禁** | 它已经抓到 4 处 |
| 3 | 解决 NVMe 造盘 | 判定表跑不完 |

## 9 未决

1. **build.rs 未扫**。
2. **AST 扫描未变成门禁**。
3. **完整 `test` 未跑完**（NVMe 造盘）。
4. **帧时钟未实现**。
5. **W1–W14 抖动未定位**。
6. **真屏未人眼验证**。
7. **G8 的「三棵树未跑」**（ADR-651）。
8. **真机 0/51**。
9. **§4.9 T0–T6 本机不可完成**（ADR-647）。
10. **目标文档剩下计数未纳入**。

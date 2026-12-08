# ADR-481：`sys_display_present` 挂住的精确定位

状态：**已采纳（定位完成，修复待下一片）**（2026-12-08）
关联：ADR-480（上一片发现挂住）、ADR-352/355（显示提交）。

> 写作纪律：每条结论标【实测】。

## 1 上一片的结论

ADR-480 §6.1：`sys_display_present` 在 syscall 上下文里永不返回。

## 2 **本片把它精确定位到了一行**

四个探针（两个在 syscall 层，两个在 `present_rects` 里）的实测顺序：

```
0x1a6 disp_present: 入口
0x1a8 disp_present: 已过 ACQUIRE 门
0x1a9 disp_present: 句柄已解析 slot=0 gen=6
0x1aa disp_present: 即将调 present_rects count=1
0x1ac present_rects: 进入 Frame::init 之前
0x1ad present_rects: Frame::init 完成 fw=1280 fh=800
0x1ae present_rects: 准备 f.present() moved=16384
0x1af present_rects: f.present() 返回
—— 然后没有了。
```

**所以 `present_rects` 内部完全正常**：它搬了 16384 字节，`f.present()` 也返回了。

**挂在「`present_rects` 返回 `Ok(16384)` 之后」到「用户态拿到返回值」之间。**

### 2.1 **一个必须记的测量错误**

中间我三次看到旧读数（`screen=65537x52430080`、`va=0x1`），
**都是因为 `kernel/fixtures/auicalc.elf` 没更新**：

| 现象 | 真相 |
|---|---|
| `screen=65537x52430080` | 那是 ADR-479 修正前的偏移读法 |
| `va=0x1` | 旧 ELF 的 `done` 槽（旧版索引 9）|
| `surface=-1` | 旧 ELF 传的 `format=0` |

**`git checkout -- kernel/fixtures/` 会把夹具回退到上一个提交。**
而 `include_bytes!` 的依赖挂在 **mtime** 上 —— 复制夹具后必须**触发重编**。

**纪律**：改用户程序后，**先确认夹具字节与 built 一致**，再看读数。

## 3 **一个已排除的假设**

ADR-480 §6.1 猜「`Frame::init()` 的 `SCAN.lock()` 死锁」。**实测排除了它**：

`present_rects: Frame::init 完成 fw=1280 fh=800` 打出来了。锁没有问题。

## 4 下一片要做什么

1. 在 `sys_display_present` 的 `match submit::present_rects(...)` **之后**加探针，
   确认挂在 `match` 内还是返回路径上。
2. 查 `int 0x80` 返回路径（`deliver`）是否与 `f.present()` 的 MMIO 写冲突。
3. **修复后把判据改回硬断言**（V1/V4 不能永远不计入）。

## 5 本片实测读数

```
判定=FAIL qemu_rc=35  （handles,framebuffer）
  唯一 FAIL 是既有的 t_mm_huge_2m（0x159）
  [info] auicalc: info_ret=32 screen=1280x800 surface=1310720 early=-4 acq=0 present=0
                va=0x100106000 pxA=0xff00ff00 pxB=0xffff0000 prog=15 done=0x0
判定=PASS qemu_rc=33  （handles）
```

## 6 未决

1. **挂住本身未修** —— 已定位到「`present_rects` 返回后」。
2. **QMP 像素对账未做**。
3. **`t_mm_huge_2m` 既有失败**。
4. 真机 0/51。

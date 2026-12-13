# ADR-759：auicalc 重绘路径补上 va>0 守卫——ADR-620 原则在写侧的漏网补全

状态：**已采纳**（2026-12-14；依据=把 ADR-620 已裁决的守卫原则应用到 ADR-630 新增代码漏掉的位置，不新增语义；证据 run-26021/26122/25883 与符号化，实测读数见 §实测结果）
关联：ADR-620（回读必须在 va>0 守卫内）、ADR-630（三棵树增量重绘）、ADR-504（ps2-kbd 档预置按键）、ADR-680（第二次 tick）、ADR-750（无显示档 W8–W14 不求值）、ADR-726/755（握手与退出）

> 写作纪律：每条结论标【实测】或【推断】。

## 背景

`按键注入与输入通路对账` 行（`ps2-kbd` 单档，无 framebuffer）自 ADR-630 落地起确定性红：
`t_auicalc_executes` 报 `auicalc: 未跑到尾 done=0x0`。三处同签名【实测】：
本轮链 run-26021、同 ELF 单跑 run-26122（`9a334f0e7c98`）、上一链旧树 run-25883（`5da52563e878`）。
曾按 12-12 台账记为「done=0x0 抖动家族」——**定性错误，本片修正为确定性**。

**根因**【实测，符号化+地址对账双证】：
- 串口 kill 行：`unexpected #PF rip=0x100003d35 cr2=0x14303 err=0x6 cpu_cpl=3`（写、用户态、未映射）。
- rip 符号化（llvm-nm，fixture auicalc.elf）= `aui_render::MemoryTarget::fill_span+0x55`。
- cr2=0x14303 = `(-1 + (86*240+33)*4) mod 2^64` 的精确回绕——**第一个被写的像素是 (33,86)**，
  即按键 '5','+','3' 把显示值从 0 改成 8 后 diff 出的第一块改动区。
- 代码路径：`user/auicalc/src/main.rs:897` `if handled > 0 { slice2 = from_raw_parts_mut(base, …); calc_frame_3t(…, &mut t2) }`
  ——**重绘块没有 `va>0` 守卫**，而无显示档 `va=-1`、`base=va as *mut u32`。
- 触发条件链：ADR-504 在 ps2-kbd 档预置 '5','+','3' ⇒ `handled=3` 必然 >0 ⇒ 重绘必然执行 ⇒ 必崩。
  framebuffer 档 va>0 不崩；无 ps2 的无显示档 handled=0 跳过重绘不崩——**恰好只有 ps2-kbd 单档全条件齐备**。
- 这是 ADR-620 同族 bug 在**写侧**的重演：ADR-620 修了回读（:931 守卫），ADR-630 的重绘是其后新增代码，漏了守卫。
  程序其余 base 解引用全部在守卫内（:477/:642/:740/:755/:763 在 va>0 块内，:932 有 ADR-620 守卫）【实测扫描】。

## 决策

`main.rs:897` 改为 `if handled > 0 && (va as i64) > 0`。一行守卫，无新语义：
无显示档不重绘（没有可画的表面），`handled`/`clicks` 槽照存（它们在守卫之前），
V1（done==1）恢复可达。用户 ELF 夹具由 `do_build_auicalc()` 自动重建（ADR-669），
auicalc 不在签名链/卷指纹内（1.78MB > 32KB 包上限，经 include_bytes 嵌入），无三件套变更。

## 备选方案

- **无显示档不预置按键**（改 ADR-504 的 cfg）：handled=0 则重绘跳过，症状消失——但那是掩盖
  未守卫解引用：任何真实按键到达无显示程序都会崩。ADR-620 的原则是「程序自己守卫」。**不选**。
- **MemoryTarget 校验指针**：把契约塞进渲染库，越层；表面指针有效性是程序的责任。**不选**。

## 验收与负样本

- 正向：ps2-kbd 单跑 PASS(33)、`done=0x1`、`V1=true`、行内容判据 `kbd: 判据 收到=97`；
  framebuffer 档与组合档行为不变（PASS）；`check 56/56`。
- 负样本：去掉守卫（=修复前状态）⇒ 同签名确定性红（run-26021/26122/25883 即证红记录；
  实现后另做去守卫变异复跑确认同签名）。
- 夹具 sha 变化随提交入库；重建后 sha 与正向跑逐字节一致作为还原证明。

## 未决

1. `base2`（:788）定义后无解引用，是死代码——本片不动（一个会话一个任务）。
2. 真机 0/51。

## 实测结果（本片完成后补记）

### 实现

- `user/auicalc/src/main.rs:897`：`if handled > 0` → `if handled > 0 && (va as i64) > 0`（+3 行注释，numstat 4/1）。
  文件是**全 CRLF 家族**，Edit 工具 LF 锚点匹配不上 ⇒ 按纪律字节级替换，CRLF 987→990 零翻动。
- 夹具自动重建（ADR-669）：`kernel/fixtures/auicalc.elf` sha `e2b7bdc92aa7` → **`883213c94007`**，
  经 `include_bytes!` 嵌入内核（ktests/common.rs:34）；不在签名链/卷指纹内，无三件套变更。

### 正向

| 跑 | 档 | ELF sha 前 12 位 | 读数 |
|---|---|---|---|
| run-26123 | ps2-kbd（按键注入行） | `4dd9ae00b98a` | **PASS(33)**：`done=0x1 prog=35`（全程 10→15→25→30→35）、`V1=true V2=true ⇒ true`、行内容判据 `kbd: 判据 收到=97` 在 |
| run-26124/26126 | framebuffer | `0cf1cb47a1fb` | PASS(33)，V1-V4/W1-W17 全真，四项宿主机对账全 OK，握手证人 `方式=key`——夹具变更零回归 |
| run-26125 | framebuffer,ps2-kbd（组合） | `84d157a91e13` | PASS(33)，W1-W17 全真（va>0 重绘照跑） |

### 变异证红

run-26127（去守卫，elf `1fc609d71c5f`）：**FAIL(35)**，kill 签名与基线**逐字节相同**：
`rip=0x100003d35 cr2=0x14303 err=0x6 cpu_cpl=3`（同序号 0x371）、`prog=25 done=0x0`。
还原后重建 sha `4dd9ae00b98a` 与正向逐字节一致。`check 56/56`。

### 量具坑（记给后来人）

组合档跑会 **unlink d4/aui 图并重拍 qmp-shot.ppm**——在组合跑之后核对 framebuffer 跑的
PPM 会误判「D2 红、图丢失」。本片实测踩到一次（D2 五点黑的假红），fb 单跑后立即存档
（build/auicalc759-fb-{shot1,d4,aui}.ppm）复核对账全 OK。**PPM 对账必须与产生它的跑同进程紧邻**
（矩阵就是这么做的），跨跑核对先存档。

### 读数

| 项 | 前 | 后 |
|---|---|---|
| `按键注入与输入通路对账` 行 | FAIL(35) 确定性红（三处同签名，曾误记抖动） | 单跑 PASS(33) + 内容判据在；整链跑完补记 |
| auicalc 无显示档 | `done=0x0`（fill_span 回绕崩） | **`done=0x1`，V1=true** |
| framebuffer / 组合档 | PASS | PASS（零回归） |
| `check` | 56/56 | **56/56** |
| 整链 126 行 | 122 符合 / 4 不符合（12-14 链） | 原始 **122 符合 / 4 不符合**（build/matrix-759.log，MATRIX-EXIT=1）；**`按键注入与输入通路对账: PASS(rc=33) -> 符合`**（本片清除），帧缓冲行仍符合。新红 `S1句柄dup配额拒绝不得泄漏`（EXCEPTION39）为 **t_syncprobe 入口双故障第二次发生**（同 run-25844 签名：vector=8、cr2=rsp-0x10、rsp 0x3046xxxx），同 ELF `0748d28928cc` 单跑 run-26260 **FAIL(35)=期望判定**且 syncprobe 判据=true、t_handle_dup_quota 按设计 failed ⇒ 清除后 **123 符合 / 3 不符合**（broker §239 签名 / 变体用时 / S5 状态区哈希——S5 两个哈希值与上一链逐字相同，确定性老账）。syncprobe 双故障两链两档复发，另案留意 |
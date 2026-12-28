# ADR-892：mount/umount2 与动态挂载表（S2.2）——裁决问题清单

状态：提议·待裁决（2026-12-28，使用者指令「起草 S2.2 mount syscall 的裁决问题清单，准备开工」；裁决后转正式契约并实施）
关联：ADR-114（静态挂载表与路径前缀命名空间，使用者已拍板）、ADR-886（S2.2 mount 授权设计输入）、ADR-883（统一块源视图与卷标识选根）、ADR-890/891（合成命名空间与 proc_dev 模块形状）、ADR-044（SCC/棘轮）、ADR-248/259（块层外层秩硬约束）、ADR-007/074（HANDLE 锁纪律）

## 一、背景与已裁决输入（不再重开）

- **现状**：`fs_open::MOUNTS` 是编译期静态表（五个 cfg 变体），`resolve()` 最长前缀匹配；`/`（FAT 根）、`/w`（fs-rw 可写）、`/aurora`（AuroraFS）、`/proc`、`/dev`（proc-dev 合成）全部写死。无运行期挂/卸能力。
- **ADR-114 已裁决**：路径前缀统一命名空间——动态挂载必须延续前缀模型，不另立命名空间机制。
- **ADR-886 已记入设计输入**：mount 权限**参考 Linux**——默认普通进程无挂载权，以 capability 特权挂载句柄授权为主，可叠加挂载点路径白名单以便用户自挂数据盘；**排除「永不开放 mount」的封闭模型**。
- **号段事实**：已用最大号 109（ftruncate）；100–103 信号、104–109 *at；哨兵 62/63（RESERVED）与 99（NOT_A_NUMBER）不动。**110/111 空闲**。
- **锁序事实**：rank 33 空闲（34=HANDLE_TABLE、35=HANDLE、36=NET、37=BLOCK、38=DENTRY）；AHCI 入口拒绝外层 rank≥4（ADR-248）⇒ 任何持锁探盘都非法，探盘必须在锁外。
- **安全事实**：exec_gate 签名覆盖闸（ADR-886）按路径经 fs_open 读盘验签——动态挂载不得绕过它。

## 二、裁决问题清单（D1–D9）

### D1 范围边界
**问**：S2.2 是否定为「mount(110) + umount2(111) + 动态挂载表 + 与静态 MOUNTS 共存解析」，**不含** switch_root/pivot_root（另片）、fstab 式持久化（用户态 init 职责）、/bin /etc /lib 目录树打包（S2.3/S2.4）？
**选项**：A. 按此边界（含 umount）；B. 连 switch_root 一起做；C. 只做 mount 不做 umount。
**推荐 A**：umount 必须有（否则挂载只增不减，回收与 busy 语义无法验证）；switch_root 涉及根切换与 PID1 重 exec，影响面大，另片裁决。

### D2 号段与登记
**问**：mount=110、umount2=111（109 之后连续两号）？
**选项**：A. 110/111；B. 预留 110–119 挂载族（pivot_root 等未来续号）。
**推荐 A**：两号够用，未来续号再登记。新号须同步：dispatch 臂（含 nosys 门控）、`gen_syzkaller_numbers.py` 重生成、本 ADR 的 ABI 契约表、check-syscall-abi-arms 对账。

### D3 授权模型（核心）
**问**：挂载权怎么授？
**选项**：A. **挂载能力句柄**——新 `ObjRef::Mount { scope }`，boot 授给 PID1/init，普通进程默认无（拒 -4）；可经 90/91 号转移并收窄路径白名单（委托留 S2.2b）；B. cred 位（Linux CAP_SYS_ADMIN 同形，sys_mount 查 current_cred）；C. 句柄为主 + cred 兜底。
**推荐 A**：与 ADR-886 已记方向一致（capability 句柄授权为主）；句柄可审计、可转移、可收窄，比全局 cred 位更贴本仓能力模型。slice 1 只做 boot→init 一次授权，不做委托。

### D4 挂载源命名
**问**：mount 的 source 参数用什么标识一块卷？
**选项**：A. **卷标识字符串**（`PARTUUID=…`/`UUID=…`，与 ADR-883 root= 同语法同解析器）；B. 块设备能力句柄（需先发明 device handle 对象，目前无）；C. 裸端口号。
**推荐 A**：复用 ADR-883 统一块源视图，零新对象类型；C 是「写死口号」后门口径，排除。

### D5 挂载点与遮蔽规则
**问**：target 路径的约束？
**选项**：A. **须为现有目录**（stat 校验，Linux 同形）；禁止遮蔽 `/`、`/proc`、`/dev` 等内核合成/根挂载；静态 `/w`、`/aurora` 允许被同名动态挂载遮蔽否？同路径重复挂载拒；B. 任意路径前缀均可挂（不要求目录存在）。
**推荐 A**，且静态 `/w`、`/aurora` **也禁止遮蔽**（产品语义稳定）；动态挂载点只允许在根卷已存在目录下。最长前缀优先（ADR-114 不变）。重复挂载回 -21（E_EXISTS）。

### D6 fstype 与 flags
**问**：fstype 显式还是自动探测？flags 最小集？动态 AuroraFS 挂载可写否？
**选项**：A. **fstype 显式（"fat32"/"aurorafs"）+ 卷魔数校验双重**（不符拒挂）；flags 仅 RDONLY（1）；aurorafs 动态挂载在 aurorafs-rw 档允许写（RDONLY 强制只读）；B. 自动探测魔数；C. flags 含 NOEXEC/NOSUID 等全套。
**推荐 A**：显式+校验双保险（探测会把坏卷猜成别的类型）；NOEXEC 等留后续（exec_gate 已管验签，NOEXEC 语义另裁决）。

### D7 挂载表并发与锁序（唯一新锁）
**问**：动态表用什么并发方案？busy 判定怎么做？
**选项**：A. **新 IrqSpinLock rank 33**（叶子临界区：resolve 只读抄出表项即放锁；sys_mount 的探盘/魔数校验/target stat 全在锁外）；busy 用**每挂载原子开计数**（grant 时增、close 时减，umount 锁内只读原子 ⇒ 不嵌套 HANDLE）；B. umount 扫句柄表判 busy（需 33→35 嵌套登记）；C. 无锁快照发布（Once 式 COW，每次挂载重建整表）。
**推荐 A**：rank 33 空闲且所有临界区叶子，不新增任何嵌套关系；原子计数把 busy 判定降为读原子。按硬约束 4 四件齐全：lock-order.md 登记、代码 rank、重入负样本、反序负样本。C 的 COW 重建在 16 槽下可行但发布/回收语义更绕，slice 1 不取。

### D8 生命周期
**问**：挂载持久化否？进程退出自动卸否？umount2 flags？
**选项**：A. **仅运行期**（重启丢失）；不自动卸（init 负责回收）；umount2 flags=0，有开句柄回 -16（E_BUSY 语义，本仓用 E_AGAIN 还是新码须定）；MNT_FORCE 留后续；B. 持久化到根卷（fstab 式）；C. 进程退出自动卸其挂载。
**推荐 A**：Linux 同形（内核挂载运行期、fstab 是用户态）；busy 拒卸错误码建议复用 -16 E_AGAIN（「稍后再试」语义已存在，不新造码）。

### D9 容量与安全交互
**问**：动态表容量？挂载计 Job 额度否？验签交互？
**选项**：A. **16 槽定长静态表**（与静态 MOUNTS 合并 resolve）；满表回 -6（E_EXHAUSTED）；挂载表本身不计 Job 页额度（定长静态、无堆）；动态卷上 ELF 执行仍走 exec_gate 签名覆盖闸，挂载不 bypass 验签；B. 8 槽；C. 动态扩容（堆）。
**推荐 A**：16 槽够 slice 1（静态 5 + 动态 16）；C 违反零堆纪律且引入分配失败路径。

## 三、推荐裁决下的契约骨架（裁决后细化）

| 号 | 名 | 参数 | 返回 | 关键错误 |
|---|---|---|---|---|
| 110 | SYS_MOUNT | rdi=source 串 ptr, rsi=source len, rdx=target ptr, r10=target len, r8=fstype ptr/len 打包, r9=flags | 0 成功 | -4 无权/-2 路径或源不存在/-15 fstype 不符或 flags 非法/-21 重复挂载/-6 满表/-7 探盘失败 |
| 111 | SYS_UMOUNT2 | rdi=target ptr, rsi=len, rdx=flags(=0) | 0 成功 | -4 无权/-2 未挂载/-16 有开句柄 |

- 挂载能力句柄：`ObjRef::Mount { scope: u8 }`（slice 1 scope=全局，白名单收窄留 S2.2b）；boot 在 PID1 启动前 grant；sys_mount/umount2 先 resolve 句柄验 RIGHT_MOUNT（新权限位）再操作。
- 动态表项：`{ prefix: [u8; 32], source_id: 卷标识快照, backend, writable, open_count: AtomicU32, gen }`；resolve 静态+动态合并最长前缀。
- 门控：新特性 `mount`（implies fs-open），默认关（ADR-298 先例）；毕业另裁决。
- 模块边：动态表放 `filesystem/fs_open`（storage 内，零新模块边）；Mount 句柄在 capability（capability→storage 既有边，**注意棘轮按短名累加**，新引用尽量用文件内已导入短名）；boot 授权在 integration。
- 验证：ktest 新用例（正向挂/读/写/卸 + 负样本：无权、坏 fstype、遮蔽、重复、busy、满表）+ 宿主卷指纹第二仪器 + 变异 ≥3 + 零回归（默认/fs-open/aurorafs-rw/proc-dev）+ 判定表新行。

## 四、前置与分支策略

- **建议先合并 ADR-890/891 两片**（feat/adr-890-proc-dev → feat/adr-891-proc-processes）并在合并态重跑完整 127 行判定链，再开 feat/adr-892-mount——避免三层叠加。若使用者选择直接叠加，本片基线为 0dcef6f7。
- 新锁 rank 33 须按硬约束 4 四件齐全；新号须过 check-syscall-abi-arms 与 syzkaller 号表同步。
- 本片不触发 SCC 变更（storage/capability/integration 既有边内操作）；若实施中发现需新模块边，停下来另裁决。

## 五、明确不做（本片）

switch_root/pivot_root；fstab 持久化；mount 委托与路径白名单收窄（S2.2b）；NOEXEC/NOSUID 等 flags；MNT_FORCE；/bin /etc /lib 目录树打包（S2.3/S2.4）；动态链接（S2.5）；真机/VMware。

## 六、裁决记录与实测补记

（使用者逐项裁决后填写；实施后补实测读数。）

> AI生成

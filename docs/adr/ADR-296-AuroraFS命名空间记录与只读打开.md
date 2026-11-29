# ADR-296：AuroraFS 命名空间记录与只读打开

状态：**已采纳（2026-11-30，S6 产品挂载前置片）**。关联：ADR-289/294。本 ADR 只固定宿主可验证的命名空间与只读打开原语，不改变内核 VFS、syscall 或 FAT 产品根。

## 1. 根清单与 inode

- `Superblock.root_lba` 继续指向 ADR-289 的 `AURORAD` 对象；其 512 字节 payload 是 `AURORAN\0` 根清单。
- 根清单保存 B+ 树 root LBA 与 entry count，带独立 CRC32C；清单自身仍受外层数据头 CRC/payload 校验保护。
- B+ 树 key 为规范化绝对路径的 FNV-1a 64 位 hash，value 为 `AURORAI\0` inode 扇区 LBA。
- inode 保存 kind（file/dir）、路径、文件数据对象 LBA 与字节长度；路径最长 255 字节，扇区带 CRC32C。
- hash 只用于索引；lookup 必须读回 inode 并逐字节核对路径，hash 碰撞或记录不符显式拒绝，不返回猜测对象。

## 2. 路径与只读命名空间

- 路径必须为绝对路径、可打印 ASCII、无空组件、无 `.`/`..`、无重复 `/`；根路径 `/` 合法。
- `Namespace::mount` 使用配对 `read_transaction` 选择的 root 对象读取清单，再以 `BTreeReader` 打开现有 root，不创建空树、不写盘。
- `lookup` 返回完整 inode；`scan` 按 B+ 树 key 顺序回调 inode，entry count 必须与扫描数一致。
- 本片不承诺 readdir 的字典序，只承诺确定性的 B+ 树 key 顺序与精确路径核对。

## 3. B+ 树读取边界

- 新增只读 `BTreeReader`，不要求 `NodeAllocator`。
- 每次查找/扫描校验 child 非零、父子高度严格递减、节点 key 严格递增；深度上限 64、单次扫描节点预算 4096。
- 扫描跨叶维护 key 严格递增，重复、回环、乱序或超过预算返回显式错误。

## 4. 验证与边界

- 宿主测试覆盖清单/inode 往返与位翻转、路径归一化、hash 碰撞拒绝、正常 lookup/scan、entry count 不符、乱序/回环/零 child/高度错误/扫描超预算。
- 变异必须证明：取消路径精确核对、忽略 entry count、忽略父子高度、取消扫描节点预算会使相应测试红。
- Python 独立解码清单/inode 并与 Rust 发射字节对账。
- 尚未接入内核 `/aurora` 挂载、VFS 句柄、流式大文件读取、产品夹具或矩阵行；本片不宣称产品挂载已完成。

## 5. 实现读数（2026-11-30）

- `host-aurorafs` **87/87**，六包宿主 **427/427**，无 ignored；default 与 fs-rw 内核构建通过。
- 四种变异逐一证红：取消 inode 路径精确核对、忽略 manifest entry count、忽略 B+ 树父子高度、取消扫描节点预算；还原后 87/87。
- Rust 发射的根清单与 inode 同 Python 独立解码/路径 hash 对账 PASS；证据 `build/s6-namespace-cross-check.log`。
- 证据 `build/s6-namespace-host.log`、`build/s6-namespace-mutations.log`、`build/s6-namespace-six-host.log`。内核产品挂载、VFS 句柄与真实掉电仍未验证。
- AOCI MCP 仍不可用，索引未更新；原因是服务断开/移除。

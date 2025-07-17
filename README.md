# YourCoin: Minimal Constant-State Ledger Cryptocurrency

> **Dynamic Vector Commitment (DVC) + BLS Aggregate Signatures + VRF Lottery**
> Constant-state ledger storage, global sync in seconds, decentralized, energy-efficient, and ultra-lightweight.

---

## Why Not Bitcoin? — Comparative Advantages over Bitcoin

| Aspect                    | Bitcoin                                              | YourCoin (This Solution)                                      |
| ------------------------- | ---------------------------------------------------- | ------------------------------------------------------------- |
| **Node Storage**          | >500GB, grows linearly                               | <3MB (prunable), extremely slow linear growth                 |
| **Sync Speed**            | New node sync takes hours to days                    | Global sync completes in just seconds                         |
| **Energy Use**            | PoW, high energy, 10 mins/block                      | VRF+BLS consensus, ultra-low power, 1-2s finality             |
| **Signature Efficiency**  | Each transaction needs individual ECDSA verification | BLS aggregation, highly efficient verification                |
| **Light Node Capability** | SPV needs full node help, high barrier               | Users hold witnesses, light nodes can independently verify    |
| **Programmability**       | Limited scripting, complex features need Layer 2     | Native multisig, HTLCs, etc., on DVC                          |
| **Economic Incentives**   | Mining/fees go to miners                             | Bookkeeping, voting, archiving rewards are system-distributed |
| **Scalability**           | Limited by block size and UTXO                       | Constant storage/compute, supports elastic scaling            |

> **YourCoin is ultra-lightweight, energy-efficient, fast-syncing, and low-barrier**—ideal for resource-constrained or rapid-launch scenarios.

---

## Core Principles

### 1. Dynamic Vector Commitment (DVC)

* Commits the entire balance array into a single group element `C`, using constant storage.
* Each transaction carries "old witness + new witness," requiring no local ledger lookup—stateless verification throughout.
* KZG-DVC updates/opening only need 2 pairings + O(logN) hashes, with fast verification and batchable witnesses.

### 2. BLS Aggregate Signatures

* All block/vote signatures are aggregated into a constant-size (96B) value—one verification for all signers.
* High computational efficiency, bandwidth-saving, and perfect for large-scale distributed deployment.

### 3. VRF Lottery Consensus

* Algorand-like: VRF lottery locally determines bookkeeping/voting rights—no participant lists, Sybil-resistant.
* 1–2s finality, no PoW, ultra-low energy use, strong decentralization.

---

## Ledger Structure and Incentive Mechanism

* **Genesis Account:** Initializes with 60 trillion coins, used only for system distributions (not user operations).
* **Initial Accounts:** Two accounts, each with 25 million coins (e.g., for project founders).
* **Registration Rewards:** First 100k accounts each receive 100k coins, rewards decay after, preventing sybil attacks.
* **Annual Inflation:** 2 trillion new coins minted each year to genesis, batch rewarded to voters/bookkeepers.
* **Block/Vote/Archive Rewards:** 100/1000/100 coins respectively, all paid from genesis.
* **Archive Penalty:** Failed archiving deducts 100 coins, returned to genesis.
* **Staking/Slashing:** Accounts may stake to participate; misbehavior is slashed, rewards go to genesis.
* **IP Registration Limit:** 1 registration per IP; after 1,000 unique IPs, new registrations unlock—strong anti-sybil.
* **Idle Recycling:** Accounts inactive for 50 years are recycled, balances returned to genesis, addresses prioritized for new users.

---

## Ledger Data Structures and Sync Flow

* **Block Header** (≤256B)

  ```
  round: 8B
  C_root: 48B    # Latest DVC commitment
  tx_digest: 32B # Transaction digest
  agg_sig: 96B   # BLS aggregate signature
  vrf_proof: 32B # VRF lottery proof
  ```

* **Transaction Body** is stored externally via IPFS/DHT, header only keeps the CID.
  Tracking headers alone enables validation of all balances, saving space and bandwidth.

* **Sync Flow**

  1. New node downloads the latest K headers (including C\_root).
  2. Samples N historical transactions, fetches bodies+witnesses from archive nodes, finishes lightweight sync in seconds.
  3. Full nodes continuously pull bodies and verify signatures; light nodes need only C\_root and local witness.

---

## Anti-Spam and Fees

* Zero fees: Every transaction requires a witness, so packet size >200B, naturally suppressing spam.
* For stricter control: Optionally require 8ms PoW or burn coins per transaction to keep incentives neutral.

---

## Performance and Resource Requirements

| Metric            | Per-transaction/node cost     |
| ----------------- | ----------------------------- |
| Verification Time | 2 pairings + 5 hashes ≈ 0.5ms |
| Broadcast         | Header 256B + body 200B       |
| Node Storage      | Only 10,000 headers ≈ 2.5MB   |

---

## Project Structure & Module Overview

* `src/main.rs` — Entry point, main loop
* `src/config.rs` — Chain parameters & config
* `src/ledger.rs` — Global balances, DVC commitment & witnesses
* `src/tx.rs` — Transaction structures & validation
* `src/bls.rs` — BLS signature aggregation
* `src/vrf.rs` — VRF lottery
* `src/witness.rs` — Witness generation/cache
* `src/p2p.rs` — P2P gossip discovery
* `src/simple_archive.rs` — DHT/archive storage
* `src/utils.rs` — Utility functions
* `src/error.rs` — Error handling
* `tests/` — Test code

---

## Quick Start (Rust)

```bash
cargo build
cargo run --bin your_coin_bin
```

* On first launch, import an existing BLS key or generate a new one (memory only, not written to disk).
* Data auto-saved in `data/`, each block auto-backed-up to `data/backup/`.
* Archive data uses a built-in DHT; supports IPFS sharding and auto-recovery.
* KZG params specified via `kzg_params.bin`; regenerate to expand account capacity.
* Network params adjustable (see `config.toml`).

---

## GUI Wallet & API

* Desktop wallet: Built with `egui`, auto-lock/unlock, simple transfer interface.
* RPC API: Query balances, submit transactions, easy integration.
* Monitoring: Built-in Prometheus support for on-chain visual ops.

---

## Typical Development & Deployment Roadmap

| Stage   | Key Task                                         | Toolchain                    |
| ------- | ------------------------------------------------ | ---------------------------- |
| PoC-0   | DVC in Rust (balances→KZG)                       | Arkworks + bls12-381         |
| PoC-1   | Transaction witnesses → WASM/web wallet          | wasm-bindgen                 |
| PoC-2   | VRF+BLS+P2P Gossip                               | libp2p-QUIC                  |
| Testnet | 1s/round, 1k TPS benchmark                       | k8s + Prometheus             |
| Mainnet | Archive rewards, anti-spam, parameter governance | On-chain voting (simple DSL) |

---

## Potential Risks & Mitigations

| Risk                      | Solution                                                              |
| ------------------------- | --------------------------------------------------------------------- |
| Witness expiration        | Wallet auto-refreshes via O(logN) hash                                |
| Data availability         | IPFS + Reed-Solomon sharding, archive rewards                         |
| KZG trusted setup         | MPC ceremony or Halo-KZG (transparent setup)                          |
| VRF weight centralization | Low-barrier staking + VRF draw frequency control + dynamic thresholds |

---

## In One Sentence

> **Compress the global balance array into a single 48B commitment, use VRF+BLS ultra-minimal consensus, and let every user independently and securely join and verify the digital currency world!**

---

For source code, tests, or suggestions, feel free to Star and PR!

If you need an English version or more technical detail, just ask. This version can be pasted directly into README.md—no further adjustment needed.

---

# YourCoin — Minimal Ledger-Root Digital Currency

A minimal cryptocurrency using \[Dynamic Vector Commitment (DVC) + BLS aggregate signatures + VRF lottery]. The goal is ultimate lightness—no miners, constant-size ledger, instant sync and verification for any node worldwide.

## Project Structure

* `src/main.rs` — Entry point, main loop and node initialization
* `src/config.rs` — All runtime parameters and chain config
* `src/ledger.rs` — Global balances array, DVC commitment & witnesses
* `src/tx.rs` — Transaction structure, witness validation & execution
* `src/bls.rs` — BLS aggregation and verification logic
* `src/vrf.rs` — VRF lottery implementation
* `src/witness.rs` — Witness generation/refresh
* `src/p2p.rs` — P2P message sync and discovery
* `src/simple_archive.rs` — Transaction body storage (built-in DHT)
* `src/utils.rs` — Utilities and helpers
* `src/error.rs` — Unified error types
* `tests/` — Test code

## Core Features

* Ledger compressed into a single commitment root, constant storage
* Each transaction self-contained with witness, stateless verification
* No mining, VRF lottery + BLS aggregate consensus
* Full/light nodes can join at any time
* Compatible with Rust across platforms, supports WASM wallet

## Quick Start

```bash
cargo build
cargo run --bin your_coin_bin
```

After launch, the program asks whether to import an existing BLS secret key or press Enter to generate a new one.
If generating a new key, a 32-byte hex secret will be shown and require confirmation—you must save it, as the key remains only in memory and is not written to `node.key`.
Archive data uses a built-in Kademlia DHT; you can change `archive_listen` address in `config.toml`.
To connect to other archive nodes, fill in their `Multiaddr` in the `archive_boot_nodes` list.

Node data is auto-saved to `data/` and backed up to `data/backup/` after each block. If you need to restore, ensure the node is stopped or the DB is closed, otherwise file locks may cause recovery to fail.

### KZG Parameter File

The `config.kzg_params_path` option points to the KZG trusted setup file; the repo includes `kzg_params.bin` with its SHA-256 in `config.kzg_params_hash`. All nodes and tests should use the same file.

To regenerate parameters, run:

```bash
cargo run --bin gen_params [degree]
```

Here, `degree` is optional and controls the supported polynomial degree (max account count).
Default is 64. For more accounts, use a larger value and distribute the new `kzg_params.bin` and hash to all nodes.

This command uses `OsRng` for secure randomness, prints the SHA-256 hash on completion. Fill this into `config.kzg_params_hash` and sync the new file to all nodes.

### P2P Network Tuning

`config.toml` adds network tuning parameters for large-scale Gossip stability:

```toml
max_known_addrs = 10000       # Max tracked node addresses
gossip_heartbeat_secs = 1     # Gossipsub heartbeat interval
gossip_mesh_n = 64            # Target mesh size
gossip_mesh_n_low = 32        # Min mesh size
gossip_mesh_n_high = 96       # Max mesh size
```

Tune these values before launch based on network size; higher values increase memory/bandwidth use.

## GUI Wallet (egui)

The wallet GUI uses an `egui` desktop window, started automatically with the node:

```bash
cargo run --bin your_coin_bin
```

The UI first shows a key import/generation page; after confirming the key is saved, you enter the main wallet.
It auto-locks after 60 seconds of inactivity—unlock to continue. The popup window shows balances, and you can enter the target index and amount to transfer.

## Running Tests

First build will fetch and build dependencies like libp2p and arkworks; this may take a few minutes.

```bash
cargo test
```

### End-to-End Test

`tests/integration.rs` has `test_end_to_end_transfer_and_archive` marked with `#[ignore]`, so run it explicitly:

```bash
cargo test test_end_to_end_transfer_and_archive -- --ignored
```









# YourCoin：极简常数状态账本数字货币

> **Dynamic Vector Commitment (DVC) + BLS聚合签名 + VRF抽签**
> 账本状态恒定存储，全网同步数秒完成，去中心化、高能效、极致轻量。



## 为什么不是比特币？——与比特币的对比优势

| 维度        | 比特币               | YourCoin（本方案）         |
| --------- | ----------------- | --------------------- |
| **节点存储**  | >500GB 持续线性增长     | <3MB 可裁剪，极慢线性增长       |
| **同步速度**  | 新节点同步需数小时\~数天     | 全网同步只需几秒              |
| **能耗**    | PoW高能耗，10分钟/块     | VRF+BLS共识，能耗极低，1-2秒终局 |
| **签名效率**  | 每笔需独立ECDSA验签      | BLS聚合签名，验证高效          |
| **轻节点能力** | SPV需全节点协助，门槛较高    | 用户自持见证，轻节点独立验证        |
| **可编程性**  | 脚本有限，复杂功能需Layer 2 | 可在DVC上原生多签、HTLC等      |
| **经济激励**  | 挖矿激励/手续费分矿工       | 记账、投票、归档激励由系统分发       |
| **扩容性**   | 受区块体积和UTXO约束      | 存储、计算常数级别，支持弹性扩容      |

> **YourCoin主打极致轻量、能效高、同步快、用户门槛低**，适合资源受限或需要极快启动的场景。



## 核心原理

### 1. 动态向量承诺（DVC）

* 将所有余额数组一次性承诺为一个群元素`C`，常数空间存储。
* 每笔转账携带“旧见证+新见证”，无需节点本地查账本，全程无状态校验。
* KZG-DVC更新/开盒只需2次pairing+O(logN)哈希，验证极快，见证可批量聚合。

### 2. BLS聚合签名

* 所有区块/投票签名聚合为常数大小（96B），1次验证判定全体签名有效。
* 计算高效，节省带宽，非常适合大规模分布式部署。

### 3. VRF抽签共识

* 类Algorand，节点本地VRF抽签产生记账/投票权，无需名单、抗女巫。
* 1\~2秒终局，无需PoW，能耗极低，去中心化强。



## 帐本结构与激励机制

* **创世账户**：初始化600000亿币，仅作系统分配，不可人为操作。
* **初始账户**：两个账户，每个2500万币（可指定项目创始人）。
* **注册奖励**：前10万账户每个奖励10万币，后续依次递减，防止刷号。
* **年度增发**：每年自动向创世账户增发20000亿币，分批奖励给参与投票/记账者。
* **出块/投票/归档奖励**：分别100币/1000币/100币，全部由创世账户统一支付。
* **归档惩罚**：归档失败扣100币归还创世账户。
* **质押/斩仓**：账户可质押参与记账/共识，违规斩仓直接扣罚返还创世账户。
* **注册IP限制**：每IP一次注册，累计1000个独立IP注册后可解锁新注册，强力反刷号。
* **闲置回收**：50年未动账户自动回收，余额返还创世账户，地址优先分配新用户。



## 账本数据结构与同步流程

* **区块头Header**（≤256B）

  ```
  round: 8B
  C_root: 48B    # 最新DVC承诺
  tx_digest: 32B # 交易摘要
  agg_sig: 96B   # BLS聚合签名
  vrf_proof: 32B # VRF抽签证明
  ```

* **正文交易**外链IPFS/DHT，Header仅存CID。
  只需跟踪区块头，即可验证全部余额，节省空间与带宽。

* **同步流程**

  1. 新节点下载最近K个Header（含最新C\_root）。
  2. 抽样N笔旧交易，向归档节点取正文+见证复验，数秒完成轻量同步。
  3. 全节点需持续拉取正文和校验签名，轻节点只需C\_root和本地见证。



## 防垃圾与费用

* 零手续费：因每笔交易需见证，数据包>200B，自然抑制Spam。
* 如需更严控：可要求8ms哈希难度（PoW）、或每笔销毁部分币，保持激励中性。



## 性能与资源需求

| 维度   | 单笔/单节点开销              |
| ---- | --------------------- |
| 验证时间 | 2次pairing+5次哈希 ≈0.5ms |
| 广播量  | Header 256B+正文200B    |
| 节点存储 | 只保留1万轮Header≈2.5MB    |



## 项目结构与模块分布

* `src/main.rs` —— 启动入口，主循环
* `src/config.rs` —— 链参数与配置
* `src/ledger.rs` —— 全局余额、DVC承诺与见证
* `src/tx.rs` —— 交易结构与校验
* `src/bls.rs` —— BLS聚合签名
* `src/vrf.rs` —— VRF抽签
* `src/witness.rs` —— 见证生成/缓存
* `src/p2p.rs` —— P2P Gossip发现
* `src/simple_archive.rs` —— DHT/归档存储
* `src/utils.rs` —— 辅助函数
* `src/error.rs` —— 错误处理
* `tests/` —— 测试代码



## 快速启动（Rust）

```bash
cargo build
cargo run --bin your_coin_bin
```

* 首次运行可导入已有BLS密钥或生成新密钥（只存内存，不写磁盘）。
* 数据自动保存`data/`，每区块自动备份`data/backup/`。
* 归档数据采用内置DHT，支持IPFS分片、自动恢复。
* KZG参数通过`kzg_params.bin`指定，若需扩展账户数可重新生成。
* 网络参数可调节（见`config.toml`）。



## 图形钱包与API

* 桌面钱包：`egui`实现，自动锁定/解锁，简单转账界面。
* RPC接口：查询余额、提交交易，方便集成。
* 度量监控：内嵌Prometheus支持，便于链上可视化运维。



## 典型开发与部署路线

| 阶段      | 关键任务                  | 工具链                  |
| ------- | --------------------- | -------------------- |
| PoC-0   | Rust实现DVC（余额→KZG-DVC） | Arkworks + bls12-381 |
| PoC-1   | 交易见证→WASM/网页钱包        | wasm-bindgen         |
| PoC-2   | VRF+BLS+P2P Gossip    | libp2p-QUIC          |
| Testnet | 1秒/轮，1k TPS压测         | k8s + Prometheus     |
| 主网      | 归档奖励、防垃圾、参数治理上线       | 链上投票合约（简化DSL）        |



## 潜在风险与应对

| 风险                | 对策                          |
| ----------------- | --------------------------- |
| 见证失效              | 钱包自动后台刷新O(logN)哈希           |
| 数据可用性             | IPFS+Reed-Solomon分片，归档奖励    |
| KZG trusted setup | MPC Ceremony或Halo-KZG（透明设置） |
| VRF权重集中           | 低门槛质押+VRF抽签频率控制+流动阈值        |



## 一句话总结

> **把全球余额数组压成一个48B向量承诺，用VRF+BLS极简共识，每个用户都能轻松、独立、安全地参与和验证数字货币世界！**



如需源码、测试、或有任何改进建议，欢迎Star与PR！



如需英文版或更详细技术细节可补充。这个版本可直接粘贴进README.md，无需二次调整。




# YourCoin —— 极简账本根数字货币

这是一个采用【动态向量承诺（DVC）+ BLS 聚合签名 + VRF 抽签】的极简数字货币实现。目标极致轻量、无需传统矿工、账本体积常数级，全网任意节点均可快速同步和验证。

## 项目结构

- `src/main.rs` —— 启动入口，主循环和节点初始化
- `src/config.rs` —— 各类运行参数与链配置
- `src/ledger.rs` —— 全局余额数组、DVC承诺与见证
- `src/tx.rs` —— 交易数据结构、见证校验与执行
- `src/bls.rs` —— BLS聚合签名与验证逻辑
- `src/vrf.rs` —— VRF抽签机制实现
- `src/witness.rs` —— 见证生成/刷新
- `src/p2p.rs` —— P2P网络消息同步与发现
- `src/simple_archive.rs` —— 交易正文外链存储（内置DHT）
- `src/utils.rs` —— 工具与辅助函数
- `src/error.rs` —— 统一错误类型
- `tests/` —— 测试代码

## 核心特性

- 账本压缩为单一承诺根，常数存储
- 每笔交易自带见证，零本地状态验证
- 无需挖矿，VRF抽签+BLS聚合共识
- 全节点/轻节点随时加入
- 兼容Rust全平台、支持WASM钱包

## 快速启动

```bash
cargo build
cargo run --bin your_coin_bin
```

运行后程序会询问是否导入已有 BLS 私钥，或直接回车生成新密钥。
若生成新密钥，将在终端显示 32 字节十六进制私钥并要求确认已保存，随后密钥只存在于内存中，不再写入 `node.key` 文件。
归档数据通过内置的 Kademlia DHT 存储，可在 `config.toml` 修改 `archive_listen` 地址。
若要连接其他归档节点，可在 `archive_boot_nodes` 列表填写对方的 `Multiaddr`。

节点数据会自动保存到 `data/` 目录，并在每个区块产生后备份到 `data/backup/`，若意外丢失可从备份目录恢复。
恢复前请确保节点已停止或数据库文件已关闭，否则文件可能被锁定导致恢复失败。

### KZG 参数文件

配置项 `config.kzg_params_path` 指向 KZG 可信设置文件，本仓库已附带 `kzg_params.bin`，其 SHA-256 值在 `config.kzg_params_hash` 中给出。所有节点与测试均应使用该同一文件。

如需重新生成参数，可运行：

```bash
cargo run --bin gen_params [degree]
```

其中 `degree` 可选，用于控制生成的 KZG 参数支持的多项式最大度数，
默认为 64。若需要支持更多账户，可传入更大的值，并将生成的
`kzg_params.bin` 与其哈希分发到所有节点。

该命令会使用 `OsRng` 从操作系统获取安全随机性，并在生成完毕后打印文件的 SHA-256 值。请将该值填入 `config.kzg_params_hash`，并将新的 `kzg_params.bin` 同步到所有节点。

### P2P 网络扩展参数

`config.toml` 中新增了一组可调节的网络参数，用于在大量节点时保持 Gossip 稳定：

```toml
max_known_addrs = 10000       # 记录的最大节点地址数
gossip_heartbeat_secs = 1     # gossipsub 心跳间隔
gossip_mesh_n = 64            # 目标 mesh 大小
gossip_mesh_n_low = 32        # 最小 mesh 大小
gossip_mesh_n_high = 96       # 最大 mesh 大小
```

可根据实际网络规模在启动前修改这些值，数值越大，内存与带宽开销也越高。

## 图形界面钱包 (egui)


钱包界面基于 `egui` 的桌面窗口，运行节点时会自动启动：

```bash
cargo run --bin your_coin_bin
```

启动后界面将先显示密钥输入或生成页面，确认保存密钥后进入钱包主界面。
界面在60秒无操作后会自动上锁，解锁后即可继续操作。弹出的窗口中显示余额，可输入目标索引与数量进行转账。

## 运行测试

首次编译会拉取并构建诸如 libp2p 与 arkworks 等依赖，整体时间可能需要数分钟。

```bash
cargo test
```

### End-to-end 测试

`tests/integration.rs` 的 `test_end_to_end_transfer_and_archive` 使用 `#[ignore]` 标记，需要显式启用：

```bash
cargo test test_end_to_end_transfer_and_archive -- --ignored
```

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

* The fixed genesis committee rotates proposers. A VRF proof gates proposal eligibility.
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

## Development modes

This is an experimental ledger. Use test keys and fresh data directories. The performance targets below are not verified production guarantees.

Local mode runs the wallet or a headless transaction processor. Setting `initial_stakes` disables the local producer. For each validator run `your_coin_bin --validator-public < /protected/validator.hex` with its own 32-byte hex BLS secret. Configure BLS keys in `initial_balances` and compressed `validator_vrf_keys` in stake order. Use the desktop signer or `your_coin_bin --validator-stdin < /protected/validator.hex`. Keep clocks synchronized and use identical genesis settings, independent storage and reachable TCP boot peers.

Protocol v2 requires strictly more than two thirds of distinct validators for prepare and commit. Reconnecting peers replay certified blocks in order. History grows with the chain. Back up old data and start a fresh test network when upgrading from unsigned history. This experimental protocol assumes fewer than one third Byzantine validators and eventual connectivity. It has no formal audit or public WAN benchmark.

Build with `./web/build.sh` and run the node from the repository root. Open `http://127.0.0.1:31002/wallet/` with a trusted node, a private RPC API key and an existing test account. The browser signs locally and checks receipts via same-origin RPC.

Read the governance epoch with authenticated `GET /governance`. Submit a JSON-encoded `GovProposal::for_epoch` to `POST /governance`. Old command-only signatures are incompatible. Voting counts distinct valid genesis keys, with a two-thirds threshold rounded up.

For the in-memory web demo, install the Rust `wasm32-unknown-unknown` target, wasm-bindgen-cli 0.2.100 and a WASM C compiler. Run `./web/build.sh` and serve the `web` directory over local HTTP. Run `python3 web/smoke.py` with Playwright and Chromium for a browser check. Reloading resets the demo. No real transactions are submitted.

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

Use **Generate** in the desktop wallet or enter an existing BLS secret key. Save a newly generated key securely before clicking **Continue**. It is kept in memory.

For local development without a desktop, run `cargo run --locked --bin your_coin_bin -- --headless` from the repository root. This runs RPC, metrics, local transaction processing and the archive without joining multi-node consensus. Stop with Ctrl+C. Check `GET /metrics` on loopback port 9100 and `GET /balance/1` on loopback port 31002 with the `x-api-key` header. The bundled RPC default is for local testing only.

The node requires `config.toml`. Omitted fields inherit defaults. Unknown fields, malformed values and conflicting ports stop startup. Keep private configuration outside version control.

Archive data uses a built-in Kademlia DHT; you can change `archive_listen` address in `config.toml`.
To connect to other archive nodes, fill in their `Multiaddr` in the `archive_boot_nodes` list.

Node data is auto-saved to `data/` and backed up to `data/backup/` after each block. If you need to restore, ensure the node is stopped or the DB is closed, otherwise file locks may cause recovery to fail.

### KZG Parameter File

The `config.kzg_params_path` option points to the KZG trusted setup file; the repo includes `kzg_params.bin` with its SHA-256 in `config.kzg_params_hash`. All nodes and tests should use the same file.

To regenerate parameters, run:

```bash
cargo run --locked --bin gen_params -- 64 new_params.bin
```

The arguments are the maximum polynomial degree (default 64, minimum 2) and a **new** file path (default `kzg_params.bin`). Existing files are never overwritten. Use a power of two covering the account count. For a new development network, distribute the same file to all nodes and set `kzg_params_path` and `kzg_params_hash` to its path and printed SHA-256. Changing parameters invalidates existing commitments.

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

* 创世委员会按时间槽轮换提议者，通过绑定的 VRF 公钥验证提议资格。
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



## 本地开发与验证

本项目仍是实验性实现。下文中的性能指标和架构目标未经公网压测。请使用测试密钥和独立的数据目录。

### 节点模式

* 默认启动桌面钱包并在本地处理交易。使用 `cargo run --locked --bin your_coin_bin -- --headless` 可在无桌面环境启动本地节点。两种本地模式都不需要验证者密钥。
* 多节点实验需要在每台机器的 `config.toml` 中设置相同、顺序一致的 `initial_balances` 和 `initial_stakes`，并通过 `boot_nodes` 指定对等节点地址。例如 `initial_stakes = [[1, 10], [2, 10]]` 表示账户 1、2 分别从初始余额中质押 10。请事先将两个账户地址替换为自己控制的压缩 BLS 公钥十六进制串。账户 0 保留给创世池。
* 每个验证者分别执行 `target/debug/your_coin_bin --validator-public < /protected/validator.hex`。文件只允许节点用户读取，内容是一行 32 字节 BLS 私钥的十六进制编码。将输出的 BLS 公钥填入对应账户，按质押列表顺序设置 `validator_vrf_keys = ["账户1的VRF公钥", "账户2的VRF公钥"]`。每个 VRF 公钥均为 33 字节压缩点的十六进制编码。切勿使用测试脚本中的公开密钥对。
* 分别配置可达的对端，例如 `boot_nodes = ["/ip4/192.0.2.10/tcp/31001"]`，将示例地址替换为真实对端。只对外开放所需的 P2P 端口。各节点保持时钟同步，使用独立工作目录、数据库和 P2P 身份。桌面导入对应密钥即可参与，锁定后停止参与。服务器使用 `target/debug/your_coin_bin --validator-stdin < /protected/validator.hex`。普通 `--headless` 只用于无质押的本地模式。
* 协议 v2 使用固定委员会，每人一票。提议者按时间槽轮换，VRF 证明绑定父状态和时间槽。准备和提交均要求严格超过三分之二的独立签名，四节点至少三票。投票前持久化记录，超时不会解除已有锁。不要在多个实例复用签名密钥，也不要回滚投票数据库。
* 节点会重拨并从下一高度逐块请求历史，验证父状态、提议、提交签名和交易后，再原子写入账本、回执和证书。分区中票数不足的一侧停止提交，重连后可向保有完整历史的节点追块。历史占用随区块数增长。旧版缺少证书，升级前请备份并使用新目录和一致的创世配置建立新测试网。不会自动覆盖相冲突的已确认历史。
* 安全假设包括拜占庭验证者少于三分之一、投票记录可靠、网络最终恢复通信。当前仅经过本地多节点场景测试，尚无形式化证明、安全审计或公网长时间压测。

### 治理

本机 RPC 默认端口为 31002。以下请求都需要 `x-api-key` 请求头。

* `GET /governance` 返回当前治理轮次 `epoch` 和已通过的命令。治理轮次独立于出块轮次。
* 使用 `GovProposal::for_epoch(账户索引, epoch, 命令, &密钥对)` 在本地签名，再将序列化后的 JSON 提交至 `POST /governance`。请求体包含 `proposer`、`epoch`、`cmd`、`sig`，不包含私钥。成功响应表示已进入交易池。
* 选民为初始账户中有效且唯一的 BLS 公钥。每个公钥对同一命令计一次，达到向上取整的三分之二后执行，轮次递增并清空上一轮待决票。旧版只签署命令的选票需要重新签名。可用 `set_block_time_secs 3` 测试。

### 钱包与浏览器

桌面私钥默认隐藏。生成新密钥后请安全备份并确认，再点击 **Continue**。**Lock wallet** 或 `auto_lock_secs` 秒无操作会清空当前会话。默认是 60 秒。钱包不会自动保存私钥。

**连接节点**。在项目根目录执行下面的构建和启动命令，访问 `http://127.0.0.1:31002/wallet/`。先在 `config.toml` 设置独立的随机 `rpc_api_key`，并在首次初始化时配置自己持有的测试账户公钥。页面输入 API 密钥和该账户私钥，浏览器核对账户状态承诺、构建见证并本地签名，提交后按交易 ID 查询回执。60 秒无操作自动锁定。页面代码由节点提供，仅可使用可信节点。远程使用时通过 SSH 隧道转发回环 RPC 端口，不要直接公开 RPC。

构建需要支持 WASM 的 Clang 和 llvm-ar，或云环境中已配置的 Zig 工具。

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.100 --locked
./web/build.sh
cargo run --locked --bin your_coin_bin -- --headless
```

执行 `cargo build --locked` 后，可通过 `python3 web/node_smoke.py` 和 `python3 web/node_smoke.py --validator` 分别测试本地处理和单验证者节点的浏览器转账。

**离线演示**。运行 `python3 -m http.server 3000 --bind 127.0.0.1 --directory web` 后打开首页，临时余额在刷新后重置。用 `python3 web/smoke.py` 执行浏览器自动检查，需要 Python Playwright 和 Chromium。该脚本自行启动临时 HTTP 服务。运行 `cargo test --locked -- --include-ignored` 可执行包括本地多节点和广播测试在内的原生套件。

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

在桌面钱包中输入已有的 BLS 私钥，或点击 **Generate** 生成新密钥。密钥只保存在内存中，请先安全备份，再点击 **Continue**。

云端或无桌面环境可在仓库根目录运行 `cargo run --locked --bin your_coin_bin -- --headless`。该模式启动 RPC、监控、本地交易处理和归档，不参与多节点共识。按 Ctrl+C 退出。可在本机 9100 端口请求 `GET /metrics`，在 31002 端口带上 `x-api-key` 请求头查询 `GET /balance/1`。默认 RPC 密钥仅供本地测试。

节点启动需要 `config.toml`。未填写的字段沿用默认值，未知字段、格式错误或端口冲突会阻止启动。请勿将含有私密信息的配置提交到版本库。

归档数据通过内置的 Kademlia DHT 存储，可在 `config.toml` 修改 `archive_listen` 地址。
若要连接其他归档节点，可在 `archive_boot_nodes` 列表填写对方的 `Multiaddr`。

节点数据会自动保存到 `data/` 目录，并在每个区块产生后备份到 `data/backup/`，若意外丢失可从备份目录恢复。
恢复前请确保节点已停止或数据库文件已关闭，否则文件可能被锁定导致恢复失败。

### KZG 参数文件

配置项 `config.kzg_params_path` 指向 KZG 可信设置文件，本仓库已附带 `kzg_params.bin`，其 SHA-256 值在 `config.kzg_params_hash` 中给出。所有节点与测试均应使用该同一文件。

如需重新生成参数，可运行：

```bash
cargo run --locked --bin gen_params -- 64 new_params.bin
```

参数依次为多项式最大度数（默认 64，最小 2）和新文件路径（默认 `kzg_params.bin`）。命令不会覆盖已有文件。建议选用不小于账户数的 2 的幂。搭建新开发网络时，向所有节点分发同一文件，在 `config.toml` 中填写 `kzg_params_path` 和命令输出的 SHA-256 值 `kzg_params_hash`。更换参数会使原来的承诺失效。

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

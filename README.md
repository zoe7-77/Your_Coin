# YourCoin

Experimental Rust ledger with KZG balance witnesses, BLS signatures and a rotating validator committee. [中文说明](#yourcoin-实验性账本)

**v5 requires a fresh test network.** Preserve your old binaries, KZG parameters, configuration and database. Use separate test keys and storage. There is no automatic balance migration.

See the [v5 operator guide](V5.md) for the signed validator lifecycle, epoch selection, slashing, pinned checkpoints, experimental parameter contributions and test commands. The first committee comes from genesis. Every 16 certified blocks the node ranks eligible keys using accumulated VRF outputs and selects up to 32. This is permissioned and susceptible to selective withholding. A trusted checkpoint skips earlier history and requires an independently authenticated SHA-256 digest.

## Core principles

* A KZG commitment summarizes the balance vector. Nodes retain balances, owner keys, nonces and historical certificates. An individual witness has fixed size, while storage grows with accounts and blocks.
* Every transfer carries an input witness and two output witnesses. Validators check proofs against the block's opening state, then apply debits and nonces sequentially.
* Committee members rotate by slot. A VRF proof bound to the parent and validator key gates each proposal. Validators check each vote before combining it. Prepare and commit certificates carry a 96-byte BLS aggregate and a 32-byte signer bitmap. Each signer signs a distinct message including its own public key. Verification work still scales with the signer count.

## Ledger Structure and Incentive Mechanism

* **Genesis Account:** Initializes with 60 trillion coins, used only for system distributions (not user operations).
* **Initial Accounts:** Two accounts, each with 25 million coins (e.g., for project founders).
* **Registration** requires a BLS signature and creates an empty account with a permanent index. Neither IP rewards nor automatic reclamation are active.
* **Fees and rewards** Senders pay the block's opening minimum fee to the pool. A certified block pays 100 units to its proposer if the pool can cover it. Double votes incur a stake penalty. Annual inflation and voting rewards remain experimental helpers.

---

## Synchronization and limits

Each full node requests the next missing certified block, verifies the proposer and votes, and replays the transactions before committing. The optional archive does not replace local history. The RPC transaction queue holds at most 1,024 entries and rejects duplicate signatures. The bundled test setup supports 1,048,576 balance slots across 1,024 shards. This release makes no WAN latency, throughput or storage guarantees.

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

Protocol v5 requires strictly more than two thirds of distinct validators for prepare and commit. Reconnecting peers replay certified blocks in order. History grows with the chain. Back up v1/v2/v3/v4 data and start a **new test network**. There is no automatic migration. The v5 test KZG setup supports 1,048,576 balance slots including the pool. It was generated locally without a multiparty ceremony. This experimental protocol assumes fewer than one third Byzantine members in every elected committee and eventual connectivity. It has no formal audit or public WAN benchmark.

Build with `./web/build.sh` and run the node from the repository root. Open `http://127.0.0.1:31002/wallet/` with a trusted node, a private RPC API key and an existing test account. The browser signs locally and checks receipts via same-origin RPC.

Submit a BLS-signed `Registration::new(ledger.genesis_id(), &key)` as JSON to authenticated `POST /register` or register in the node wallet. Wait for your public key to appear in `GET /wallet/state`. Transfers sign the network identity, recipient key and fee. Transfers in a single block use one pre-state for witness verification, with sequential nonce and balance checks. Each spend signs its starting height and remains eligible for inclusion over the next 16 blocks. Nodes rebuild pending KZG proofs after each commit without changing the signature or receipt ID. Consensus still rejects stale or malformed proofs. A changed fee or consumed nonce invalidates the pending spend.

Read the governance epoch with authenticated `GET /governance`. Submit a JSON-encoded `GovProposal::for_epoch` to `POST /governance`. Old command-only signatures are incompatible. Voting counts distinct valid genesis keys, with a two-thirds threshold rounded up.

For the in-memory web demo, install the Rust `wasm32-unknown-unknown` target, wasm-bindgen-cli 0.2.100 and a WASM C compiler. Run `./web/build.sh` and serve the `web` directory over local HTTP. Run `python3 web/smoke.py` with Playwright and Chromium for a browser check. Reloading resets the demo. No real transactions are submitted.

## Offline signing

Build `cargo build --locked --release --bin yourcoin-wallet`. The offline program reads one passphrase line from a protected pipe or file. Use `new KEY` to create an encrypted backup and `public KEY` to test recovery. The `register KEY CONFIG` and `sign KEY CONFIG SNAPSHOT RECIPIENT_PUBLIC_HEX AMOUNT FEE` commands print signed JSON. Neither command sends it. Pin the genesis configuration independently, verify the recipient and check the snapshot's height and nonce against a trusted node. The balance commitment alone cannot prove freshness or finality.

## Quick Start (Rust)

```bash
cargo build
cargo run --bin your_coin_bin
```

* On first launch, import an existing BLS key or generate a new one (memory only, not written to disk).
* The node saves changed account pages to `data/` and mirrors committed batches to `data/backup-v5/`.
* Optional DHT archiving requires peers.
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
| Witness expiration        | Refresh state and sign again                                |
| Data availability         | IPFS + Reed-Solomon sharding, archive rewards                         |
| KZG trusted setup         | A future multiparty ceremony                          |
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

* Fixed-size commitment to the balance vector
* Full nodes verify transfer witnesses against their local state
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

The first write upgrades legacy v5 account storage to pages. Back up the stopped node before upgrading. Older binaries cannot read the new layout. The wire protocol and checkpoint format remain v5. The local mirror at `data/backup-v5/` is reconciled at startup. Check the logs for failures and maintain a separate offline backup. Never restore a validator from a stale voting lock. See [V5.md](V5.md).

### KZG Parameter File

The `config.kzg_params_path` option points to the KZG trusted setup file; the repo includes `kzg_params.bin` with its SHA-256 in `config.kzg_params_hash`. All nodes and tests should use the same file.

To regenerate parameters, run:

```bash
cargo run --locked --bin gen_params -- 1024 new_params.bin
```

The arguments are the maximum polynomial degree (default 1024, minimum 2) and a **new** file path (default `kzg_params.bin`). Existing files are never overwritten. Use degree 1024 for the two-level tree. For a new development network, distribute the same file to all nodes and set `kzg_params_path` and `kzg_params_hash` to its path and printed SHA-256. Changing parameters invalidates existing commitments.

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









# YourCoin 实验性账本

**v5 需要新建测试网。** 保留旧版本程序、配置、KZG 参数和数据库备份，使用独立的测试密钥和数据目录。旧网余额不会自动迁移。

## 核心原理

* KZG 承诺将余额向量表示为一个群元素，单个账户证明大小固定。节点仍保留完整余额、公钥、nonce 和历史证书，存储量随账户和区块数量增长。
* 转账携带一个输入见证和两个输出见证。同一区块内使用统一的初始状态验证证明，随后按顺序执行扣款和 nonce 检查。
* 轮换委员会按时间槽轮换提议者。VRF 证明绑定父状态和验证者公钥。节点先逐票验签。准备和提交证书都使用 96 字节 BLS 聚合签名和 32 字节签名者位图，另含提议和轮次。每人签署的消息都包含自己的公钥，聚合验证的工作量仍随人数增长。

## 帐本结构与激励机制

* **创世账户**：初始化600000亿币，仅作系统分配，不可人为操作。
* **初始账户**：两个账户，每个2500万币（可指定项目创始人）。
* 新账户需签名注册，初始余额为零。账户编号永久保留。已停用按 IP 发放注册奖励和自动回收闲置账户。
* 发送者向资金池支付本块开始时的最低手续费。每个认证区块在资金池足额时向提议者支付 100 个单位。同一轮次双签会罚没质押。年度增发、投票及归档奖励仍属于实验函数。

## 同步与容量

节点逐块请求缺失的认证历史，核实提议、投票和交易后提交。可选的 DHT 归档不能替代本地历史。交易池最多保留 1,024 笔并按签名去重。随仓库分发的测试参数分两层支持 1,048,576 个余额槽位。尚未验证公网吞吐量、确认延迟和长期存储开销。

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
* 协议 v5 使用轮换委员会，每人一票。提议者按时间槽轮换，VRF 证明绑定父状态和时间槽。准备和提交均要求严格超过三分之二的独立签名，四节点至少三票。投票前持久化记录，超时不会解除已有锁。不要在多个实例复用签名密钥，也不要回滚投票数据库。
* 节点会重拨并从下一高度逐块请求历史，验证父状态、提议、提交签名和交易后，再原子写入账本、回执和证书。分区中票数不足的一侧停止提交，重连后可向保有完整历史的节点追块。历史占用随区块数增长。v1/v2/v3/v4 数据库、签名和证书与 v5 不兼容。升级前请保留原代码、参数和数据库备份，使用独立的新目录和一致的创世配置建立新测试网。没有自动迁移余额。不会自动覆盖相冲突的已确认历史。
* 安全假设包括每届委员会中的拜占庭成员少于三分之一、投票记录可靠、网络最终恢复通信。当前仅经过本地多节点场景测试，尚无形式化证明、安全审计或公网长时间压测。

具体命令、检查点信任边界、可信设置和测试步骤见 [v5 运维指南](V5.md)。

### v5 账户与转账

1. 启动前为各测试网设置不同的 `chain_name` 或 `genesis_time`，并指定私有的随机 `rpc_api_key`。保持创世余额、公钥顺序、质押、VRF、初始治理参数和 KZG 哈希一致。首次启动后这些配置与数据库绑定。修改本地端口或凭据不会改变链标识。
2. 新公钥可在桌面钱包或节点网页点击注册。也可用 `your_coin::tx::Registration::new(ledger.genesis_id(), &key)` 本地签名，序列化为 JSON 后携带 `x-api-key` 提交至 `POST /register`。等待公钥出现在 `GET /wallet/state` 的 `accounts` 中，数组下标即账户编号。验证者模式下需等待接收注册的节点提议并达成共识。新账户没有初始资金或治理权。
3. 转账签名包含链标识、收款公钥、金额、手续费和 nonce。交易池按签名去重，最多 1,024 笔。验证者传播转账、治理票、质押交易和双签证据。区块内的转账证明都以父状态为基准，按顺序扣款和递增 nonce。治理修改手续费从下一块开始生效。转账签名还绑定签名高度。签名后 16 个区块内，交易池可根据完整账本重建待处理交易的 KZG 见证，签名和回执 ID 保持不变。收款人、金额、手续费、nonce 或签名高度不可修改。收到区块时仍严格检验见证。超出窗口、手续费变化或 nonce 已使用会使交易失效。重签前先查询回执。
4. 附带的 1,024 阶参数可分片覆盖 1,048,576 个位置（含创世池），使用本地随机数一次性生成，未经过多方可信设置。钱包和节点仍保存完整余额向量。默认 `vrf_win_limit = 100`，时间槽轮换规则仍限制谁能提议。调低该值会限制每个验证者在 100 个时间槽中的出块数。
5. 浏览器会校验节点发来的余额与承诺是否一致，无法独立鉴定服务端代码和链头真伪。仅连接自己控制的节点，并使用测试密钥。

运行 `cargo test --locked --test ownership` 检查并发转账、手续费、跨链重放、注册扩容和重启后的账户归属。

### 治理

本机 RPC 默认端口为 31002。以下请求都需要 `x-api-key` 请求头。

* `GET /governance` 返回当前治理轮次 `epoch` 和已通过的命令。治理轮次独立于出块轮次。
* 使用 `GovProposal::for_epoch(ledger.genesis_id(), 账户索引, epoch, 命令, &密钥对)` 在本地签名，再将序列化后的 JSON 提交至 `POST /governance`。请求体包含 `proposer`、`epoch`、`cmd`、`sig`，不包含私钥。成功响应表示已进入交易池。
* 选民为初始账户中有效且唯一的 BLS 公钥。每个公钥对同一命令计一次，达到向上取整的三分之二后执行，轮次递增并清空上一轮待决票。旧版选票需要重新签名。可用 `set_block_time_secs 3` 测试。

### 独立离线钱包

在可信设备上构建 `cargo build --locked --release --bin yourcoin-wallet`。运行时不连接节点，无需启动桌面或浏览器。以下路径均为示例。将加密备份与口令分开保管。示例中的口令文件应仅允许本人读取，也可通过密码管理器的管道提供一行高强度口令。不要把口令写进命令行、脚本或仓库。

```sh
W=./target/release/yourcoin-wallet
K=/offline/payer.ycwallet
P=/protected/passphrase
"$W" new "$K" < "$P"
"$W" public "$K" < "$P"
```

* `new` 要求至少 12 个字符，使用 Argon2id 和 ChaCha20-Poly1305 加密，拒绝覆盖已有文件。写入后会重新解密核对公钥。两条命令应打印相同的 BLS 公钥。请另做离线备份并验证恢复。
* 从可信来源准备 `genesis.toml` 和对应的 KZG 文件。仅需保留创世共识设置和正确的本地参数路径，不要复制联网节点的 RPC 密钥或其他秘密。若公钥未注册，执行下方注册命令，将输出带到联网设备提交至带认证的 `POST /register`。等待确认并为账户转入测试资金。
* 从可信节点的 `GET /wallet/state` 保存原始 JSON 为 `state.json`。离线核对高度、nonce、收款公钥及手续费，设置 `RECIPIENT` 为收款方 96 位十六进制公钥。下例转账 8，另付手续费 2。工具核对网络、创世账户、余额承诺、收款公钥和指定手续费。快照本身无法证明链头已确认或仍为最新。

```sh
"$W" register "$K" genesis.toml < "$P" > registration.json
"$W" sign "$K" genesis.toml state.json "$RECIPIENT" 8 2 < "$P" > transfer.json
```

签名成功后只把对应的签名 JSON 带到联网设备。将转账 JSON 原样提交至带认证的 `POST /transfer`。签名文件在有效期内可由任何持有者广播，请妥善保管。交易进入池前若快照已过期，先核实回执和 nonce，再重新获取快照。该工具尚未独立审计。

**验证流程**。执行 `cargo test --locked --test offline_wallet` 测试备份、防覆盖、密码、费用和网络校验。执行 `cargo build --locked` 后再运行 `python3 tests/offline_node_smoke.py`，脚本会在临时目录创建两个加密测试钱包，启动回环节点，验证注册、付款、回执、余额和 nonce。测试结束时临时文件会被清理。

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
* 节点按页保存到 `data/`，并将变更同步到 `data/backup-v5/`。
* 可选的 DHT 归档需要可用对端。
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
| 见证失效              | 刷新状态后重新签名           |
| 数据可用性             | IPFS+Reed-Solomon分片，归档奖励    |
| KZG trusted setup | 后续需多方可信设置 |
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

- 余额向量使用固定大小的承诺根
- 节点使用本地状态验证交易见证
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

首次写入会升级旧版 v5 数据库。先停机备份，旧程序无法读取新布局。节点启动时核对 `data/backup-v5/`，之后同步增量变更。请监控备份错误并保留独立离线副本，详见 [V5.md](V5.md)。
恢复前请确保节点已停止或数据库文件已关闭，否则文件可能被锁定导致恢复失败。

### KZG 参数文件

配置项 `config.kzg_params_path` 指向 KZG 可信设置文件，本仓库已附带 `kzg_params.bin`，其 SHA-256 值在 `config.kzg_params_hash` 中给出。所有节点与测试均应使用该同一文件。

如需重新生成参数，可运行：

```bash
cargo run --locked --bin gen_params -- 1024 new_params.bin
```

参数依次为多项式最大度数（默认 1024，最小 2）和新文件路径（默认 `kzg_params.bin`）。命令不会覆盖已有文件。两层承诺建议选用 1024 阶参数。搭建新开发网络时，向所有节点分发同一文件，在 `config.toml` 中填写 `kzg_params_path` 和命令输出的 SHA-256 值 `kzg_params_hash`。更换参数会使原来的承诺失效。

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

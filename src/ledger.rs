use crate::error::{Result, YourCoinError};
use ark_bls12_381::Bls12_381;
use ark_ec::{pairing::Pairing, CurveGroup};
use ark_ff::{One, PrimeField, Zero};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};

use ark_poly::{
    univariate::DensePolynomial, DenseUVPolynomial, EvaluationDomain, Evaluations,
    GeneralEvaluationDomain,
};
use ark_poly_commit::kzg10::{
    Commitment, Powers, Proof, Randomness, UniversalParams, VerifierKey, KZG10,
};
use ark_poly_commit::PCRandomness;
use lru::LruCache;

/// Archive node reward/punishment amount
pub const ARCHIVE_REWARD: u64 = 100;
/// Reward amount for voting participants during inflation payout
pub const VOTING_REWARD: u64 = 1000;
/// Fixed amount minted into the genesis pool each year
pub const ANNUAL_INFLATION_AMOUNT: u64 = 2_000_000_000_000;

/// 账本承诺参数（只需初始化一次/用全局定值即可）
#[derive(Clone)]
pub struct LedgerParams {
    pub domain_size: usize,
    pub kzg_ck: Powers<'static, Bls12_381>,
    #[allow(dead_code)]
    pub kzg_vk: VerifierKey<Bls12_381>,
}

impl LedgerParams {
    pub fn load_from_file<P: AsRef<std::path::Path>>(path: P, expected_hash: &str) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes, expected_hash)
    }

    fn from_bytes(bytes: &[u8], expected_hash: &str) -> Result<Self> {
        use ark_serialize::CanonicalDeserialize;
        use sha2::{Digest, Sha256};
        let actual = Sha256::digest(&bytes);
        let actual_hex = hex::encode(actual);
        if !expected_hash.is_empty() && actual_hex != expected_hash {
            return Err(YourCoinError::ConfigError(
                "kzg params hash mismatch".into(),
            ));
        }
        let mut cursor = std::io::Cursor::new(&bytes);
        let ck = Powers::<Bls12_381>::deserialize_uncompressed(&mut cursor)
            .map_err(|e| YourCoinError::Unknown(format!("{:?}", e)))?;
        let vk = VerifierKey::<Bls12_381>::deserialize_uncompressed(&mut cursor)
            .map_err(|e| YourCoinError::Unknown(format!("{:?}", e)))?;
        let domain_size = ck.powers_of_g.len() - 1;
        // allow larger KZG parameter files. minimum domain size must be > 0
        if domain_size == 0 {
            return Err(YourCoinError::ConfigError(
                "invalid kzg params domain size".into(),
            ));
        }
        Ok(LedgerParams {
            domain_size,
            kzg_ck: ck,
            kzg_vk: vk,
        })
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Governance {
    pub epoch: u64,
    pub pending: std::collections::BTreeMap<String, std::collections::BTreeSet<Vec<u8>>>,
    // Only persist governed settings, never the node's local credentials.
    pub(crate) commands: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ChainState {
    pub registry: crate::validators::Registry,
    pub tip: [u8; 32],
    pub slot: u64,
    pub wins: std::collections::BTreeMap<usize, usize>,
}

pub const SHARD_WIDTH: usize = 1024;
pub const MAX_ACCOUNTS: usize = SHARD_WIDTH * SHARD_WIDTH;

type BasisCache = LruCache<(usize, usize), (DensePolynomial<Scalar>, Commitment<Bls12_381>)>;

// Cache only successful pairing equations, never transaction authorization.
// Include every public input to KZG10::check, even when a clone changes domain.
#[derive(Hash, Eq, PartialEq)]
struct Opening {
    g: ark_bls12_381::G1Affine,
    gamma: ark_bls12_381::G1Affine,
    h: ark_bls12_381::G2Affine,
    beta: ark_bls12_381::G2Affine,
    root: ark_bls12_381::G1Affine,
    point: Scalar,
    value: u64,
    witness: ark_bls12_381::G1Affine,
    random: Option<Scalar>,
}

pub struct Ledger {
    openings: std::sync::Arc<std::sync::Mutex<LruCache<Opening, ()>>>,
    shards: Vec<Commitment<Bls12_381>>,
    pub(crate) owners: Vec<String>,
    pub(crate) genesis_id: [u8; 32],
    pub chain: ChainState,
    pub governance: Governance,
    pub balances: Vec<u64>,                // 所有账户余额数组
    pub stakes: Vec<u64>,                  // staking balances
    pub nonces: Vec<AtomicU64>,            // 各账户nonce
    pub commitment: Commitment<Bls12_381>, // 当前DVC根
    pub poly: DensePolynomial<<Bls12_381 as Pairing>::ScalarField>,

    // Clones share public basis data only. A preview may have a different
    // interpolation domain than its parent when a registration grows the tree.
    lagrange_cache: std::sync::Arc<std::sync::Mutex<BasisCache>>,

    pub last_active: Vec<u64>,
    pub recycled: Vec<usize>,
    pub last_checked: usize,
    pub current_round: u64,

    /// Number of state-changing ops since last supply check
    ops_since_check: u64,

    /// 当前总供应量，用于不变式校验
    total_supply: u64,

    /// Maximum supported KZG parameters loaded at startup
    pub params: std::sync::Arc<LedgerParams>,
    /// Current domain size used for commitments
    pub domain_size: usize,
    pub config: crate::config::Config,
}

impl Clone for Ledger {
    fn clone(&self) -> Self {
        Self {
            shards: self.shards.clone(),
            chain: self.chain.clone(),
            owners: self.owners.clone(),
            genesis_id: self.genesis_id,
            governance: self.governance.clone(),
            balances: self.balances.clone(),
            stakes: self.stakes.clone(),
            nonces: self
                .nonces
                .iter()
                .map(|n| AtomicU64::new(n.load(Ordering::Relaxed)))
                .collect(),
            commitment: self.commitment,
            poly: self.poly.clone(),
            openings: self.openings.clone(),
            lagrange_cache: self.lagrange_cache.clone(),
            total_supply: self.total_supply,
            params: self.params.clone(),
            domain_size: self.domain_size,
            config: self.config.clone(),
            last_active: self.last_active.clone(),
            recycled: self.recycled.clone(),
            last_checked: self.last_checked,
            current_round: self.current_round,
            ops_since_check: self.ops_since_check,
        }
    }
}

/// 单点更新证明（只需记录索引和差值）
#[allow(dead_code)]
pub struct UpdateProof {
    pub idx: usize,
    pub new_balance: u64,
    pub witness: Proof<Bls12_381>,
    pub branch: Option<(Commitment<Bls12_381>, Proof<Bls12_381>)>,
}

fn kzg_open(
    ck: &Powers<Bls12_381>,
    poly: &DensePolynomial<<Bls12_381 as Pairing>::ScalarField>,
    point: <Bls12_381 as Pairing>::ScalarField,
    rand: &Randomness<
        <Bls12_381 as Pairing>::ScalarField,
        DensePolynomial<<Bls12_381 as Pairing>::ScalarField>,
    >,
) -> Result<Proof<Bls12_381>> {
    use ark_ec::VariableBaseMSM;
    use ark_ff::Zero;
    use ark_poly::Polynomial;

    let (witness_poly, hiding_witness_poly) =
        KZG10::<Bls12_381, DensePolynomial<_>>::compute_witness_polynomial(poly, point, rand)
            .map_err(|e| YourCoinError::Unknown(format!("{:?}", e)))?;

    let mut num_leading_zeros = 0;
    while num_leading_zeros < witness_poly.coeffs.len()
        && witness_poly.coeffs[num_leading_zeros].is_zero()
    {
        num_leading_zeros += 1;
    }
    let coeffs: Vec<_> = witness_poly.coeffs[num_leading_zeros..]
        .iter()
        .map(|s| s.into_bigint())
        .collect();
    let mut w =
        <Bls12_381 as Pairing>::G1::msm_bigint(&ck.powers_of_g[num_leading_zeros..], &coeffs);

    let random_v = if let Some(hiding_poly) = hiding_witness_poly {
        let blinding_p = &rand.blinding_polynomial;
        let blinding_evaluation = blinding_p.evaluate(&point);
        let random_coeffs: Vec<_> = hiding_poly
            .coeffs()
            .iter()
            .map(|s| s.into_bigint())
            .collect();
        w += &<Bls12_381 as Pairing>::G1::msm_bigint(&ck.powers_of_gamma_g, &random_coeffs);
        Some(blinding_evaluation)
    } else {
        None
    };

    Ok(Proof {
        w: w.into_affine(),
        random_v,
    })
}

#[allow(dead_code)]
fn kzg_trim(
    pp: &UniversalParams<Bls12_381>,
    mut supported_degree: usize,
) -> Result<(Powers<'static, Bls12_381>, VerifierKey<Bls12_381>)> {
    if supported_degree == 1 {
        supported_degree += 1;
    }
    let powers_of_g: Vec<_> = pp.powers_of_g[..=supported_degree].to_vec();
    let powers_of_gamma_g: Vec<_> = (0..=supported_degree)
        .map(|i| pp.powers_of_gamma_g[&i])
        .collect();

    use std::borrow::Cow;
    let powers = Powers {
        powers_of_g: Cow::Owned(powers_of_g),
        powers_of_gamma_g: Cow::Owned(powers_of_gamma_g),
    };
    let vk = VerifierKey {
        g: pp.powers_of_g[0],
        gamma_g: pp.powers_of_gamma_g[&0],
        h: pp.h,
        beta_h: pp.beta_h,
        prepared_h: pp.prepared_h.clone(),
        prepared_beta_h: pp.prepared_beta_h.clone(),
    };
    Ok((powers, vk))
}

impl Ledger {
    /// Index of the special genesis pool account
    pub const GENESIS_INDEX: usize = 0;

    /// How often to recompute total supply for sanity check
    const TOTAL_CHECK_INTERVAL: u64 = 1024;

    /// 计算所有余额之和，检查溢出
    fn calc_total_supply(balances: &[u64], stakes: &[u64]) -> Result<u64> {
        let mut sum = 0u64;
        for &b in balances.iter().chain(stakes.iter()) {
            sum = sum.checked_add(b).ok_or(YourCoinError::Overflow)?;
        }
        Ok(sum)
    }

    /// 断言当前总量是否与期望一致
    fn assert_total(&self, expected: u64) -> Result<()> {
        let total = Self::calc_total_supply(&self.balances, &self.stakes)?;
        if total != expected {
            return Err(YourCoinError::Unknown("total supply mismatch".into()));
        }
        Ok(())
    }

    fn adjust_total(&mut self, old: u64, new: u64) -> Result<()> {
        self.total_supply = self
            .total_supply
            .checked_sub(old)
            .ok_or(YourCoinError::Overflow)?
            .checked_add(new)
            .ok_or(YourCoinError::Overflow)?;
        Ok(())
    }

    fn increase_total(&mut self, amt: u64) -> Result<()> {
        self.total_supply = self
            .total_supply
            .checked_add(amt)
            .ok_or(YourCoinError::Overflow)?;
        Ok(())
    }

    fn maybe_assert_total(&mut self) -> Result<()> {
        self.ops_since_check += 1;
        if self.ops_since_check >= Self::TOTAL_CHECK_INTERVAL {
            self.ops_since_check = 0;
            self.assert_total(self.total_supply)
        } else {
            Ok(())
        }
    }

    /// Return commitment key trimmed to the current domain size
    fn ck_for_current_domain(&self) -> Powers<'static, Bls12_381> {
        use std::borrow::Cow;
        Powers {
            powers_of_g: Cow::Owned(self.params.kzg_ck.powers_of_g[..=self.domain_size].to_vec()),
            powers_of_gamma_g: Cow::Owned(
                self.params.kzg_ck.powers_of_gamma_g[..=self.domain_size].to_vec(),
            ),
        }
    }

    /// Return the cached lagrange basis polynomial and commitment for index `idx`
    fn lagrange_basis(
        &mut self,
        idx: usize,
    ) -> Result<(
        DensePolynomial<<Bls12_381 as Pairing>::ScalarField>,
        Commitment<Bls12_381>,
    )> {
        let key = (self.domain_size, idx);
        if let Some(v) = self
            .lagrange_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            return Ok(v.clone());
        }
        type F = <Bls12_381 as Pairing>::ScalarField;
        let domain = GeneralEvaluationDomain::<F>::new(self.domain_size).expect("invalid domain");
        let mut evals = vec![F::zero(); self.domain_size];
        if idx < evals.len() {
            evals[idx] = F::one();
        }
        let poly = Evaluations::from_vec_and_domain(evals, domain).interpolate();
        let ck = self.ck_for_current_domain();
        use rand::rngs::OsRng;
        let (commitment, _rand) =
            KZG10::<Bls12_381, DensePolynomial<_>>::commit(&ck, &poly, None, Some(&mut OsRng))
                .map_err(|e| YourCoinError::Unknown(format!("{:?}", e)))?;
        self.lagrange_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .put(key, (poly.clone(), commitment));
        Ok((poly, commitment))
    }

    fn update_commitment_for_idx(&mut self, idx: usize, old_balance: u64) -> Result<()> {
        if self.needs_rebuild() {
            self.refresh_params_and_commit()?;
            return Ok(());
        }
        let new_balance = self.balances[idx];
        let delta = balance_to_field(new_balance) - balance_to_field(old_balance);
        if delta.is_zero() {
            return Ok(());
        }
        let (idx, delta) = if self.shards.is_empty() {
            (idx, delta)
        } else {
            let shard = idx / SHARD_WIDTH;
            let (_, basis) = self.lagrange_basis(idx % SHARD_WIDTH)?;
            let before = shard_value(shard, &self.shards[shard])?;
            self.shards[shard] += (delta, &basis);
            (shard, shard_value(shard, &self.shards[shard])? - before)
        };
        let (lag_poly, lag_commit) = self.lagrange_basis(idx)?;
        self.poly += (delta, &lag_poly);
        self.commitment += (delta, &lag_commit);
        Ok(())
    }

    fn ensure_idx(&self, idx: usize) -> Result<()> {
        if idx >= self.balances.len() {
            return Err(YourCoinError::InvalidAccount);
        }
        Ok(())
    }

    pub fn capacity(&self) -> usize {
        if self.params.domain_size >= SHARD_WIDTH {
            MAX_ACCOUNTS
        } else {
            self.params.domain_size
        }
    }
    fn needs_rebuild(&self) -> bool {
        self.balances.len() > self.domain_size * self.shards.len().max(1)
    }
    fn ensure_capacity(&self, idx: usize) -> Result<()> {
        let domain = idx
            .checked_add(1)
            .and_then(usize::checked_next_power_of_two)
            .ok_or(YourCoinError::InvalidAccount)?;
        if domain.max(2) > self.capacity() {
            return Err(YourCoinError::ConfigError("kzg params too small".into()));
        }
        Ok(())
    }

    pub fn set_current_round(&mut self, round: u64) {
        if round > self.current_round {
            self.current_round = round;
        }
    }

    pub fn genesis_id(&self) -> [u8; 32] {
        self.genesis_id
    }
    pub fn owners(&self) -> &[String] {
        &self.owners
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn register_owner(&mut self, pk: &[u8]) -> Result<()> {
        let idx = self.balances.len();
        if idx != self.owners.len() {
            return Err(YourCoinError::InvalidAccount);
        }
        self.transfer_from_genesis(idx, 0)?;
        self.owners.push(hex::encode(pk));
        Ok(())
    }

    /// Debit a signed fee to the genesis pool, preserving the total supply.
    pub fn pay(&mut self, from: usize, to: usize, amt: u64, fee: u64) -> Result<()> {
        let debit = amt.checked_add(fee).ok_or(YourCoinError::Overflow)?;
        if self.balances.get(from).copied().unwrap_or(0) < debit {
            return Err(YourCoinError::InsufficientBalance);
        }
        self.transfer(from, to, amt)?;
        if fee != 0 {
            self.transfer(from, Self::GENESIS_INDEX, fee)?;
        }
        Ok(())
    }

    pub fn account_pubkey_bytes(&self, idx: usize) -> Option<Vec<u8>> {
        let addr = self.owners.get(idx)?.as_str();
        hex::decode(addr).ok()
    }

    fn touch(&mut self, idx: usize) {
        if idx >= self.last_active.len() {
            self.last_active.resize(idx + 1, self.current_round);
        }
        self.last_active[idx] = self.current_round;
    }

    /// Account indices are permanent. Keep the maintenance API for older callers.
    pub fn lazy_recycle_accounts(&mut self, _count: usize) -> Result<()> {
        Ok(())
    }
    pub fn lazy_recycle_accounts_dynamic(&mut self) -> Result<()> {
        Ok(())
    }
    pub fn recycle_inactive_accounts(&mut self) -> Result<()> {
        Ok(())
    }

    pub fn new(balances: Vec<u64>, cfg: &crate::config::Config) -> Result<Self> {
        Self::from_accounts(balances, None, cfg)
    }

    /// 新建账本，若提供存储则优先从存储加载余额
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_with_store(
        balances: Vec<u64>,
        store: Option<&crate::storage::Storage>,
        cfg: &crate::config::Config,
    ) -> Result<Self> {
        let _revision = store.map(|s| s.revision()).transpose()?;
        let mut restored = false;
        let balances = if let Some(s) = store {
            if let Some(bs) = s.load_balances()? {
                restored = true;
                bs
            } else {
                balances
            }
        } else {
            balances
        };
        let nonces_from_store = if let Some(s) = store {
            s.load_nonces()?
        } else {
            None
        };
        if restored != nonces_from_store.is_some() {
            return Err(YourCoinError::StorageError(
                "incomplete account snapshot".into(),
            ));
        }
        if !restored
            && store.is_some()
            && !balances
                .iter()
                .copied()
                .eq(cfg.initial_balances.iter().map(|v| v.1))
        {
            return Err(YourCoinError::ConfigError(
                "starting balances differ from genesis".into(),
            ));
        }
        let mut ledger = Self::from_accounts(balances, nonces_from_store, cfg)?;
        if !restored {
            for &(idx, amount) in &cfg.initial_stakes {
                ledger.stake(idx, amount)?;
            }
            for (&(i, _), vrf) in cfg.initial_stakes.iter().zip(&cfg.validator_vrf_keys) {
                ledger.chain.registry.committee.push(i);
                ledger.chain.registry.keys.insert(
                    i,
                    hex::decode(vrf).map_err(|_| YourCoinError::InvalidAccount)?,
                );
            }
        }
        if let Some(store) = store {
            if let Some((stakes, round)) = store.load_stakes()? {
                if stakes.len() != ledger.balances.len() {
                    return Err(YourCoinError::StorageError("stake count mismatch".into()));
                }
                ledger.total_supply = Self::calc_total_supply(&ledger.balances, &stakes)?;
                ledger.stakes = stakes;
                ledger.current_round = round;
            }
            if restored {
                store.restore_owners(&mut ledger)?;
            } else {
                store.initialize(&ledger)?;
            }
            store.restore_metadata(&mut ledger)?;
            ledger.governance = store.load_governance()?;
            for cmd in ledger.governance.commands.values() {
                ledger.config.apply_command(cmd)?;
            }
        }
        Ok(ledger)
    }

    fn from_accounts(
        balances: Vec<u64>,
        nonces_from_store: Option<Vec<u64>>,
        cfg: &crate::Config,
    ) -> Result<Self> {
        // 初始化参数
        if balances.len() > MAX_ACCOUNTS {
            return Err(YourCoinError::InvalidAccount);
        }
        let n = balances.len().next_power_of_two().clamp(2, SHARD_WIDTH); // KZG需要至少2个点
        #[cfg(target_arch = "wasm32")]
        let params = {
            static PARAMS: std::sync::OnceLock<std::sync::Arc<LedgerParams>> =
                std::sync::OnceLock::new();
            if cfg.kzg_params_hash != crate::Config::default().kzg_params_hash {
                return Err(YourCoinError::ConfigError(
                    "unexpected WASM parameters".into(),
                ));
            }
            if let Some(p) = PARAMS.get() {
                p.clone()
            } else {
                let p = std::sync::Arc::new(LedgerParams::from_bytes(
                    include_bytes!("../kzg_params.bin"),
                    &cfg.kzg_params_hash,
                )?);
                let _ = PARAMS.set(p.clone());
                p
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        let params = std::sync::Arc::new(LedgerParams::load_from_file(
            &cfg.kzg_params_path,
            &cfg.kzg_params_hash,
        )?);
        if n > params.domain_size {
            return Err(YourCoinError::ConfigError("kzg params too small".into()));
        }

        let (shards, poly, commitment) = build_tree(&balances, n, &params)?;

        let len = balances.len();
        let stakes = vec![0u64; len];
        let total_supply = Self::calc_total_supply(&balances, &stakes)?;
        let nonces = if let Some(ns) = nonces_from_store {
            if ns.len() != len {
                return Err(YourCoinError::StorageError("account count mismatch".into()));
            }
            ns.into_iter().map(AtomicU64::new).collect()
        } else {
            (0..len).map(|_| AtomicU64::new(0)).collect()
        };
        let last_active = vec![0u64; len];
        let recycled = Vec::new();
        Ok(Self {
            shards,
            chain: ChainState::default(),
            genesis_id: cfg.genesis_id(),
            owners: cfg
                .initial_balances
                .iter()
                .map(|(pk, _)| pk.to_ascii_lowercase())
                .collect(),
            governance: Governance::default(),
            balances,
            stakes,
            nonces,
            commitment,
            poly,
            openings: std::sync::Arc::new(std::sync::Mutex::new(LruCache::new(
                NonZeroUsize::new(2048).unwrap(),
            ))),
            lagrange_cache: std::sync::Arc::new(std::sync::Mutex::new(LruCache::new(
                NonZeroUsize::new(1024).expect("cache size"),
            ))),
            total_supply,
            params,
            domain_size: n,
            config: cfg.clone(),
            last_active,
            recycled,
            last_checked: 0,
            current_round: 0,
            ops_since_check: 0,
        })
    }

    /// 生成账户余额“见证” (即该账户在当前承诺下的证明)
    pub fn gen_witness(&self, idx: usize) -> Result<Proof<Bls12_381>> {
        type F = <Bls12_381 as Pairing>::ScalarField;
        let domain = GeneralEvaluationDomain::<F>::new(self.domain_size).expect("invalid domain");
        self.ensure_idx(idx)?;
        let point = domain.element(idx % self.domain_size);
        let ck = self.ck_for_current_domain();
        let leaf;
        let poly = if self.shards.is_empty() {
            &self.poly
        } else {
            let start = idx / SHARD_WIDTH * SHARD_WIDTH;
            let mut page =
                self.balances[start..self.balances.len().min(start + SHARD_WIDTH)].to_vec();
            page.resize(SHARD_WIDTH, 0);
            leaf = balances_to_poly(&page);
            &leaf
        };
        let proof = kzg_open(&ck, poly, point, &Randomness::empty())?;
        Ok(proof)
    }

    /// 验证某账户余额见证
    #[allow(dead_code)]
    pub fn verify_witness(
        &self,
        idx: usize,
        balance: u64,
        proof: &Proof<Bls12_381>,
    ) -> Result<bool> {
        type F = <Bls12_381 as Pairing>::ScalarField;
        let domain = GeneralEvaluationDomain::<F>::new(self.domain_size).expect("invalid domain");
        if idx >= self.balances.len() {
            return Ok(false);
        }
        let point = domain.element(idx % self.domain_size);
        let root = if self.shards.is_empty() {
            &self.commitment
        } else {
            &self.shards[idx / SHARD_WIDTH]
        };
        let vk = &self.params.kzg_vk;
        let equation = Opening {
            g: vk.g,
            gamma: vk.gamma_g,
            h: vk.h,
            beta: vk.beta_h,
            root: root.0,
            point,
            value: balance,
            witness: proof.w,
            random: proof.random_v,
        };
        if self
            .openings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&equation)
            .is_some()
        {
            return Ok(true);
        }
        let res = KZG10::<Bls12_381, DensePolynomial<_>>::check(
            &self.params.kzg_vk,
            root,
            point,
            balance_to_field(balance),
            proof,
        )
        .map_err(|e| YourCoinError::Unknown(format!("{:?}", e)))?;
        if res {
            self.openings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .put(equation, ());
        }
        Ok(res)
    }

    /// 更新某账户余额，并重新计算commitment
    pub fn update_balance(&mut self, idx: usize, new_balance: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        self.ensure_capacity(idx)?;

        let old = if idx < self.balances.len() {
            self.balances[idx]
        } else {
            0
        };
        self.adjust_total(old, new_balance)?;
        if idx >= self.balances.len() {
            self.balances.resize(idx + 1, 0);
            self.stakes.resize(idx + 1, 0);
            self.nonces.resize_with(idx + 1, || AtomicU64::new(0));
            self.last_active.resize(idx + 1, self.current_round);
        }
        self.balances[idx] = new_balance;
        self.touch(idx);
        self.update_commitment_for_idx(idx, old)?;
        self.maybe_assert_total()
    }

    /// Transfer coins from the genesis pool to an existing account
    pub fn transfer_from_genesis(&mut self, to_idx: usize, amt: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        self.ensure_capacity(to_idx)?;

        if to_idx == Self::GENESIS_INDEX {
            return Ok(());
        }
        let old_genesis = self.balances[Self::GENESIS_INDEX];
        let new_genesis = old_genesis
            .checked_sub(amt)
            .ok_or(YourCoinError::InsufficientBalance)?;

        if to_idx >= self.balances.len() {
            self.balances.resize(to_idx + 1, 0);
            self.stakes.resize(to_idx + 1, 0);
            self.nonces.resize_with(to_idx + 1, || AtomicU64::new(0));
            self.last_active.resize(to_idx + 1, self.current_round);
        }

        let old_to = self.balances[to_idx];
        let new_to = old_to.checked_add(amt).ok_or(YourCoinError::Overflow)?;

        self.balances[Self::GENESIS_INDEX] = new_genesis;
        self.balances[to_idx] = new_to;
        self.touch(Self::GENESIS_INDEX);
        self.touch(to_idx);

        if self.needs_rebuild() {
            self.refresh_params_and_commit()?;
        } else {
            self.update_commitment_for_idx(Self::GENESIS_INDEX, old_genesis)?;
            self.update_commitment_for_idx(to_idx, old_to)?;
        }
        self.maybe_assert_total()
    }

    /// Create a new account funded from the genesis pool
    pub fn create_account_from_genesis(&mut self, amt: u64) -> Result<usize> {
        self.lazy_recycle_accounts_dynamic()?;
        let idx = self.balances.len();
        self.ensure_capacity(idx)?;
        self.transfer_from_genesis(idx, amt)?;
        if idx >= self.last_active.len() {
            self.last_active.resize(idx + 1, self.current_round);
        }
        self.last_active[idx] = self.current_round;
        Ok(idx)
    }

    /// Mint new coins into the genesis pool
    pub fn credit_genesis(&mut self, amt: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        let new_bal = self.balances[Self::GENESIS_INDEX]
            .checked_add(amt)
            .ok_or(YourCoinError::Overflow)?;
        let old = self.balances[Self::GENESIS_INDEX];
        self.increase_total(amt)?;
        self.balances[Self::GENESIS_INDEX] = new_bal;
        self.touch(Self::GENESIS_INDEX);
        self.update_commitment_for_idx(Self::GENESIS_INDEX, old)?;
        self.maybe_assert_total()
    }

    /// Apply archive reward or penalty depending on success
    pub fn apply_archive_result(&mut self, idx: usize, success: bool) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        if success {
            if self.balances[Self::GENESIS_INDEX] >= ARCHIVE_REWARD {
                self.transfer_from_genesis(idx, ARCHIVE_REWARD)?;
            } else {
                return Err(YourCoinError::InsufficientBalance);
            }
        } else if self.balances.get(idx).copied().unwrap_or(0) >= ARCHIVE_REWARD {
            self.transfer(idx, Self::GENESIS_INDEX, ARCHIVE_REWARD)?;
        } else {
            return Err(YourCoinError::InsufficientBalance);
        }
        Ok(())
    }

    /// Return total supply across all accounts
    pub fn total_supply(&self) -> u64 {
        self.total_supply
    }

    /// Apply inflation by minting (numerator/denominator)% of total supply
    pub fn apply_inflation(&mut self, num: u64, denom: u64) -> Result<u64> {
        self.lazy_recycle_accounts_dynamic()?;
        if denom == 0 {
            return Err(YourCoinError::InvalidTx(
                "denominator cannot be zero".into(),
            ));
        }

        let total = self.total_supply;
        let product = total.checked_mul(num).ok_or(YourCoinError::Overflow)?;
        let amt = product / denom;
        self.credit_genesis(amt)?;
        Ok(amt)
    }

    /// Mint a fixed amount into the genesis pool each year and immediately
    /// distribute voting rewards to the given recipients.
    pub fn apply_annual_inflation(&mut self, recipients: &[usize]) -> Result<(u64, usize)> {
        let minted = ANNUAL_INFLATION_AMOUNT;
        self.credit_genesis(minted)?;
        let distributed = self.distribute_voting_rewards(recipients)?;
        Ok((minted, distributed))
    }

    /// Distribute `VOTING_REWARD` from genesis to each recipient
    pub fn distribute_voting_rewards(&mut self, recipients: &[usize]) -> Result<usize> {
        let mut count = 0;
        for &idx in recipients {
            if self.balances[Self::GENESIS_INDEX] < VOTING_REWARD {
                break;
            }
            self.transfer_from_genesis(idx, VOTING_REWARD)?;
            count += 1;
        }
        Ok(count)
    }

    /// Move balance into staking balance
    pub fn stake(&mut self, idx: usize, amt: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        self.ensure_idx(idx)?;
        if self.balances.get(idx).copied().unwrap_or(0) < amt {
            return Err(YourCoinError::InsufficientBalance);
        }
        self.balances[idx] -= amt;
        if idx >= self.stakes.len() {
            self.stakes.resize(idx + 1, 0);
        }
        if let Some(new) = self.stakes[idx].checked_add(amt) {
            self.stakes[idx] = new;
        } else {
            self.balances[idx] += amt;
            return Err(YourCoinError::Overflow);
        }
        self.touch(idx);
        let old = self.balances[idx] + amt;
        self.update_commitment_for_idx(idx, old)?;
        self.maybe_assert_total()
    }

    /// Move stake back to spendable balance
    pub fn unstake(&mut self, idx: usize, amt: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        self.ensure_idx(idx)?;
        if self.stakes.get(idx).copied().unwrap_or(0) < amt {
            return Err(YourCoinError::InsufficientBalance);
        }
        self.stakes[idx] -= amt;
        self.balances[idx] = self.balances[idx]
            .checked_add(amt)
            .ok_or(YourCoinError::Overflow)?;
        self.touch(idx);
        let old = self.balances[idx] - amt;
        self.update_commitment_for_idx(idx, old)?;
        self.maybe_assert_total()
    }

    /// Slash stake due to misbehavior, funds moved to genesis
    pub fn slash(&mut self, idx: usize, amt: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        self.ensure_idx(idx)?;
        if self.stakes.get(idx).copied().unwrap_or(0) < amt {
            return Err(YourCoinError::InsufficientBalance);
        }
        self.stakes[idx] -= amt;
        let old_genesis = self.balances[Self::GENESIS_INDEX];
        self.balances[Self::GENESIS_INDEX] = old_genesis
            .checked_add(amt)
            .ok_or(YourCoinError::Overflow)?;
        self.touch(idx);
        self.touch(Self::GENESIS_INDEX);
        self.update_commitment_for_idx(Self::GENESIS_INDEX, old_genesis)?;
        self.maybe_assert_total()
    }

    /// 更新余额并返回更新证明
    #[allow(dead_code)]
    pub fn update_with_proof(&mut self, idx: usize, new_balance: u64) -> Result<UpdateProof> {
        self.update_balance(idx, new_balance)?;
        self.account_proof(idx)
    }

    pub fn account_proof(&self, idx: usize) -> Result<UpdateProof> {
        let witness = self.gen_witness(idx)?;
        let new_balance = self.balances[idx];
        let branch = if self.shards.is_empty() {
            None
        } else {
            let domain = GeneralEvaluationDomain::<ark_bls12_381::Fr>::new(SHARD_WIDTH).unwrap();
            let shard = idx / SHARD_WIDTH;
            Some((
                self.shards[shard],
                kzg_open(
                    &self.ck_for_current_domain(),
                    &self.poly,
                    domain.element(shard),
                    &Randomness::empty(),
                )?,
            ))
        };
        Ok(UpdateProof {
            branch,
            idx,
            new_balance,
            witness,
        })
    }

    /// 校验更新证明
    #[allow(dead_code)]
    pub fn verify_update_proof(
        new_commit: &Commitment<Bls12_381>,
        proof: &UpdateProof,
        params: &LedgerParams,
    ) -> bool {
        type F = <Bls12_381 as Pairing>::ScalarField;
        let domain = GeneralEvaluationDomain::<F>::new(params.domain_size).expect("invalid domain");
        let new_commit = if let Some((leaf, path)) = &proof.branch {
            if params.domain_size != SHARD_WIDTH || proof.idx >= MAX_ACCOUNTS {
                return false;
            }
            let i = proof.idx / SHARD_WIDTH;
            let Ok(value) = shard_value(i, leaf) else {
                return false;
            };
            if !matches!(
                KZG10::<Bls12_381, DensePolynomial<F>>::check(
                    &params.kzg_vk,
                    new_commit,
                    domain.element(i),
                    value,
                    path
                ),
                Ok(true)
            ) {
                return false;
            }
            leaf
        } else {
            if proof.idx >= params.domain_size {
                return false;
            }
            new_commit
        };
        let point = domain.element(proof.idx % params.domain_size);
        matches!(
            KZG10::<Bls12_381, DensePolynomial<_>>::check(
                &params.kzg_vk,
                new_commit,
                point,
                balance_to_field(proof.new_balance),
                &proof.witness,
            ),
            Ok(true)
        )
    }

    /// 刷新某账户的见证（重新生成）
    #[allow(dead_code)]
    pub fn refresh_witness(&self, idx: usize) -> Result<Proof<Bls12_381>> {
        self.gen_witness(idx)
    }

    /// 多账户批量更新（如转账），idxs = [a, b]，news = [new_a, new_b]
    #[allow(dead_code)]
    pub fn batch_update(&mut self, idxs: &[usize], news: &[u64]) -> Result<()> {
        if idxs.len() != news.len() {
            return Err(YourCoinError::InvalidTx("batch length mismatch".into()));
        }
        let Some(&max_idx) = idxs.iter().max() else {
            return Ok(());
        };
        self.ensure_capacity(max_idx)?;
        self.lazy_recycle_accounts_dynamic()?;

        // Last value wins for repeated indices. Check the final supply before writing.
        let updates: std::collections::BTreeMap<_, _> =
            idxs.iter().copied().zip(news.iter().copied()).collect();
        let mut total = u128::from(self.total_supply);
        for (&i, &value) in &updates {
            total -= u128::from(self.balances.get(i).copied().unwrap_or(0));
            total += u128::from(value);
        }
        self.total_supply = total.try_into().map_err(|_| YourCoinError::Overflow)?;
        if max_idx >= self.balances.len() {
            self.balances.resize(max_idx + 1, 0);
            self.stakes.resize(max_idx + 1, 0);
            self.nonces.resize_with(max_idx + 1, || AtomicU64::new(0));
            self.last_active.resize(max_idx + 1, self.current_round);
        }
        let rebuild = self.needs_rebuild();
        for (i, value) in updates {
            let old = std::mem::replace(&mut self.balances[i], value);
            self.touch(i);
            if !rebuild {
                self.update_commitment_for_idx(i, old)?;
            }
        }
        if rebuild {
            self.refresh_params_and_commit()?;
        }
        self.maybe_assert_total()
    }

    /// 账户间转账
    pub fn transfer(&mut self, from: usize, to: usize, amt: u64) -> Result<()> {
        self.lazy_recycle_accounts_dynamic()?;
        self.ensure_idx(from)?;
        self.ensure_capacity(to)?;
        if self.balances.get(from).copied().unwrap_or(0) < amt {
            return Err(YourCoinError::InsufficientBalance);
        }
        if from == to || amt == 0 {
            return Ok(());
        }

        let new_from = self.balances[from]
            .checked_sub(amt)
            .ok_or(YourCoinError::Overflow)?;
        if to >= self.balances.len() {
            self.balances.resize(to + 1, 0);
            self.stakes.resize(to + 1, 0);
            self.nonces.resize_with(to + 1, || AtomicU64::new(0));
            self.last_active.resize(to + 1, self.current_round);
        }
        let new_to = self.balances[to]
            .checked_add(amt)
            .ok_or(YourCoinError::Overflow)?;
        let old_from = self.balances[from];
        let old_to = self.balances[to];
        self.balances[from] = new_from;
        self.balances[to] = new_to;
        self.touch(from);
        self.touch(to);
        if self.needs_rebuild() {
            // Rebuilding already includes both updated balances.
            self.refresh_params_and_commit()?;
        } else {
            self.update_commitment_for_idx(from, old_from)?;
            self.update_commitment_for_idx(to, old_to)?;
        }
        self.maybe_assert_total()
    }

    fn refresh_params_and_commit(&mut self) -> Result<()> {
        self.domain_size = self
            .balances
            .len()
            .next_power_of_two()
            .clamp(2, SHARD_WIDTH);
        (self.shards, self.poly, self.commitment) =
            build_tree(&self.balances, self.domain_size, &self.params)?;

        Ok(())
    }
}

type Scalar = ark_bls12_381::Fr;
type BalanceTree = (
    Vec<Commitment<Bls12_381>>,
    DensePolynomial<Scalar>,
    Commitment<Bls12_381>,
);

fn shard_value(index: usize, c: &Commitment<Bls12_381>) -> Result<Scalar> {
    use ark_serialize::CanonicalSerialize;
    use sha2::{Digest, Sha256};
    let mut bytes = Vec::new();
    c.serialize_compressed(&mut bytes)
        .map_err(|_| YourCoinError::InvalidCommitment)?;
    let hash = Sha256::new()
        .chain_update(b"YourCoin/shard/v5")
        .chain_update((index as u64).to_le_bytes())
        .chain_update(bytes)
        .finalize();
    Ok(Scalar::from_le_bytes_mod_order(&hash))
}

// The inverse FFT is linear. Applying it once to the monomial SRS gives
// commitments to the Lagrange basis, shared by every page. Balances fit
// in 64 bits, so blst can use shorter scalars than the monomial coefficients.
struct PageBasis(Vec<blst::min_pk::PublicKey>);

impl PageBasis {
    fn new(params: &LedgerParams) -> Result<Self> {
        use ark_ec::AffineRepr;
        use ark_serialize::CanonicalSerialize;
        let domain = GeneralEvaluationDomain::<Scalar>::new(SHARD_WIDTH).unwrap();
        let mut points: Vec<_> = params.kzg_ck.powers_of_g[..SHARD_WIDTH]
            .iter()
            .map(|p| p.into_group())
            .collect();
        domain.ifft_in_place(&mut points);
        let keys = ark_bls12_381::G1Projective::normalize_batch(&points)
            .iter()
            .map(|point| {
                let mut bytes = Vec::with_capacity(48);
                point
                    .serialize_compressed(&mut bytes)
                    .map_err(|_| YourCoinError::InvalidCommitment)?;
                blst::min_pk::PublicKey::from_bytes(&bytes)
                    .map_err(|_| YourCoinError::InvalidCommitment)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self(keys))
    }

    fn commit(&self, values: &[u64]) -> Result<Commitment<Bls12_381>> {
        use ark_serialize::CanonicalDeserialize;
        use blst::MultiPoint;
        let scalars: Vec<_> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let point = self.0[..values.len()]
            .mult(&scalars, 64)
            .to_public_key()
            .to_bytes();
        Commitment::deserialize_compressed(point.as_slice())
            .map_err(|_| YourCoinError::InvalidCommitment)
    }
}

// The second layer commits to ordered, domain-separated hashes of leaf
// commitments. Zero-filled pages share the identity and need no MSM.
fn build_tree(values: &[u64], n: usize, params: &LedgerParams) -> Result<BalanceTree> {
    let commit = |p: &DensePolynomial<Scalar>| {
        KZG10::<Bls12_381, DensePolynomial<Scalar>>::commit(&params.kzg_ck, p, None, None)
            .map(|x| x.0)
            .map_err(|_| YourCoinError::InvalidCommitment)
    };
    let mut leaves = Vec::new();
    let poly = if values.len() <= SHARD_WIDTH {
        let mut page = values.to_vec();
        page.resize(n, 0);
        balances_to_poly(&page)
    } else {
        let mut evals = vec![Scalar::zero(); n];
        // Amortize the group FFT only on dense trees.
        let dense = values
            .chunks(n)
            .filter(|page| page.iter().any(|x| *x != 0))
            .nth(31)
            .is_some();
        let basis = dense.then(|| PageBasis::new(params)).transpose()?;
        for (i, chunk) in values.chunks(n).enumerate() {
            let leaf = if chunk.iter().all(|x| *x == 0) {
                Commitment(Default::default())
            } else if let Some(basis) = &basis {
                basis.commit(chunk)?
            } else {
                let mut page = chunk.to_vec();
                page.resize(n, 0);
                commit(&balances_to_poly(&page))?
            };
            evals[i] = shard_value(i, &leaf)?;
            leaves.push(leaf);
        }
        Evaluations::from_vec_and_domain(evals, GeneralEvaluationDomain::new(n).unwrap())
            .interpolate()
    };
    let root = commit(&poly)?;
    Ok((leaves, poly, root))
}

/// 把余额数组转为多项式（KZG要求用底层字段元素）
fn balances_to_poly(balances: &[u64]) -> DensePolynomial<<Bls12_381 as Pairing>::ScalarField> {
    type F = <Bls12_381 as Pairing>::ScalarField;
    let domain = GeneralEvaluationDomain::<F>::new(balances.len()).expect("invalid domain size");
    let evals: Vec<F> = balances.iter().map(|&v| balance_to_field(v)).collect();
    Evaluations::from_vec_and_domain(evals, domain).interpolate()
}
/// u64 -> 字段元素
fn balance_to_field(v: u64) -> <Bls12_381 as Pairing>::ScalarField {
    <Bls12_381 as Pairing>::ScalarField::from(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ark_poly::univariate::DensePolynomial;
    use ark_poly_commit::kzg10::{Powers, VerifierKey, KZG10};
    use ark_serialize::CanonicalSerialize;
    use rand::thread_rng;
    use std::borrow::Cow;
    use tempfile::NamedTempFile;

    fn gen_temp_config() -> (crate::config::Config, NamedTempFile) {
        // Generate minimal KZG params and write to temp file
        let mut tmp = NamedTempFile::new().unwrap();
        let rng = &mut thread_rng();
        let degree: usize = 8;
        let pp = KZG10::<Bls12_381, DensePolynomial<_>>::setup(degree, false, rng).unwrap();
        let powers_of_g = pp.powers_of_g[..=degree].to_vec();
        let powers_of_gamma_g = (0..=degree).map(|i| pp.powers_of_gamma_g[&i]).collect();
        let powers: Powers<Bls12_381> = Powers {
            powers_of_g: Cow::Owned(powers_of_g),
            powers_of_gamma_g: Cow::Owned(powers_of_gamma_g),
        };
        let vk: VerifierKey<Bls12_381> = VerifierKey {
            g: pp.powers_of_g[0],
            gamma_g: pp.powers_of_gamma_g[&0],
            h: pp.h,
            beta_h: pp.beta_h,
            prepared_h: pp.prepared_h.clone(),
            prepared_beta_h: pp.prepared_beta_h.clone(),
        };
        powers.serialize_uncompressed(&mut tmp).unwrap();
        vk.serialize_uncompressed(&mut tmp).unwrap();

        let cfg = crate::config::Config {
            kzg_params_path: tmp.path().to_string_lossy().into(),
            kzg_params_hash: String::new(),
            ..Default::default()
        };
        (cfg, tmp)
    }

    #[test]
    fn test_ledger_basic() {
        // 3个账户：10, 20, 0
        let balances = vec![10u64, 20, 0];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        // 生成0号账户见证，验证通过
        let proof0 = ledger.gen_witness(0).unwrap();
        assert!(ledger.verify_witness(0, 10, &proof0).unwrap());

        // 从账户0转10到账户1，使其余额变为30
        ledger.transfer(0, 1, 10).unwrap();
        let proof1 = ledger.gen_witness(1).unwrap();
        assert!(ledger.verify_witness(1, 30, &proof1).unwrap());
    }

    #[test]
    fn test_ledger_batch_update() {
        let balances = vec![10u64, 20, 0];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        ledger.credit_genesis(20).unwrap();
        ledger.batch_update(&[0, 2], &[5, 25]).unwrap();
        assert_eq!(ledger.balances, vec![5, 20, 25]);
        let proof2 = ledger.gen_witness(2).unwrap();
        assert!(ledger.verify_witness(2, 25, &proof2).unwrap());
    }

    #[test]
    fn test_update_proof_and_refresh() {
        let balances = vec![10u64, 20, 0];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        let _old_commit = ledger.commitment;
        ledger.transfer(0, 1, 10).unwrap();
        let proof = ledger.update_with_proof(1, 30).unwrap();
        let new_commit = ledger.commitment;
        let params = LedgerParams {
            domain_size: ledger.domain_size,
            kzg_ck: ledger.ck_for_current_domain(),
            kzg_vk: ledger.params.kzg_vk.clone(),
        };
        assert!(Ledger::verify_update_proof(&new_commit, &proof, &params));
        let w = ledger.refresh_witness(1).unwrap();
        assert!(ledger.verify_witness(1, 30, &w).unwrap());
    }

    #[test]
    fn test_resize_on_update() {
        let balances = vec![1u64, 2];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        assert_eq!(ledger.domain_size, 2);
        ledger.credit_genesis(10).unwrap();
        ledger.transfer_from_genesis(5, 10).unwrap();
        assert_eq!(ledger.balances.len(), 6);
        assert_eq!(ledger.domain_size, 8);
        let w = ledger.gen_witness(5).unwrap();
        assert!(ledger.verify_witness(5, 10, &w).unwrap());
    }

    #[test]
    fn test_resize_on_batch_update() {
        let balances = vec![5u64, 0];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        ledger.credit_genesis(110).unwrap();
        ledger.batch_update(&[0, 2, 4], &[5, 50, 60]).unwrap();
        assert_eq!(ledger.balances.len(), 5);
        assert_eq!(ledger.domain_size, 8);
        let w = ledger.gen_witness(4).unwrap();
        assert!(ledger.verify_witness(4, 60, &w).unwrap());
    }

    #[test]
    fn inactive_owners_keep_balances_and_nonces() {
        let balances = vec![100u64, 12];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        let threshold = 50 * (31_536_000 / cfg.block_time_secs);
        ledger.nonces[1].store(7, Ordering::Relaxed);
        ledger.set_current_round(threshold + 1);
        ledger.lazy_recycle_accounts(10).unwrap();
        assert_eq!(ledger.balances[1], 12);
        assert_eq!(ledger.nonces[1].load(Ordering::Relaxed), 7);
        assert!(ledger.recycled.is_empty());
        assert_eq!(ledger.balances[Ledger::GENESIS_INDEX], 100);
        let idx = ledger.create_account_from_genesis(10).unwrap();
        assert_eq!(idx, 2);
    }

    #[test]
    fn test_recycle_accounts_skip_staked() {
        let balances = vec![0u64, 100];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        ledger.stake(1, 100).unwrap();
        let threshold = 50 * (31_536_000 / cfg.block_time_secs);
        ledger.set_current_round(threshold + 1);
        ledger.lazy_recycle_accounts(10).unwrap();
        assert_eq!(ledger.recycled.len(), 0);
        assert_eq!(ledger.stakes[1], 100);
        assert_eq!(ledger.balances[Ledger::GENESIS_INDEX], 0);
    }

    #[test]
    fn transfer_across_domain_boundary_matches_rebuilt_ledger() {
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(vec![100, 20], &cfg).unwrap();
        let original = ledger.commitment;
        ledger.transfer_from_genesis(0, 10).unwrap();
        assert_eq!(ledger.balances, [100, 20]);
        assert_eq!(ledger.commitment, original);
        ledger.transfer(1, 4, 15).unwrap();
        let rebuilt = Ledger::new(vec![100, 5, 0, 0, 15], &cfg).unwrap();
        assert_eq!(ledger.commitment, rebuilt.commitment);
        assert_eq!(ledger.total_supply(), 120);
        let proof = ledger.gen_witness(4).unwrap();
        assert!(ledger.verify_witness(4, 15, &proof).unwrap());
    }

    #[test]
    fn invalid_updates_preserve_balances_and_commitment() {
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(vec![1, u64::MAX - 1], &cfg).unwrap();
        let original = ledger.commitment;
        assert!(ledger.batch_update(&[0, 1], &[0]).is_err());
        assert!(ledger.batch_update(&[0, 1], &[2, u64::MAX]).is_err());
        assert!(ledger.transfer(0, usize::MAX, 1).is_err());
        assert!(ledger.stake(2, 0).is_err());
        assert!(ledger.credit_genesis(1).is_err());
        assert!(ledger.update_balance(0, 2).is_err());
        assert_eq!(ledger.commitment, original);
        assert_eq!(ledger.balances, [1, u64::MAX - 1]);
        ledger.batch_update(&[0, 1], &[2, u64::MAX - 2]).unwrap();
        assert_eq!(ledger.total_supply(), u64::MAX);
    }

    #[test]
    fn test_domain_limit_error() {
        let balances = vec![0u64; 8];
        let (cfg, _tmp) = gen_temp_config();
        let mut ledger = Ledger::new(balances, &cfg).unwrap();
        ledger.credit_genesis(10).unwrap();
        let res = ledger.transfer_from_genesis(8, 1);
        assert!(matches!(res, Err(YourCoinError::ConfigError(_))));
        assert_eq!(ledger.balances.len(), 8);
        assert_eq!(ledger.domain_size, 8);
    }
}

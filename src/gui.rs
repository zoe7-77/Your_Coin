use eframe::{egui, NativeOptions};
use egui::TextStyle;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock};
use zeroize::Zeroize;

use crate::bls::SECRET_KEY_LEN;
use crate::error::{Result, YourCoinError};
use crate::utils::thousands_sep;
use crate::{BlsKeypair, Config, Ledger, Tx, Witness, WitnessCache};

#[derive(Copy, Clone)]
enum Lang {
    En,
}

#[derive(Copy, Clone)]
enum Msg {
    Balance,
    To,
    Amount,
    Transfer,
    Added,
    InvalidAccount,
    AmountError,
    KeyMissing,
    LedgerLockFail,
    PoolLockFail,
}

enum UiStatus {
    Idle,
    Info(String),
    Success(String),
    Error(String),
}

const LANG: Lang = Lang::En;

fn t(msg: Msg) -> &'static str {
    match LANG {
        Lang::En => match msg {
            Msg::Balance => "Balance",
            Msg::To => "To:",
            Msg::Amount => "Amount:",
            Msg::Transfer => "Transfer",
            Msg::Added => "Added to pool",
            Msg::InvalidAccount => "Invalid account",
            Msg::AmountError => "Invalid amount",
            Msg::KeyMissing => "Key not in list",
            Msg::LedgerLockFail => "Ledger lock failed",
            Msg::PoolLockFail => "Pool lock failed",
        },
    }
}

use std::time::{Duration, Instant};
use tokio::sync::watch;

pub fn run_wallet_gui(
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    config: Arc<Config>,
    key_sender: Option<watch::Sender<Option<BlsKeypair>>>,
) -> Result<()> {
    let app = GuiMain::new(ledger, tx_pool, config, key_sender);
    let options = NativeOptions::default();
    eframe::run_native(
        "YourCoin Wallet",
        options,
        Box::new(move |_cc| Box::new(app)),
    )
    .map_err(|e| YourCoinError::Unknown(format!("{:?}", e)))?;
    Ok(())
}

struct KeySetup {
    reveal: bool,
    generated: bool,
    saved: bool,
    input: String,
    status: UiStatus,
}

impl KeySetup {
    fn new() -> Self {
        Self {
            input: String::new(),
            reveal: false,
            generated: false,
            saved: false,
            status: UiStatus::Idle,
        }
    }

    fn update(&mut self, ctx: &egui::Context) -> Option<BlsKeypair> {
        let mut result = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("YourCoin Wallet");
            ui.add_space(10.0);
            ui.label(format!(
                "Enter BLS secret key hex ({} bytes) or generate a new one:",
                SECRET_KEY_LEN
            ));
            let mut field = egui::TextEdit::singleline(&mut self.input)
                .password(!self.reveal)
                .show(ui);
            field.state.clear_undoer();
            field.state.store(ctx, field.response.id);
            ui.checkbox(&mut self.reveal, "Show private key");
            if self.generated {
                ui.checkbox(&mut self.saved, "I saved my new private key securely");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Generate").clicked() {
                    match BlsKeypair::generate() {
                        Ok(kp) => {
                            self.input.zeroize();
                            self.input = hex::encode(&*zeroize::Zeroizing::new(kp.secret_bytes()));
                            self.generated = true;
                            self.saved = false;
                            self.reveal = false;
                            self.status =
                                UiStatus::Info("Generated new key, please save it".into());
                        }
                        Err(e) => {
                            self.status = UiStatus::Error(format!("gen failed: {e}"));
                        }
                    }
                }
                if ui
                    .add_enabled(!self.generated || self.saved, egui::Button::new("Continue"))
                    .clicked()
                {
                    let trimmed = self.input.trim();
                    match hex::decode(trimmed).map(zeroize::Zeroizing::new) {
                        Ok(bytes) if bytes.len() == SECRET_KEY_LEN => {
                            match BlsKeypair::from_bytes(&bytes) {
                                Ok(kp) => result = Some(kp),
                                Err(_) => self.status = UiStatus::Error("invalid key".into()),
                            }
                        }
                        _ => self.status = UiStatus::Error("invalid key".into()),
                    }
                }
            });
            match &self.status {
                UiStatus::Info(m) => {
                    ui.label(egui::RichText::new(m).color(egui::Color32::LIGHT_BLUE));
                }
                UiStatus::Success(m) => {
                    ui.label(egui::RichText::new(m).color(egui::Color32::LIGHT_GREEN));
                }
                UiStatus::Error(m) => {
                    ui.label(egui::RichText::new(m).color(ui.visuals().error_fg_color));
                }
                UiStatus::Idle => {}
            }
        });
        result
    }
}

impl Drop for KeySetup {
    fn drop(&mut self) {
        self.input.zeroize();
    }
}

struct WalletApp {
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    keypair: Option<BlsKeypair>,
    cache: WitnessCache,
    to_input: String,
    amt_input: String,
    status: UiStatus,
}

impl Drop for WalletApp {
    fn drop(&mut self) {
        if let Some(kp) = &mut self.keypair {
            kp.zeroize();
        }
    }
}

impl WalletApp {
    fn new(
        ledger: Arc<RwLock<Ledger>>,
        tx_pool: Arc<Mutex<VecDeque<Tx>>>,
        keypair: BlsKeypair,
    ) -> Self {
        Self {
            ledger,
            tx_pool,
            keypair: Some(keypair),
            cache: WitnessCache::default(),
            to_input: String::new(),
            amt_input: String::new(),
            status: UiStatus::Idle,
        }
    }

    fn show_status(&self, ui: &mut egui::Ui) {
        let success_color = if ui.visuals().dark_mode {
            egui::Color32::LIGHT_GREEN
        } else {
            egui::Color32::DARK_GREEN
        };
        let info_color = if ui.visuals().dark_mode {
            egui::Color32::LIGHT_BLUE
        } else {
            egui::Color32::BLUE
        };
        match &self.status {
            UiStatus::Idle => {}
            UiStatus::Info(msg) => {
                ui.label(
                    egui::RichText::new(msg)
                        .color(info_color)
                        .size(TextStyle::Button.resolve(ui.style()).size)
                        .strong(),
                );
            }
            UiStatus::Success(msg) => {
                ui.label(
                    egui::RichText::new(msg)
                        .color(success_color)
                        .size(TextStyle::Button.resolve(ui.style()).size)
                        .strong(),
                );
            }
            UiStatus::Error(msg) => {
                ui.label(
                    egui::RichText::new(msg)
                        .color(ui.visuals().error_fg_color)
                        .size(TextStyle::Button.resolve(ui.style()).size)
                        .strong(),
                );
            }
        }
    }

    fn my_index(&self) -> Option<usize> {
        let kp = self.keypair.as_ref()?;
        let pk_bytes = kp.public_bytes();
        self.ledger
            .read()
            .ok()?
            .owners()
            .iter()
            .position(|addr| match hex::decode(addr) {
                Ok(bytes) => bytes == pk_bytes,
                Err(_) => false,
            })
    }

    fn current_balance(&self) -> u64 {
        let idx = match self.my_index() {
            Some(i) => i,
            None => return 0,
        };
        let ledger = match self.ledger.read() {
            Ok(l) => l,
            Err(_) => return 0,
        };
        ledger.balances.get(idx).copied().unwrap_or(0)
    }

    fn parse_transfer_inputs(&self) -> core::result::Result<(usize, u64), Msg> {
        let to = if let Ok(i) = self.to_input.trim().parse::<usize>() {
            if i == Ledger::GENESIS_INDEX {
                return Err(Msg::InvalidAccount);
            }
            i
        } else {
            let pk_bytes = hex::decode(self.to_input.trim()).map_err(|_| Msg::InvalidAccount)?;
            self.ledger
                .read()
                .map_err(|_| Msg::LedgerLockFail)?
                .owners()
                .iter()
                .position(|addr| match hex::decode(addr) {
                    Ok(bytes) => bytes == pk_bytes,
                    Err(_) => false,
                })
                .filter(|&i| i != Ledger::GENESIS_INDEX)
                .ok_or(Msg::KeyMissing)?
        };
        let amt = self
            .amt_input
            .parse::<u64>()
            .map_err(|_| Msg::AmountError)?;
        if amt == 0 {
            return Err(Msg::AmountError);
        }
        if Some(to) == self.my_index() {
            return Err(Msg::InvalidAccount);
        }
        Ok((to, amt))
    }

    fn handle_transfer_click(&mut self) {
        let (to, amt) = match self.parse_transfer_inputs() {
            Ok(v) => v,
            Err(m) => {
                self.status = UiStatus::Error(t(m).into());
                return;
            }
        };
        let my_idx = match self.my_index() {
            Some(idx) => idx,
            None => {
                self.status = UiStatus::Error(t(Msg::KeyMissing).into());
                return;
            }
        };
        let (enough, nonce, pi_in, out_from, out_to) = {
            let ledger = match self.ledger.read() {
                Ok(l) => l,
                Err(_) => {
                    self.status = UiStatus::Error(t(Msg::LedgerLockFail).into());
                    return;
                }
            };
            if ledger.balances.get(my_idx).copied().unwrap_or(0) < amt {
                (
                    false,
                    0,
                    vec![],
                    Witness {
                        proof: vec![],
                        account_idx: 0,
                    },
                    Witness {
                        proof: vec![],
                        account_idx: 0,
                    },
                )
            } else {
                let nonce = ledger.nonces[my_idx].load(std::sync::atomic::Ordering::SeqCst);
                let pi_in = match self.cache.get(&ledger, my_idx) {
                    Ok(w) => match w.to_bytes() {
                        Ok(b) => b,
                        Err(e) => {
                            self.status = UiStatus::Error(format!("获取见证失败: {e}"));
                            return;
                        }
                    },
                    Err(e) => {
                        self.status = UiStatus::Error(format!("获取见证失败: {e}"));
                        return;
                    }
                };
                let mut tmp = ledger.clone();
                drop(ledger);
                if let Err(e) = tmp.pay(my_idx, to, amt, tmp.config.min_fee) {
                    self.status = UiStatus::Error(format!("状态更新失败: {e}"));
                    return;
                }
                let out_from = match tmp.gen_witness(my_idx) {
                    Ok(w) => match Witness::from_proof(&w, my_idx) {
                        Ok(res) => res,
                        Err(e) => {
                            self.status = UiStatus::Error(format!("见证生成失败: {e}"));
                            return;
                        }
                    },
                    Err(e) => {
                        self.status = UiStatus::Error(format!("见证生成失败: {e}"));
                        return;
                    }
                };
                let out_to = match tmp.gen_witness(to) {
                    Ok(w) => match Witness::from_proof(&w, to) {
                        Ok(res) => res,
                        Err(e) => {
                            self.status = UiStatus::Error(format!("见证生成失败: {e}"));
                            return;
                        }
                    },
                    Err(e) => {
                        self.status = UiStatus::Error(format!("见证生成失败: {e}"));
                        return;
                    }
                };
                (true, nonce, pi_in, out_from, out_to)
            }
        };
        if !enough {
            self.status = UiStatus::Error(t(Msg::AmountError).into());
        } else {
            let kp = match &self.keypair {
                Some(k) => k,
                None => {
                    self.status = UiStatus::Error(t(Msg::KeyMissing).into());
                    return;
                }
            };
            let Ok(snapshot) = self.ledger.read() else {
                return;
            };
            let tx = match Tx::new(
                &snapshot, my_idx, to, amt, nonce, pi_in, out_from, out_to, kp,
            ) {
                Ok(tx) => tx,
                Err(e) => {
                    self.status = UiStatus::Error(format!("构造交易失败: {e}"));
                    return;
                }
            };
            if let Ok(mut pool) = self.tx_pool.lock() {
                if tx.verify(&snapshot).is_err() || !tx.enqueue(&mut pool) {
                    self.status =
                        UiStatus::Error("无效收款账户、过期交易、重复交易或交易池已满".into());
                    return;
                }
            } else {
                self.status = UiStatus::Error(t(Msg::PoolLockFail).into());
                return;
            }
            self.status = UiStatus::Success(t(Msg::Added).into());
            self.to_input.clear();
            self.amt_input.clear();
        }
    }
}

impl eframe::App for WalletApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading(egui::RichText::new("YourCoin Wallet").strong());
                ui.add_space(10.0);

                ui.label(
                    egui::RichText::new(format!(
                        "{}: {}",
                        t(Msg::Balance),
                        thousands_sep(self.current_balance() as i64)
                    ))
                    .size(TextStyle::Heading.resolve(ui.style()).size)
                    .strong(),
                );
                if let Ok(l) = self.ledger.read() {
                    ui.label(format!(
                        "转账手续费 {} · 签名后 {} 个区块内有效",
                        l.config.min_fee,
                        crate::tx::TRANSFER_WINDOW
                    ));
                    if let Some(key) = &self.keypair {
                        let pk = hex::encode(key.public_bytes());
                        ui.label(format!("BLS {pk}"));
                        if !l.owners().contains(&pk) && ui.button("签名注册零余额账户").clicked()
                        {
                            let tx =
                                Tx::Register(crate::tx::Registration::new(l.genesis_id(), key));
                            if tx.verify(&l).is_ok()
                                && self
                                    .tx_pool
                                    .lock()
                                    .is_ok_and(|mut pool| tx.enqueue(&mut pool))
                            {
                                self.status = UiStatus::Success("注册已提交，等待出块".into());
                            } else {
                                self.status =
                                    UiStatus::Error("注册失败，请检查容量或重复申请".into());
                            }
                        }
                    }
                }
                ui.add_space(16.0);

                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::same(14.0))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(t(Msg::To))
                                .size(TextStyle::Button.resolve(ui.style()).size)
                                .strong(),
                        );
                        let _r1 = ui.text_edit_singleline(&mut self.to_input);
                        ui.add_space(8.0);

                        ui.label(
                            egui::RichText::new(t(Msg::Amount))
                                .size(TextStyle::Button.resolve(ui.style()).size)
                                .strong(),
                        );
                        let _r2 = ui.text_edit_singleline(&mut self.amt_input);
                        ui.add_space(14.0);

                        let valid = self.parse_transfer_inputs().is_ok();
                        if ui
                            .add_enabled(
                                valid,
                                egui::Button::new(
                                    egui::RichText::new(t(Msg::Transfer))
                                        .size(TextStyle::Button.resolve(ui.style()).size)
                                        .strong(),
                                ),
                            )
                            .clicked()
                        {
                            self.handle_transfer_click();
                        }
                    });

                ui.add_space(16.0);

                self.show_status(ui);
            });
        });
    }
}

// --- wrapper ---
enum GuiState {
    Key(KeySetup),
    Wallet(Box<WalletApp>),
}

struct GuiMain {
    last_activity: Instant,
    state: GuiState,
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    config: Arc<Config>,
    key_sender: Option<watch::Sender<Option<BlsKeypair>>>,
}

impl GuiMain {
    fn expire_session(&mut self, timeout: Duration) -> bool {
        let sensitive = match &self.state {
            GuiState::Key(setup) => !setup.input.is_empty(),
            GuiState::Wallet(_) => true,
        };
        if sensitive && self.last_activity.elapsed() >= timeout {
            self.lock();
            return true;
        }
        false
    }

    fn lock(&mut self) {
        if let Some(sender) = &self.key_sender {
            sender.send_replace(None);
        }
        self.state = GuiState::Key(KeySetup::new());
        self.last_activity = Instant::now();
    }

    fn new(
        ledger: Arc<RwLock<Ledger>>,
        tx_pool: Arc<Mutex<VecDeque<Tx>>>,
        config: Arc<Config>,
        key_sender: Option<watch::Sender<Option<BlsKeypair>>>,
    ) -> Self {
        let state = GuiState::Key(KeySetup::new());
        Self {
            state,
            ledger,
            tx_pool,
            config,
            key_sender,
            last_activity: Instant::now(),
        }
    }
}

impl eframe::App for GuiMain {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let timeout = Duration::from_secs(self.config.auto_lock_secs);
        if self.expire_session(timeout) {
            ctx.request_repaint();
            return;
        }
        if ctx.input(|i| !i.events.is_empty()) {
            self.last_activity = Instant::now();
        }
        if self.last_activity.elapsed() < timeout {
            ctx.request_repaint_after(timeout.saturating_sub(self.last_activity.elapsed()));
        }
        let mut lock = false;
        match &mut self.state {
            GuiState::Key(setup) => {
                if let Some(kp) = setup.update(ctx) {
                    if let Some(sender) = &self.key_sender {
                        sender.send_replace(Some(kp.clone()));
                    }
                    self.state = GuiState::Wallet(Box::new(WalletApp::new(
                        self.ledger.clone(),
                        self.tx_pool.clone(),
                        kp,
                    )));
                }
            }
            GuiState::Wallet(app) => {
                egui::TopBottomPanel::top("session").show(ctx, |ui| {
                    lock = ui.button("Lock wallet").clicked();
                });
                if !lock {
                    app.update(ctx, frame);
                }
            }
        }
        if lock {
            self.lock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_lock_clears_signer_and_import_field() {
        let config = Arc::new(Config::default());
        let ledger = Arc::new(RwLock::new(Ledger::new(vec![100], &config).unwrap()));
        let pool = Arc::new(Mutex::new(VecDeque::new()));
        let key = BlsKeypair::generate().unwrap();
        let (sender, receiver) = watch::channel(Some(key.clone()));
        let mut app = GuiMain::new(ledger.clone(), pool.clone(), config.clone(), Some(sender));
        app.state = GuiState::Wallet(Box::new(WalletApp::new(ledger, pool, key)));
        assert!(!app.expire_session(Duration::from_secs(60)));
        assert!(app.expire_session(Duration::ZERO));
        assert!(receiver.borrow().is_none());
        let GuiState::Key(setup) = &mut app.state else {
            panic!("unlocked")
        };
        setup.input.push_str("temporary");
        setup.reveal = true;
        assert!(app.expire_session(Duration::ZERO));
        assert!(
            matches!(&app.state, GuiState::Key(setup) if setup.input.is_empty() && !setup.reveal)
        );
    }
}

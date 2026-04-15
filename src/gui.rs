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

use tokio::sync::oneshot;

pub fn run_wallet_gui(
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    config: Arc<Config>,
    key_sender: oneshot::Sender<BlsKeypair>,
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
    input: String,
    status: UiStatus,
}

impl KeySetup {
    fn new() -> Self {
        Self {
            input: String::new(),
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
            ui.text_edit_singleline(&mut self.input);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Generate").clicked() {
                    match BlsKeypair::generate() {
                        Ok(kp) => {
                            self.input = hex::encode(kp.secret_bytes());
                            self.status =
                                UiStatus::Info("Generated new key, please save it".into());
                        }
                        Err(e) => {
                            self.status = UiStatus::Error(format!("gen failed: {e}"));
                        }
                    }
                }
                if ui.button("Continue").clicked() {
                    let trimmed = self.input.trim();
                    match hex::decode(trimmed) {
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
    config: Arc<Config>,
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
        config: Arc<Config>,
    ) -> Self {
        Self {
            ledger,
            tx_pool,
            keypair: Some(keypair),
            config,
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
        self.config
            .initial_balances
            .iter()
            .position(|(addr, _)| match hex::decode(addr) {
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
        ledger.balances[idx]
    }

    fn parse_transfer_inputs(&self) -> core::result::Result<(usize, u64), Msg> {
        let to = if let Ok(i) = self.to_input.trim().parse::<usize>() {
            if i == Ledger::GENESIS_INDEX {
                return Err(Msg::InvalidAccount);
            }
            i
        } else {
            let pk_bytes = hex::decode(self.to_input.trim()).map_err(|_| Msg::InvalidAccount)?;
            self.config
                .initial_balances
                .iter()
                .position(|(addr, _)| match hex::decode(addr) {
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
            if ledger.balances[my_idx] < amt {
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
                let new_from = tmp.balances[my_idx] - amt;
                let new_to = if to < tmp.balances.len() {
                    tmp.balances[to]
                        .checked_add(amt)
                        .ok_or(YourCoinError::Overflow)
                        .unwrap_or_else(|e| {
                            self.status = UiStatus::Error(format!("{e:?}"));
                            0
                        })
                } else {
                    amt
                };
                if let Err(e) = tmp.batch_update(&[my_idx, to], &[new_from, new_to]) {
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
            let tx = match Tx::new(my_idx, to, amt, nonce, pi_in, out_from, out_to, kp) {
                Ok(tx) => tx,
                Err(e) => {
                    self.status = UiStatus::Error(format!("构造交易失败: {e}"));
                    return;
                }
            };
            if let Ok(mut pool) = self.tx_pool.lock() {
                pool.push_back(tx);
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
    state: GuiState,
    ledger: Arc<RwLock<Ledger>>,
    tx_pool: Arc<Mutex<VecDeque<Tx>>>,
    config: Arc<Config>,
    key_sender: Option<oneshot::Sender<BlsKeypair>>,
}

impl GuiMain {
    fn new(
        ledger: Arc<RwLock<Ledger>>,
        tx_pool: Arc<Mutex<VecDeque<Tx>>>,
        config: Arc<Config>,
        key_sender: oneshot::Sender<BlsKeypair>,
    ) -> Self {
        let state = GuiState::Key(KeySetup::new());
        Self {
            state,
            ledger,
            tx_pool,
            config,
            key_sender: Some(key_sender),
        }
    }
}

impl eframe::App for GuiMain {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        match &mut self.state {
            GuiState::Key(setup) => {
                if let Some(kp) = setup.update(ctx) {
                    if let Some(sender) = self.key_sender.take() {
                        let _ = sender.send(kp.clone());
                    }
                    self.state = GuiState::Wallet(Box::new(WalletApp::new(
                        self.ledger.clone(),
                        self.tx_pool.clone(),
                        kp,
                        self.config.clone(),
                    )));
                }
            }
            GuiState::Wallet(app) => app.update(ctx, frame),
        }
    }
}

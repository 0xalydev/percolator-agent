//! The desk on a real cluster (devnet): the same programs, the same instructions, sent over JSON-RPC.
//!
//! `World` and its helpers build every instruction and read every record, as in the tests. Here its LiteSVM is only
//! a mirror: after each transaction the accounts are fetched from the cluster and put into it, so that the readers
//! see the chain. Nothing is executed locally.
//!
//! Everything a run creates (a collateral mint, a DEX, a market, two portfolios, the desk) belongs to keys that it
//! makes itself and writes to a state file. The fee payer is the only key it is given. The collateral is a token
//! this run mints: it is worth nothing.
use super::*;
use crate::amm::*;
use crate::desk::*;
use crate::new_market::*;
use crate::sim::{reason, Round};
use crate::world::*;
use base64::Engine;
use percolator_agent::{set_quote, Desk as Read, Quote, View};
use serde_json::{json, Value};
use std::str::FromStr;

pub struct Live {
    url: String,
    w: World,
    desk: Desk,
    taker: Owner,
    market: Address,
    pub limits: Limits,
    /// Where the walking mark is headed.
    target: u64,
    dice: u64,
    pub rounds: u64,
    pub fills: u64,
    pub refused: u64,
    /// Signatures of the transactions that landed, with what they were.
    pub sent: Vec<(String, String)>,
}

fn rpc(url: &str, method: &str, params: Value) -> Result<Value, String> {
    let agent = ureq::AgentBuilder::new().try_proxy_from_env(true).timeout(std::time::Duration::from_secs(40)).build();
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    for attempt in 0..6 {
        match agent.post(url).send_json(&body) {
            Ok(answer) => {
                let answer: Value = answer.into_json().map_err(|e| e.to_string())?;
                return match answer.get("error") {
                    Some(error) => Err(error.to_string()),
                    None => Ok(answer["result"].clone()),
                };
            }
            // the public endpoints limit how often one may ask
            Err(ureq::Error::Status(429, _)) => std::thread::sleep(std::time::Duration::from_millis(800 * (attempt + 1))),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(format!("{method}: the endpoint keeps answering 429"))
}

fn compact(n: usize, out: &mut Vec<u8>) {
    let mut n = n;
    loop {
        let byte = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// A legacy transaction as it goes over the wire.
fn wire(tx: &Transaction) -> Vec<u8> {
    let (m, mut out) = (&tx.message, vec![]);
    compact(tx.signatures.len(), &mut out);
    for s in &tx.signatures {
        out.extend_from_slice(s.as_ref());
    }
    out.extend([m.header.num_required_signatures, m.header.num_readonly_signed_accounts, m.header.num_readonly_unsigned_accounts]);
    compact(m.account_keys.len(), &mut out);
    for k in &m.account_keys {
        out.extend_from_slice(k.as_ref());
    }
    out.extend_from_slice(m.recent_blockhash.as_ref());
    compact(m.instructions.len(), &mut out);
    for ix in &m.instructions {
        out.push(ix.program_id_index);
        compact(ix.accounts.len(), &mut out);
        out.extend_from_slice(&ix.accounts);
        compact(ix.data.len(), &mut out);
        out.extend_from_slice(&ix.data);
    }
    out
}

/// The cluster's error as LiteSVM words it, so that `reason` reads both.
fn worded(error: &Value) -> String {
    match error.pointer("/InstructionError/1/Custom").and_then(Value::as_u64) {
        Some(code) => format!("InstructionError({}, Custom({code}))", error["InstructionError"][0]),
        None => error.to_string(),
    }
}

fn keys_of(text: &Value, name: &str) -> Keypair {
    let bytes: Vec<u8> = text[name].as_array().unwrap_or_else(|| panic!("no key `{name}` in the state file"))
        .iter().map(|b| b.as_u64().unwrap() as u8).collect();
    Keypair::try_from(&bytes[..]).expect("a keypair")
}

pub fn read_keypair(path: &std::path::Path) -> Keypair {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let bytes: Vec<u8> = serde_json::from_str(&text).expect("a keypair file: 64 numbers");
    Keypair::try_from(&bytes[..]).expect("a keypair")
}

const SYSTEM: Address = SYSTEM_PROGRAM_ID;

impl Live {
    fn ask(&self, method: &str, params: Value) -> Result<Value, String> {
        rpc(&self.url, method, params)
    }

    /// Puts these accounts, as they are on the cluster, into the mirror, with the cluster's slot.
    fn mirror(&mut self, accounts: &[Address]) {
        let names: Vec<String> = accounts.iter().map(|a| a.to_string()).collect();
        let got = self.ask("getMultipleAccounts", json!([names, { "encoding": "base64", "commitment": "confirmed" }])).expect("accounts");
        set_slot(&mut self.w.svm, got["context"]["slot"].as_u64().unwrap());
        for (address, account) in accounts.iter().zip(got["value"].as_array().unwrap()) {
            if account.is_null() {
                continue;
            }
            let data = base64::engine::general_purpose::STANDARD.decode(account["data"][0].as_str().unwrap()).unwrap();
            let owner = Address::from_str(account["owner"].as_str().unwrap()).unwrap();
            let lamports = account["lamports"].as_u64().unwrap();
            self.w.svm.set_account(*address, Account { lamports, data, owner, executable: false, rent_epoch: 0 }).unwrap();
        }
    }

    fn known(&self) -> Vec<Address> {
        let mut all = vec![self.w.dex, self.w.mint, self.w.vault, self.desk.amm.context, self.desk.amm.owner.pfl,
            self.desk.amm.owner.tok, self.taker.pfl, self.taker.tok];
        all.extend(&self.w.markets);
        all.retain(|a| *a != Address::default());
        all
    }

    /// Signs with the payer and `signers`, sends, waits until the cluster confirms, and refreshes the mirror. A
    /// transaction that the cluster's simulation refuses is not sent and costs nothing.
    fn send(&mut self, what: &str, ixs: &[Instruction], signers: &[&Keypair]) -> Result<String, String> {
        let hash = self.ask("getLatestBlockhash", json!([{ "commitment": "confirmed" }]))?;
        let hash = Address::from_str(hash["value"]["blockhash"].as_str().unwrap()).unwrap().to_bytes();
        let payer = self.w.payer.insecure_clone();
        let mut all = vec![&payer];
        all.extend_from_slice(signers);
        let message = Message::new(ixs, Some(&payer.pubkey()));
        let tx = Transaction::new(&all, message, solana_hash::Hash::new_from_array(hash));
        let bytes = wire(&tx);
        assert!(bytes.len() <= 1_232, "{what}: {} bytes", bytes.len());
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let simulated = self.ask("simulateTransaction", json!([encoded, { "encoding": "base64", "commitment": "confirmed" }]))?;
        if !simulated["value"]["err"].is_null() {
            return Err(worded(&simulated["value"]["err"]));
        }
        let signature = self.ask("sendTransaction", json!([encoded, { "encoding": "base64", "preflightCommitment": "confirmed" }]))?;
        let signature = signature.as_str().unwrap().to_string();
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(700));
            let status = self.ask("getSignatureStatuses", json!([[signature]]))?;
            let status = &status["value"][0];
            if status.is_null() {
                continue;
            }
            if !status["err"].is_null() {
                return Err(worded(&status["err"]));
            }
            if matches!(status["confirmationStatus"].as_str(), Some("confirmed" | "finalized")) {
                self.sent.push((signature.clone(), what.to_string()));
                let known = self.known();
                self.mirror(&known);
                return Ok(signature);
            }
        }
        Err(format!("{what}: {signature} was not confirmed in time"))
    }

    /// A new account of this size for this program, paid by the payer: the system program's `CreateAccount`.
    fn create(&self, new: Address, size: usize, program: Address) -> Instruction {
        let rent = self.ask("getMinimumBalanceForRentExemption", json!([size])).expect("rent").as_u64().unwrap();
        let mut data = vec![0u8; 4];
        data.extend(rent.to_le_bytes());
        data.extend((size as u64).to_le_bytes());
        data.extend(program.as_ref());
        Instruction { program_id: SYSTEM, accounts: vec![AccountMeta::new(self.w.payer.pubkey(), true), AccountMeta::new(new, true)], data }
    }

    /// An owner with `money` of the collateral in a portfolio: a token account, minted to by the admin, a portfolio
    /// account, Core's Op 5 and a deposit.
    fn owner(&mut self, kp: Keypair, tok: &Keypair, pfl: &Keypair, money: u64) -> Result<Owner, String> {
        let (mint, admin) = (self.w.mint, self.w.admin.insecure_clone());
        let init = Instruction { program_id: TOKEN_PROGRAM_ID, data: [&[18u8][..], kp.pubkey().as_ref()].concat(),
            accounts: vec![AccountMeta::new(tok.pubkey(), false), AccountMeta::new_readonly(mint, false)] };
        let mint_to = Instruction { program_id: TOKEN_PROGRAM_ID, data: [&[7u8][..], &money.to_le_bytes()].concat(),
            accounts: vec![AccountMeta::new(mint, false), AccountMeta::new(tok.pubkey(), false), AccountMeta::new_readonly(admin.pubkey(), true)] };
        self.send("a token account with collateral", &[self.create(tok.pubkey(), 165, TOKEN_PROGRAM_ID), init, mint_to], &[tok, &admin])?;
        let size = size("Portfolio") + MAX_LEGS * size("Leg");
        let ixs = [self.create(pfl.pubkey(), size, self.w.core), self.w.new_portfolio_ix(pfl.pubkey(), kp.pubkey())];
        self.send("a portfolio (Core op 5)", &ixs, &[pfl, &kp])?;
        self.w.portfolios.push(pfl.pubkey());
        let o = Owner { kp, tok: tok.pubkey(), pfl: pfl.pubkey() };
        let deposit = self.w.pay_ix(DEPOSIT, o.pfl, o.kp.pubkey(), o.tok, money);
        self.send("a deposit (Core op 6)", &[deposit], &[&o.kp])?;
        Ok(o)
    }

    /// Makes everything on the cluster, or takes up what the state file says is there.
    pub fn open(url: &str, payer: Keypair, core: Address, desk_program: Address, limits: Limits, state: &std::path::Path) -> Result<Live, String> {
        let fresh = !state.exists();
        let names = ["admin", "mint", "dex", "market", "owner", "owner_tok", "owner_pfl", "agent", "desk", "taker", "taker_tok", "taker_pfl"];
        if fresh {
            let mut made = serde_json::Map::new();
            for name in names {
                made.insert(name.to_string(), json!(Keypair::new().to_bytes().to_vec()));
            }
            if let Some(dir) = state.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(state, Value::Object(made).to_string()).map_err(|e| e.to_string())?;
        }
        let text: Value = serde_json::from_str(&std::fs::read_to_string(state).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let key = |name: &str| keys_of(&text, name);
        let (admin, mint, dex, market) = (key("admin"), key("mint"), key("dex"), key("market"));
        let svm = LiteSVM::new();
        let w = World { svm, core, payer, admin, mint: mint.pubkey(), dex: dex.pubkey(), vault: derive_dex_vault(&core, &dex.pubkey()).0,
            markets: vec![], portfolios: vec![], used: vec![], inner: vec![] };
        let pending = |kp: Keypair, tok: Address, pfl: Address| Owner { kp, tok, pfl };
        let owner = pending(key("owner"), key("owner_tok").pubkey(), key("owner_pfl").pubkey());
        let taker = pending(key("taker"), key("taker_tok").pubkey(), key("taker_pfl").pubkey());
        let desk = Desk { amm: Amm { program: desk_program, context: key("desk").pubkey(), owner }, agent: key("agent") };
        let mut live = Live { url: url.to_string(), w, desk, taker, market: market.pubkey(), limits, target: PRICE,
            dice: 0x9E37_79B9_7F4A_7C15, rounds: 0, fills: 0, refused: 0, sent: vec![] };
        if !fresh {
            live.w.markets.push(market.pubkey());
            live.w.portfolios.extend([live.desk.amm.owner.pfl, live.taker.pfl]);
            let known = live.known();
            live.mirror(&known);
            live.target = live.w.of_market(live.market, "markPrice");
            return Ok(live);
        }
        let admin_key = live.w.admin.pubkey();
        // the collateral: a token of this run, six decimals, minted by the admin
        let init_mint = Instruction { program_id: TOKEN_PROGRAM_ID, accounts: vec![AccountMeta::new(mint.pubkey(), false)],
            data: [&[20u8, 6][..], admin_key.as_ref(), &[0]].concat() };
        live.send("a collateral mint", &[live.create(mint.pubkey(), 82, TOKEN_PROGRAM_ID), init_mint], &[&mint])?;
        let ixs = [live.create(dex.pubkey(), size("Dex"), core), live.w.new_dex_ix()];
        live.send("a DEX (Core op 0)", &ixs, &[&dex])?;
        let terms = Terms { max_staleness: 400, ..live.w.terms() };
        let ixs = [live.create(market.pubkey(), MARKET_SIZE, core), ix_new_market(core, dex.pubkey(), market.pubkey(), mint.pubkey(), admin_key, &terms)];
        live.send("a market (Core op 2)", &ixs, &[&market])?;
        live.w.markets.push(market.pubkey());
        let known = live.known();
        live.mirror(&known);
        // a price is refused in the slot of the creation
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let admin = live.w.admin.insecure_clone();
        live.send("the first price (Core op 4)", &[ix_update_oracle(core, market.pubkey(), admin_key, PRICE)], &[&admin])?;
        let o = live.owner(key("owner"), &key("owner_tok"), &key("owner_pfl"), 5_000 * U)?;
        live.desk.amm.owner = o;
        live.taker = live.owner(key("taker"), &key("taker_tok"), &key("taker_pfl"), 5_000 * U)?;
        // the desk: its account, Init signed by the owner, and the owner's portfolio pointed at it
        let (context, owner_key, agent_key) = (key("desk"), live.desk.amm.owner.kp.pubkey(), live.desk.agent.pubkey());
        let id = live.w.of_market(live.market, "marketId");
        let init = init_ix(&live.w, desk_program, context.pubkey(), owner_key, agent_key, id, limits);
        let owner_kp = live.desk.amm.owner.kp.insecure_clone();
        live.send("the desk (Init)", &[live.create(context.pubkey(), DESK_SIZE, desk_program), init], &[&context, &owner_kp])?;
        let point = ix_set_portfolio_matcher(core, live.desk.amm.owner.pfl, owner_key, Some(context.pubkey()));
        live.send("the owner's portfolio trades by the desk (Core op 22)", &[point], &[&owner_kp])?;
        Ok(live)
    }

    pub fn addresses(&self) -> Vec<(&'static str, Address)> {
        vec![("Percolator Core", self.w.core), ("desk program", self.desk.amm.program), ("DEX", self.w.dex), ("market", self.market),
            ("collateral mint", self.w.mint), ("desk account", self.desk.amm.context), ("owner (maker)", self.desk.amm.owner.kp.pubkey()),
            ("maker's portfolio", self.desk.amm.owner.pfl), ("agent", self.desk.agent.pubkey()), ("taker", self.taker.kp.pubkey())]
    }

    /// What the agent sees, from the cluster.
    pub fn view(&mut self) -> View {
        let known = self.known();
        self.mirror(&known);
        let desk = Read::read(&self.w.data(self.desk.amm.context)).expect("a desk");
        View { desk, mark: self.w.of_market(self.market, "markPrice"), inventory: inventory(&self.w, &self.desk, self.market), slot: get_slot(&self.w.svm) }
    }

    pub fn inventory(&self) -> i64 {
        inventory(&self.w, &self.desk, self.market)
    }

    pub fn money(&self) -> u64 {
        self.w.money(self.desk.owner())
    }

    /// `SetQuote` with the agent's key.
    pub fn quote(&mut self, q: &Quote) -> Result<String, String> {
        let agent = self.desk.agent.insecure_clone();
        let accounts = vec![AccountMeta::new(self.desk.amm.context, false), AccountMeta::new_readonly(agent.pubkey(), true)];
        let ix = Instruction { program_id: self.desk.amm.program, accounts, data: set_quote(q) };
        self.send("the agent's quote (SetQuote)", &[ix], &[&agent]).map_err(|e| reason(&e))
    }

    /// `SetLimits` with the agent's key in place of the owner's.
    pub fn agent_sets_limits(&mut self, l: Limits) -> Result<String, String> {
        let agent = self.desk.agent.insecure_clone();
        let ix = limits_ix(&self.desk, agent.pubkey(), false, l, agent.pubkey());
        self.send("SetLimits by the agent", &[ix], &[&agent]).map_err(|e| reason(&e))
    }

    fn below(&mut self, n: u64) -> u64 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        self.dice % n
    }

    /// The admin, who is this market's oracle, moves the mark by up to 0.4%.
    pub fn move_mark(&mut self) -> Result<u64, String> {
        self.target = self.target * (9_960 + self.below(81)) / 10_000;
        let admin = self.w.admin.insecure_clone();
        let ix = ix_update_oracle(self.w.core, self.market, admin.pubkey(), self.target);
        self.send("a price (Core op 4)", &[ix], &[&admin])?;
        // a keeper settles both portfolios at the new price, as anybody may (Op 10); Core trades only with
        // records that are up to date. The second round hands out what the loser paid in the first.
        for _ in 0..2 {
            let ixs: Vec<Instruction> = self.w.portfolios.clone().into_iter().map(|p| self.w.whole_portfolio_ix(vec![10], p)).collect();
            self.send("a keeper settles the portfolios (Core op 10)", &ixs, &[])?;
        }
        Ok(self.w.of_market(self.market, "markPrice"))
    }

    /// A taker asks Core for 1 to 6 contracts on one side against the desk (Op 23). Only the taker signs.
    pub fn round(&mut self) -> Round {
        self.rounds += 1;
        let (taker_buys, asked) = (self.below(2) == 0, (1 + self.below(6)) * U);
        let mark = self.w.of_market(self.market, "markPrice");
        let ask = if taker_buys { buy(self.market, asked) } else { sell(self.market, asked) };
        let ix = fill_ix(&self.w, &self.desk.amm, &self.taker, &[ask]);
        let taker = self.taker.kp.insecure_clone();
        let (filled, refused) = match self.send("a trade with the desk (Core op 23)", &[ix], &[&taker]) {
            Ok(_) => {
                self.fills += 1;
                (Some((word(&self.w, &self.desk, 16), word(&self.w, &self.desk, 24))), None)
            }
            Err(e) => {
                self.refused += 1;
                (None, Some(reason(&e)))
            }
        };
        Round { number: self.rounds, mark, taker_buys, asked, filled, refused, inventory: self.inventory(), next_mark: mark }
    }

    /// The vault holds what the books say, and there are as many longs as shorts: read from the cluster.
    pub fn check(&mut self) {
        let known = self.known();
        self.mirror(&known);
        self.w.check();
    }
}

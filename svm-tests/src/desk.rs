//! The agent desk: its four instructions as a client sends them, and what stands in its account.
use super::*;
use crate::amm::*;
use crate::world::*;

pub(crate) const DESK_SIZE: usize = 400;

/// Where the words of the desk are, as in `AgentMatcher/Program.lean`.
pub(crate) mod at {
    pub const OWNER: usize = 144;
    pub const MAX_INVENTORY: usize = 280;
    pub const PAUSED: usize = 312;
    pub const BID: usize = 320;
    pub const ASK_SIZE: usize = 344;
    pub const BID_SIZE: usize = 336;
    pub const PLACED: usize = 352;
    pub const FILLS: usize = 360;
}

/// The errors of the desk.
pub(crate) mod no {
    pub const BAD_ACCOUNT: u32 = 400;
    pub const NOT_OWNER: u32 = 401;
    pub const NOT_AGENT: u32 = 402;
    pub const BAD_LIMITS: u32 = 403;
    pub const BAD_QUOTE: u32 = 404;
    pub const PAUSED: u32 = 405;
    pub const STALE: u32 = 406;
    pub const BAD_PRICE: u32 = 409;
    pub const NO_ROOM: u32 = 410;
    pub const WRONG_CALLER: u32 = 411;
}

/// What the owner sets.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// Most contracts the maker may hold, long or short.
    pub cap: u64,
    /// Least distance of a fill from the mark, in basis points, on the maker's side.
    pub half_bps: u64,
    pub max_fill: u64,
    /// Slots that a quote lives.
    pub max_age: u64,
}

pub(crate) const USUAL: Limits = Limits { cap: 10 * U, half_bps: 50, max_fill: 4 * U, max_age: 20 };

/// An owner whose portfolio trades by a desk, and the agent that quotes for it.
pub(crate) struct Desk {
    pub amm: Amm,
    pub agent: Keypair,
}

impl Desk {
    pub fn owner(&self) -> &Owner {
        &self.amm.owner
    }
}

pub(crate) fn desk_elf() -> Vec<u8> {
    let path = match std::env::var_os("DESK_ELF") {
        Some(path) => std::path::PathBuf::from(path),
        None => desk_root().join("build").join("agent_matcher.so"),
    };
    std::fs::read(&path).unwrap_or_else(|e| panic!("{} missing ({e}), run scripts/build.sh first", path.display()))
}

pub(crate) fn init_ix(w: &World, program: Address, context: Address, owner: Address, agent: Address, market: u64,
    l: Limits) -> Instruction {
    let mut data = vec![0u8; 8];
    for word in [l.cap, l.half_bps, l.max_fill, l.max_age, market] {
        data.extend(word.to_le_bytes());
    }
    for key in [agent, w.dex, w.core] {
        data.extend(key.as_ref());
    }
    let accounts = vec![AccountMeta::new(context, true), AccountMeta::new_readonly(owner, true)];
    Instruction { program_id: program, accounts, data }
}

/// A desk for this market with these limits; its owner has this much money in Percolator.
pub(crate) fn desk(w: &mut World, money: u64, market: Address, limits: Limits) -> Desk {
    let program = Address::new_unique();
    w.svm.add_program(program, &desk_elf()).unwrap();
    let owner = w.owner(money);
    let agent = Keypair::new();
    w.svm.airdrop(&agent.pubkey(), 1_000_000_000).unwrap();
    let context = create_prog_acc_kp(&mut w.svm, &program, DESK_SIZE);
    let id = w.of_market(market, "marketId");
    let ix = init_ix(w, program, context.pubkey(), owner.kp.pubkey(), agent.pubkey(), id, limits);
    w.send(ix, &[&owner.kp, &context]).unwrap();
    let context = context.pubkey();
    w.send(ix_set_portfolio_matcher(w.core, owner.pfl, owner.kp.pubkey(), Some(context)), &[&owner.kp]).unwrap();
    Desk { amm: Amm { program, context, owner }, agent }
}

/// Op 1, signed by `who`.
pub(crate) fn limits_ix(d: &Desk, who: Address, paused: bool, l: Limits, agent: Address) -> Instruction {
    let mut data = vec![1, paused as u8, 0, 0, 0, 0, 0, 0];
    for word in [l.cap, l.half_bps, l.max_fill, l.max_age] {
        data.extend(word.to_le_bytes());
    }
    data.extend(agent.as_ref());
    let accounts = vec![AccountMeta::new(d.amm.context, false), AccountMeta::new_readonly(who, true)];
    Instruction { program_id: d.amm.program, accounts, data }
}

/// Op 3, signed by `who`.
pub(crate) fn quote_ix(d: &Desk, who: Address, bid: u64, ask: u64, bid_size: u64, ask_size: u64) -> Instruction {
    let mut data = vec![3, 0, 0, 0, 0, 0, 0, 0];
    for word in [bid, ask, bid_size, ask_size] {
        data.extend(word.to_le_bytes());
    }
    let accounts = vec![AccountMeta::new(d.amm.context, false), AccountMeta::new_readonly(who, true)];
    Instruction { program_id: d.amm.program, accounts, data }
}

/// The agent places a quote.
pub(crate) fn place(w: &mut World, d: &Desk, bid: u64, ask: u64, size: u64) {
    w.send(quote_ix(d, d.agent.pubkey(), bid, ask, size, size), &[&d.agent]).unwrap();
}

pub(crate) fn word(w: &World, d: &Desk, at: usize) -> u64 {
    u64::from_le_bytes(w.data(d.amm.context)[at..at + 8].try_into().unwrap())
}

/// The transaction fails with this error of the desk.
pub(crate) fn says(sent: Sent, code: u32) {
    let error = sent.expect_err("the desk refuses");
    assert!(error.contains(&format!("Custom({code})")), "expected {code}: {error}");
}

/// The maker's position in contracts, long above zero.
pub(crate) fn inventory(w: &World, d: &Desk, market: Address) -> i64 {
    let units = w.units(d.owner(), market) as i64;
    match w.of_position(d.owner(), market, "side") {
        2 => -units,
        _ => units,
    }
}

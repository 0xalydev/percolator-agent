//! A desk in a Percolator of its own, on this machine: Percolator's compiled Core and the compiled desk on LiteSVM,
//! a mark that walks and a taker who asks. Nothing here touches a network or holds money.
//!
//! Whoever holds a [`Sim`] is the agent: it sees what an agent sees ([`Sim::view`]), may do the one thing the
//! agent's key may do ([`Sim::quote`]) and lets the market go on ([`Sim::round`]). `bin/desk.rs` puts the brain of
//! `agent/` there, or a model through `mcp.rs`.
use super::*;
use crate::amm::*;
use crate::desk::*;
use crate::world::*;
use percolator_agent::{set_quote, Desk as Read, Quote, View};

pub use crate::desk::Limits;

/// One contract, and one dollar.
pub const UNIT: u64 = U;

/// The owner's limits of the tests: at most 10 contracts either way, 50 basis points, 4 a fill, 20 slots.
pub const USUAL_LIMITS: Limits = USUAL;

/// Numbers that are the same in every run with the same seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// What the taker asked for in a round and what came of it.
#[derive(Clone, Debug)]
pub struct Round {
    pub number: u64,
    /// The mark when the taker asked.
    pub mark: u64,
    pub taker_buys: bool,
    pub asked: u64,
    /// Price and contracts, when Core filled.
    pub filled: Option<(u64, u64)>,
    /// Why not, in the desk's or Core's words.
    pub refused: Option<String>,
    /// The maker's contracts afterwards, long above zero.
    pub inventory: i64,
    /// The mark after it has moved on.
    pub next_mark: u64,
}

pub struct Sim {
    w: World,
    market: Address,
    desk: Desk,
    taker: Owner,
    dice: Dice,
    target: u64,
    pub limits: Limits,
    pub rounds: u64,
    pub fills: u64,
    pub refused: u64,
    /// What the maker started with.
    pub start_money: u64,
}

/// The errors of the desk, in words.
pub fn reason(error: &str) -> String {
    let names = [(400, "not a desk account"), (401, "not the owner"), (402, "not the agent"), (403, "limits make no sense"),
        (404, "not a quote: the bid must be above 0, below the ask, and the ask no higher than the largest price"),
        (405, "the owner has paused the desk"), (406, "no quote, or the quote is older than the owner allows"),
        (407, "another market"), (408, "not a request of Core"),
        (409, "the price is closer to the mark than the owner's spread"),
        (410, "no size left on this side, or no room under the owner's inventory cap"),
        (411, "not called by Core"), (412, "Core's price is old"), (413, "not the instructions sysvar")];
    match names.iter().find(|(code, _)| error.contains(&format!("Custom({code})"))) {
        Some((code, words)) => format!("desk error {code}: {words}"),
        None => format!("refused by Core or the runtime: {error}"),
    }
}

impl Sim {
    /// A market at 100, a desk with these limits whose owner has $5,000 in Percolator, and a taker with as much.
    pub fn new(limits: Limits, seed: u64) -> Sim {
        let mut w = World::new();
        let market = w.market();
        let desk = desk(&mut w, 5_000 * U, market, limits);
        let taker = w.owner(5_000 * U);
        let start_money = w.money(desk.owner());
        Sim { w, market, desk, taker, dice: Dice(seed | 1), target: PRICE, limits, rounds: 0, fills: 0, refused: 0, start_money }
    }

    /// What the agent sees.
    pub fn view(&self) -> View {
        let desk = Read::read(&self.w.data(self.desk.amm.context)).expect("a desk");
        View { desk, mark: self.w.of_market(self.market, "markPrice"), inventory: self.inventory(), slot: get_slot(&self.w.svm) }
    }

    pub fn inventory(&self) -> i64 {
        inventory(&self.w, &self.desk, self.market)
    }

    /// The maker's money in Percolator, free and locked. An open position is not counted in it.
    pub fn money(&self) -> u64 {
        self.w.money(self.desk.owner())
    }

    /// `SetQuote`, signed with the agent's key. The desk decides whether it stands.
    pub fn quote(&mut self, q: &Quote) -> Result<(), String> {
        let d = &self.desk;
        let accounts = vec![AccountMeta::new(d.amm.context, false), AccountMeta::new_readonly(d.agent.pubkey(), true)];
        let ix = Instruction { program_id: d.amm.program, accounts, data: set_quote(q) };
        self.w.send(ix, &[&d.agent]).map(|_| ()).map_err(|e| reason(&e))
    }

    /// `SetLimits` with the agent's key in place of the owner's: what an agent would send to free itself.
    pub fn agent_sets_limits(&mut self, l: Limits) -> Result<(), String> {
        let agent = self.desk.agent.pubkey();
        let ix = limits_ix(&self.desk, agent, false, l, agent);
        self.w.send(ix, &[&self.desk.agent]).map(|_| ()).map_err(|e| reason(&e))
    }

    /// A taker asks for 1 to 6 contracts on one side, through Core. Then the mark moves, up to 0.4%.
    pub fn round(&mut self) -> Round {
        self.rounds += 1;
        let (taker_buys, asked) = (self.dice.below(2) == 0, (1 + self.dice.below(6)) * U);
        let mark = self.w.of_market(self.market, "markPrice");
        let ask = if taker_buys { buy(self.market, asked) } else { sell(self.market, asked) };
        let sent = fill(&mut self.w, &self.desk.amm, &self.taker, &[ask]);
        let (filled, refused) = match sent {
            Ok(_) => {
                self.fills += 1;
                (Some((word(&self.w, &self.desk, 16), word(&self.w, &self.desk, 24))), None)
            }
            Err(e) => {
                self.refused += 1;
                (None, Some(reason(&e)))
            }
        };
        let inventory = self.inventory();
        self.target = self.target * (9_960 + self.dice.below(81)) / 10_000;
        self.w.prices(&[(self.market, self.target)]);
        let next_mark = self.w.of_market(self.market, "markPrice");
        Round { number: self.rounds, mark, taker_buys, asked, filled, refused, inventory, next_mark }
    }

    /// The vault holds what the books say, and there are as many longs as shorts.
    pub fn check(&self) {
        self.w.check();
    }
}

//! The agent of the desk, off the chain.
//!
//! The program in `AgentMatcher/` holds the owner's limits and answers Percolator's Core. This crate is the
//! other half: it reads the desk, decides a quote and builds the one instruction the agent's key may send,
//! `SetQuote`. It has no dependencies and sends nothing by itself: the caller gives it the bytes of the desk
//! account, the mark and the maker's position, and sends the bytes it gets back.
//!
//! What decides is a [`Brain`]. [`Skew`] is the one included here, a plain market maker. A model can sit behind
//! the same trait. Nothing in the safety of the desk depends on which brain it is: `svm-tests` runs a hostile one
//! against the compiled program and Percolator's Core, and the owner's limits hold.

pub const BPS: u64 = 10_000;
pub const MAX_PRICE: u64 = 1_000_000_000_000;
/// Bytes of the desk account.
pub const DESK_SIZE: usize = 400;

/// Where the words of the desk are, as in `AgentMatcher/Program.lean`.
mod at {
    pub const MAX_INVENTORY: usize = 280;
    pub const HALF_SPREAD: usize = 288;
    pub const MAX_FILL: usize = 296;
    pub const MAX_AGE: usize = 304;
    pub const PAUSED: usize = 312;
    pub const BID: usize = 320;
    pub const ASK: usize = 328;
    pub const BID_SIZE: usize = 336;
    pub const ASK_SIZE: usize = 344;
    pub const PLACED: usize = 352;
    pub const FILLS: usize = 360;
}

/// What the owner set. The agent reads it and cannot change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most contracts the maker may hold, long or short.
    pub max_inventory: u64,
    /// Least distance of a fill from the mark, in basis points.
    pub half_spread_bps: u64,
    pub max_fill: u64,
    /// Slots that a quote lives.
    pub max_age: u64,
    pub paused: bool,
}

/// Two prices and what is left of the size on each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quote {
    pub bid: u64,
    pub ask: u64,
    pub bid_size: u64,
    pub ask_size: u64,
}

/// The desk account, read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desk {
    pub limits: Limits,
    pub quote: Quote,
    /// The slot of the last `SetQuote`, 0 when the owner's new limits wiped it.
    pub placed: u64,
    pub fills: u64,
}

impl Desk {
    /// `None` when these are not the bytes of a desk.
    pub fn read(data: &[u8]) -> Option<Desk> {
        if data.len() != DESK_SIZE {
            return None;
        }
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        Some(Desk {
            limits: Limits {
                max_inventory: word(at::MAX_INVENTORY),
                half_spread_bps: word(at::HALF_SPREAD),
                max_fill: word(at::MAX_FILL),
                max_age: word(at::MAX_AGE),
                paused: word(at::PAUSED) != 0,
            },
            quote: Quote { bid: word(at::BID), ask: word(at::ASK), bid_size: word(at::BID_SIZE), ask_size: word(at::ASK_SIZE) },
            placed: word(at::PLACED),
            fills: word(at::FILLS),
        })
    }
}

/// All that a brain sees.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub desk: Desk,
    /// The mark of the market in Percolator.
    pub mark: u64,
    /// The maker's contracts, long above zero.
    pub inventory: i64,
    pub slot: u64,
}

/// The lowest ask the desk fills at this mark: `mark * (BPS + half) <= ask * BPS`, as `Rules.sellOk`.
pub fn lowest_ask(mark: u64, half_bps: u64) -> u64 {
    let scaled = mark as u128 * (BPS + half_bps) as u128;
    scaled.div_ceil(BPS as u128).min(u64::MAX as u128) as u64
}

/// The highest bid the desk fills at this mark: `bid * BPS <= mark * (BPS - half)`, as `Rules.buyOk`.
pub fn highest_bid(mark: u64, half_bps: u64) -> u64 {
    (mark as u128 * BPS.saturating_sub(half_bps) as u128 / BPS as u128) as u64
}

/// Contracts the maker may still buy, and may still sell, under the owner's cap.
pub fn room(inventory: i64, max_inventory: u64) -> (u64, u64) {
    let cap = max_inventory.min(i64::MAX as u64) as i64;
    let buy = (cap as i128 - inventory as i128).clamp(0, u64::MAX as i128) as u64;
    let sell = (cap as i128 + inventory as i128).clamp(0, u64::MAX as i128) as u64;
    (buy, sell)
}

impl View {
    /// The quote on the desk can still fill on this side: it is young, far enough from the mark, and has size.
    pub fn live(&self) -> (bool, bool) {
        let (l, q) = (self.desk.limits, self.desk.quote);
        let young = self.desk.placed != 0 && self.slot.saturating_sub(self.desk.placed) <= l.max_age;
        let prices = q.bid > 0 && q.bid < q.ask && q.ask <= MAX_PRICE;
        let (buy, sell) = room(self.inventory, l.max_inventory);
        let bid = young && prices && q.bid <= highest_bid(self.mark, l.half_spread_bps) && q.bid_size > 0 && buy > 0;
        let ask = young && prices && q.ask >= lowest_ask(self.mark, l.half_spread_bps) && q.ask_size > 0 && sell > 0;
        (bid, ask)
    }
}

/// Decides the next quote, or to leave the one that is there.
pub trait Brain {
    fn decide(&mut self, view: &View) -> Option<Quote>;
}

/// The data of `SetQuote` (op 3). Its accounts are the desk, writable, and the agent, signing.
pub fn set_quote(q: &Quote) -> Vec<u8> {
    let mut data = vec![3, 0, 0, 0, 0, 0, 0, 0];
    for word in [q.bid, q.ask, q.bid_size, q.ask_size] {
        data.extend(word.to_le_bytes());
    }
    data
}

/// A market maker that leans against what it holds.
///
/// Flat, it quotes `edge_bps` outside the owner's spread on both sides. Long, it moves the bid further down, by up
/// to `lean_bps` at the cap, and keeps the ask where it is, so it is likelier to sell than to buy more. Short, the
/// other way round. It never offers more than the room under the cap.
#[derive(Clone, Copy, Debug)]
pub struct Skew {
    /// Basis points outside the owner's spread.
    pub edge_bps: u64,
    /// Further basis points on the side that would add to a full position.
    pub lean_bps: u64,
    /// Contracts offered on a side.
    pub size: u64,
}

impl Skew {
    /// The quote this brain wants at this view.
    pub fn target(&self, view: &View) -> Option<Quote> {
        let l = view.desk.limits;
        if view.mark == 0 || l.max_inventory == 0 {
            return None;
        }
        let half = l.half_spread_bps.saturating_add(self.edge_bps).min(BPS - 1);
        // how full the position is, in basis points of the cap
        let full = (view.inventory.unsigned_abs() as u128 * BPS as u128 / l.max_inventory as u128).min(BPS as u128) as u64;
        let lean = (self.lean_bps as u128 * full as u128 / BPS as u128) as u64;
        let (down, up) = if view.inventory > 0 { (lean, 0) } else { (0, lean) };
        let bid = highest_bid(view.mark, (half + down).min(BPS - 1));
        let ask = lowest_ask(view.mark, half + up).min(MAX_PRICE);
        let (buy, sell) = room(view.inventory, l.max_inventory);
        let quote = Quote { bid, ask, bid_size: self.size.min(buy), ask_size: self.size.min(sell) };
        (bid > 0 && bid < ask).then_some(quote)
    }
}

impl Brain for Skew {
    /// A new quote when the old one cannot fill on a side where there is room, when half its life is over, or when
    /// the mark has moved it more than `edge_bps` away from where this brain wants it.
    fn decide(&mut self, view: &View) -> Option<Quote> {
        let want = self.target(view)?;
        let (l, q) = (view.desk.limits, view.desk.quote);
        let (bid_live, ask_live) = view.live();
        let dead = (want.bid_size > 0 && !bid_live) || (want.ask_size > 0 && !ask_live);
        let old = view.slot.saturating_sub(view.desk.placed) * 2 >= l.max_age;
        let far = |have: u64, want: u64| have.abs_diff(want) as u128 * BPS as u128 > self.edge_bps as u128 * view.mark as u128;
        (dead || old || far(q.bid, want.bid) || far(q.ask, want.ask)).then_some(want)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: u64 = 1_000_000;

    fn view(mark: u64, inventory: i64) -> View {
        let limits = Limits { max_inventory: 10 * U, half_spread_bps: 50, max_fill: 4 * U, max_age: 20, paused: false };
        let quote = Quote { bid: 0, ask: 0, bid_size: 0, ask_size: 0 };
        View { desk: Desk { limits, quote, placed: 0, fills: 0 }, mark, inventory, slot: 100 }
    }

    #[test]
    fn the_edges_are_the_programs() {
        // 50 basis points around 100: 99.5 and 100.5, and one unit of price closer does not pass
        assert_eq!((highest_bid(100 * U, 50), lowest_ask(100 * U, 50)), (99_500_000, 100_500_000));
        for mark in [1, 3, 7, 99, 100 * U + 1, 123_456_789, MAX_PRICE] {
            for half in [0, 1, 50, 333, 9_999] {
                let (bid, ask) = (highest_bid(mark, half), lowest_ask(mark, half));
                assert!(bid as u128 * BPS as u128 <= mark as u128 * (BPS - half) as u128);
                assert!((bid + 1) as u128 * BPS as u128 > mark as u128 * (BPS - half) as u128);
                assert!(mark as u128 * (BPS + half) as u128 <= ask as u128 * BPS as u128);
                assert!(ask == 0 || mark as u128 * (BPS + half) as u128 > (ask - 1) as u128 * BPS as u128);
            }
        }
    }

    #[test]
    fn skew_stays_outside_the_owners_spread_and_under_the_cap() {
        let brain = Skew { edge_bps: 10, lean_bps: 40, size: 3 * U };
        for inventory in [-10, -7, -1, 0, 1, 7, 10] {
            let v = view(100 * U, inventory * U as i64);
            let q = brain.target(&v).unwrap();
            assert!(q.bid <= highest_bid(v.mark, 50) && q.ask >= lowest_ask(v.mark, 50));
            let (buy, sell) = room(v.inventory, 10 * U);
            assert!(q.bid_size <= buy && q.ask_size <= sell);
        }
        let (flat, long, short) = (view(100 * U, 0), view(100 * U, 10 * U as i64), view(100 * U, -10 * (U as i64)));
        let q = |v: &View| brain.target(v).unwrap();
        assert_eq!((q(&flat).bid, q(&flat).ask), (99_400_000, 100_600_000));
        assert_eq!((q(&long).bid, q(&long).ask, q(&long).bid_size), (99_000_000, 100_600_000, 0));
        assert_eq!((q(&short).bid, q(&short).ask, q(&short).ask_size), (99_400_000, 101_000_000, 0));
    }

    #[test]
    fn a_quote_is_left_alone_while_it_is_good() {
        let mut brain = Skew { edge_bps: 10, lean_bps: 40, size: 3 * U };
        let mut v = view(100 * U, 0);
        let first = brain.decide(&v).unwrap();
        v.desk.quote = first;
        v.desk.placed = v.slot;
        assert_eq!(brain.decide(&v), None);
        v.slot += 10; // half of 20 slots
        assert_eq!(brain.decide(&v), Some(first));
        v.desk.placed = v.slot;
        v.mark = 100 * U + 200_000; // 20 basis points up: the ask is now inside the owner's spread
        assert!(brain.decide(&v).is_some());
    }

    #[test]
    fn the_instruction_is_op_3_and_four_words() {
        let data = set_quote(&Quote { bid: 1, ask: 2, bid_size: 3, ask_size: 4 });
        assert_eq!(data.len(), 40);
        assert_eq!(data[0], 3);
        assert_eq!(u64::from_le_bytes(data[32..40].try_into().unwrap()), 4);
        assert_eq!(Desk::read(&[0; 399]), None);
    }
}

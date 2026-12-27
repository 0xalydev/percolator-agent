/-!
# The rules of the desk

Everything the program decides about a fill is in this file, as plain functions on 64-bit words. The program in
`Program.lean` calls these functions and nothing else to decide, and the theorems in `Proofs.lean` are about them.

A desk belongs to an owner, who sets four limits. An agent has its own key and can only place a two-sided quote.
Percolator's Core asks the desk for a price when a taker trades against the owner's portfolio.
-/
set_option autoImplicit false

namespace AgentMatcher

/-- Basis points in one. -/
def BPS : UInt64 := 10000
/-- Percolator's largest price. -/
def MAX_PRICE : UInt64 := 1000000000000
/-- Percolator's sides of a position. -/
def SIDE_FLAT : UInt8 := 0
def SIDE_LONG : UInt8 := 1
def SIDE_SHORT : UInt8 := 2

def U64_MAX : UInt64 := 0xFFFFFFFFFFFFFFFF

@[inline] def satAdd (a b : UInt64) : UInt64 := if b ≤ U64_MAX - a then a + b else U64_MAX
@[inline] def satSub (a b : UInt64) : UInt64 := if b ≤ a then a - b else 0
@[inline] def least (a b : UInt64) : UInt64 := if a ≤ b then a else b

/-- How many contracts the maker may still sell: a long position can be sold down and then `cap` short. -/
@[inline] def roomToSell (cap : UInt64) (side : UInt8) (contracts : UInt64) : UInt64 :=
  if side == SIDE_LONG then satAdd cap contracts
  else if side == SIDE_SHORT then satSub cap contracts
  else cap

/-- How many contracts the maker may still buy. -/
@[inline] def roomToBuy (cap : UInt64) (side : UInt8) (contracts : UInt64) : UInt64 :=
  if side == SIDE_SHORT then satAdd cap contracts
  else if side == SIDE_LONG then satSub cap contracts
  else cap

/-- The room on the side that this fill uses: the taker buys, so the maker sells. -/
@[inline] def room (takerBuys : Bool) (cap : UInt64) (side : UInt8) (contracts : UInt64) : UInt64 :=
  if takerBuys then roomToSell cap side contracts else roomToBuy cap side contracts

/-- The quantity of a fill: the smallest of what is asked, the largest fill, what the agent offers, and the room. -/
@[inline] def fillQty (asked maxFill offered room : UInt64) : UInt64 :=
  least (least asked maxFill) (least offered room)

/-- The maker sells at `price`, at least `half` basis points above the mark. -/
@[inline] def sellOk (price mark half : UInt64) : Bool := mark * (BPS + half) ≤ price * BPS

/-- The maker buys at `price`, at least `half` basis points below the mark. -/
@[inline] def buyOk (price mark half : UInt64) : Bool := price * BPS ≤ mark * (BPS - half)

/-- The price is no further from the mark than `band` basis points of it. -/
@[inline] def inBand (price mark band : UInt64) : Bool :=
  (if price ≤ mark then mark - price else price - mark) * BPS ≤ mark * band

/-- The quote was placed at `placed` and lives `maxAge` slots. -/
@[inline] def fresh (now placed maxAge : UInt64) : Bool := placed ≤ now && now - placed ≤ maxAge

/-- Everything the request and the settings must satisfy before a price is named. -/
@[inline] def askOk (side : UInt8) (asked mark band half : UInt64) : Bool :=
  side ≤ 2 && 0 < asked && 0 < mark && mark ≤ MAX_PRICE && band ≤ BPS && half ≤ BPS

/-- The price is a Percolator price, on the maker's side of the mark by the owner's spread, and inside the band. -/
@[inline] def priceOk (takerBuys : Bool) (price mark band half : UInt64) : Bool :=
  0 < price && price ≤ MAX_PRICE &&
    (if takerBuys then sellOk price mark half else buyOk price mark half) && inBand price mark band

/-- What an agent may place: two Percolator prices, the bid below the ask. -/
@[inline] def quoteOk (bid ask : UInt64) : Bool := 0 < bid && bid < ask && ask ≤ MAX_PRICE

/-- What an owner may set: a spread of at most all of the price, and a fill of at least one contract. -/
@[inline] def limitsOk (half maxFill maxAge : UInt64) : Bool := half ≤ BPS && 0 < maxFill && 0 < maxAge

end AgentMatcher

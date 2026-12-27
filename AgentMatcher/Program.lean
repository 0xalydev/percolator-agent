import LeanSVM.CPI
import AgentMatcher.Rules

/-!
# The desk, as compiled

One account, the desk, is both the settings and the answer that Percolator's Core reads. Four instructions:

* 0 `Init`      desk (writable, signer), owner (signer)
* 1 `SetLimits` desk (writable), owner (signer)
* 2 `Quote`     desk (writable), the maker's portfolio, the instructions sysvar; called by Core, nobody signs
* 3 `SetQuote`  desk (writable), agent (signer)

The data of `Quote` is Percolator's `MatcherRequest` with one row. Every decision is a function of `Rules.lean`.
-/
set_option autoImplicit false

namespace AgentMatcher
open LeanSVM LeanSVM.AccountView

/-! ### Errors -/
namespace E
  def badAccount  : UInt64 := 400
  def notOwner    : UInt64 := 401
  def notAgent    : UInt64 := 402
  def badLimits   : UInt64 := 403
  def badQuote    : UInt64 := 404
  def paused      : UInt64 := 405
  def stale       : UInt64 := 406
  def wrongMarket : UInt64 := 407
  def badRequest  : UInt64 := 408
  def badPrice    : UInt64 := 409
  def noRoom      : UInt64 := 410
  def wrongCaller : UInt64 := 411
  def oldPrice    : UInt64 := 412
  def badSysvar   : UInt64 := 413
end E

/-! ### The desk: 400 bytes

The first 144 bytes are Percolator's answer: `MRET`, a status, the request's number, then eight quotes of
(price, quantity). This desk writes quote 0 only. -/
namespace At
  def status       : UInt64 := 4
  def number       : UInt64 := 8
  def price        : UInt64 := 16
  def qty          : UInt64 := 24
  def owner        : UInt64 := 144
  def agent        : UInt64 := 176
  def dex          : UInt64 := 208
  def percolator   : UInt64 := 240
  def market       : UInt64 := 272
  def maxInventory : UInt64 := 280
  def halfSpread   : UInt64 := 288
  def maxFill      : UInt64 := 296
  def maxAge       : UInt64 := 304
  def paused       : UInt64 := 312
  def bid          : UInt64 := 320
  def ask          : UInt64 := 328
  def bidSize      : UInt64 := 336
  def askSize      : UInt64 := 344
  def placed       : UInt64 := 352
  def fills        : UInt64 := 360
end At

def deskSize : UInt64 := 400
/-- `MRET`. -/
def MAGIC_MRET : UInt32 := 0x5445524D
/-- `PFLO`, the marker of a Percolator portfolio; its DEX, owner and matcher account follow at 8, 40 and 72. -/
def MAGIC_PORTFOLIO : UInt32 := 0x4F4C4650
/-- Percolator's opcode of `TradeWithMatcher`. -/
def TRADE_WITH_MATCHER : UInt8 := 23

@[inline] def need (ok : Bool) (e : UInt64) : SolanaM Unit := SolanaM.require ok e

@[noinline] def sameKey (a b : Ptr) (e : UInt64) : SolanaM Unit := do
  need (← pubkeyEq a b) e

/-- An initialized desk of this program. -/
@[noinline] def desk (d : AccountView) (pid : Ptr) : SolanaM Unit := do
  AccountView.requireWritable d E.badAccount
  sameKey (ownerPtr d) pid E.badAccount
  need ((← dataLen d) == deskSize) E.badAccount
  need ((← readDataU32 d 0) == MAGIC_MRET) E.badAccount

/-! ### Op 0 `Init`

Data, 144 bytes: `[0, 0 × 7]`, the largest inventory, the half-spread in basis points, the largest fill, the life of
a quote in slots, the market's number, then the agent, the DEX and the Percolator program. The desk signs, so nobody
can take it between its creation and this instruction. -/
@[noinline] def init (input : Ptr) : SolanaM Unit := do
  let (d, owner, ix, pid) ← Input.parseStrict2 input
  need (ix.len == 144) E.badRequest
  AccountView.requireSigner d
  AccountView.requireSigner owner
  AccountView.requireWritable d E.badAccount
  sameKey (ownerPtr d) pid E.badAccount
  need ((← dataLen d) == deskSize) E.badAccount
  need ((← readDataU64 d 0) == 0) E.badAccount
  let cap ← loadU64 ix.ptr 8
  let half ← loadU64 ix.ptr 16
  let maxFill ← loadU64 ix.ptr 24
  let maxAge ← loadU64 ix.ptr 32
  let market ← loadU64 ix.ptr 40
  need (limitsOk half maxFill maxAge && market != 0) E.badLimits
  pubkeyCopy (dataPtr d + At.owner) (keyPtr owner)
  pubkeyCopy (dataPtr d + At.agent) (ix.ptr + 48)
  pubkeyCopy (dataPtr d + At.dex) (ix.ptr + 80)
  pubkeyCopy (dataPtr d + At.percolator) (ix.ptr + 112)
  writeDataU64 d At.market market
  writeDataU64 d At.maxInventory cap
  writeDataU64 d At.halfSpread half
  writeDataU64 d At.maxFill maxFill
  writeDataU64 d At.maxAge maxAge
  writeDataU32 d 0 MAGIC_MRET

/-! ### Op 1 `SetLimits`

Data, 72 bytes: `[1, paused, 0 × 6]`, the four limits, the agent. Only the owner. The agent's quote is wiped, so a
quote never outlives the limits it was placed under. -/
@[noinline] def setLimits (d owner : AccountView) (ix : ByteSlice) (pid : Ptr) : SolanaM Unit := do
  need (ix.len == 72) E.badRequest
  desk d pid
  AccountView.requireSigner owner
  sameKey (dataPtr d + At.owner) (keyPtr owner) E.notOwner
  let paused ← loadU8 ix.ptr 1
  let cap ← loadU64 ix.ptr 8
  let half ← loadU64 ix.ptr 16
  let maxFill ← loadU64 ix.ptr 24
  let maxAge ← loadU64 ix.ptr 32
  need (paused <= 1 && limitsOk half maxFill maxAge) E.badLimits
  pubkeyCopy (dataPtr d + At.agent) (ix.ptr + 40)
  writeDataU64 d At.maxInventory cap
  writeDataU64 d At.halfSpread half
  writeDataU64 d At.maxFill maxFill
  writeDataU64 d At.maxAge maxAge
  writeDataU64 d At.paused paused.toUInt64
  writeDataU64 d At.bid 0
  writeDataU64 d At.ask 0
  writeDataU64 d At.bidSize 0
  writeDataU64 d At.askSize 0
  writeDataU64 d At.placed 0

/-! ### Op 3 `SetQuote`

Data, 40 bytes: `[3, 0 × 7]`, bid, ask, the size offered on each. Only the agent. It writes the five words of the
quote and nothing else. -/
@[noinline] def setQuote (d agent : AccountView) (ix : ByteSlice) (pid : Ptr) : SolanaM Unit := do
  need (ix.len == 40) E.badRequest
  desk d pid
  AccountView.requireSigner agent
  sameKey (dataPtr d + At.agent) (keyPtr agent) E.notAgent
  let bid ← loadU64 ix.ptr 8
  let ask ← loadU64 ix.ptr 16
  need (quoteOk bid ask) E.badQuote
  let now ← getClockSlot
  writeDataU64 d At.bid bid
  writeDataU64 d At.ask ask
  writeDataU64 d At.bidSize (← loadU64 ix.ptr 24)
  writeDataU64 d At.askSize (← loadU64 ix.ptr 32)
  writeDataU64 d At.placed now

/-! ### Op 2 `Quote` -/

@[inline] def u16At (p : Ptr) (off : UInt64) : SolanaM UInt64 := do
  return (← loadU16 p off).toUInt64

/-- The running top-level instruction is `TradeWithMatcher` of the desk's Percolator program, and names the desk's
DEX, this portfolio as the maker's, and this desk. So the row of the request is Core's own count of the maker's
position, not a number that a direct caller made up. -/
@[noinline] def fromCore (d portfolio sysvar : AccountView) : SolanaM Unit := do
  -- `Sysvar1nstructions1111111111111111111111111`
  let k := keyPtr sysvar
  need ((← loadU64 k 0) == 0x66d17b1817d5a706 && (← loadU64 k 8) == 0xc0c2fd5504d4da35 &&
    (← loadU64 k 16) == 0xa57556218fc624c1 && (← loadU64 k 24) == 0x000000085fcbbadb) E.badSysvar
  let size ← dataLen sysvar
  let s := dataPtr sysvar
  need (6 <= size) E.badSysvar
  let count ← u16At s 0
  let current ← u16At s (size - 2)
  need (current < count && 2 + current * 2 + 2 <= size) E.badSysvar
  let start ← u16At s (2 + current * 2)
  need (start + 2 <= size) E.badSysvar
  let n ← u16At s start
  need (8 <= n && n <= 64 && start + 37 + n * 33 <= size) E.wrongCaller
  sameKey (s + (start + 3)) (dataPtr d + At.dex) E.wrongCaller
  sameKey (s + (start + 102)) (keyPtr portfolio) E.wrongCaller
  sameKey (s + (start + 168)) (keyPtr d) E.wrongCaller
  sameKey (s + (start + 2 + n * 33)) (dataPtr d + At.percolator) E.wrongCaller
  need (1 <= (← u16At s (start + 34 + n * 33))) E.wrongCaller
  need ((← loadU8 s (start + 36 + n * 33)) == TRADE_WITH_MATCHER) E.wrongCaller

/-- The portfolio is one of the desk's Percolator program and DEX, belongs to the desk's owner, and names this desk
as its matcher account. -/
@[noinline] def makerOf (d portfolio : AccountView) : SolanaM Unit := do
  sameKey (ownerPtr portfolio) (dataPtr d + At.percolator) E.wrongCaller
  need ((← dataLen portfolio) >= 136) E.wrongCaller
  need ((← readDataU32 portfolio 0) == MAGIC_PORTFOLIO) E.wrongCaller
  sameKey (dataPtr portfolio + 8) (dataPtr d + At.dex) E.wrongCaller
  sameKey (dataPtr portfolio + 40) (dataPtr d + At.owner) E.notOwner
  sameKey (dataPtr portfolio + 72) (keyPtr d) E.wrongCaller

@[noinline] def quote (input : Ptr) : SolanaM Unit := do
  let (d, portfolio, sysvar, ix, pid) ← Input.parseStrict3 input
  need (ix.len >= 64) E.badRequest
  need ((← loadU8 ix.ptr 0) == 2 && (← loadU8 ix.ptr 1) == 1) E.badRequest
  desk d pid
  need ((← readDataU64 d At.paused) == 0) E.paused
  makerOf d portfolio
  fromCore d portfolio sysvar
  -- the one row of the request
  let row := ix.ptr + 16
  let takerBuys ← loadU8 row 0
  let old ← loadU8 row 1
  let side ← loadU8 row 2
  let market ← loadU64 row 8
  let asked ← loadU64 row 16
  let mark ← loadU64 row 24
  let band ← loadU64 row 32
  let contracts ← loadU64 row 40
  need (old == 0) E.oldPrice
  need (takerBuys <= 1) E.badRequest
  need (market == (← readDataU64 d At.market)) E.wrongMarket
  let cap ← readDataU64 d At.maxInventory
  let half ← readDataU64 d At.halfSpread
  let maxFill ← readDataU64 d At.maxFill
  need (askOk side asked mark band half) E.badRequest
  need (fresh (← getClockSlot) (← readDataU64 d At.placed) (← readDataU64 d At.maxAge)) E.stale
  let buys := takerBuys == 1
  let price ← readDataU64 d (if buys then At.ask else At.bid)
  let sizeAt := if buys then At.askSize else At.bidSize
  let offered ← readDataU64 d sizeAt
  need (priceOk buys price mark band half) E.badPrice
  let qty := fillQty asked maxFill offered (room buys cap side contracts)
  need (qty > 0) E.noRoom
  writeDataU32 d At.status 0
  writeDataU64 d At.number (← loadU64 ix.ptr 8)
  writeDataU64 d At.price price
  writeDataU64 d At.qty qty
  writeDataU64 d sizeAt (offered - qty)
  writeDataU64 d At.fills ((← readDataU64 d At.fills) + 1)

/-! ### The entry -/

def entrypoint (input : Ptr) : SolanaM Unit := do
  let n ← Input.numAccounts input
  if n == 3 then return ← quote input
  need (n == 2) E.badRequest
  let (d, who, ix, pid) ← Input.parseStrict2 input
  need (ix.len >= 1) E.badRequest
  let op ← loadU8 ix.ptr 0
  if op == 0 then return ← init input
  if op == 1 then return ← setLimits d who ix pid
  need (op == 3) E.badRequest
  setQuote d who ix pid

end AgentMatcher

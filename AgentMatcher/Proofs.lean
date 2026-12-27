import AgentMatcher.Rules

/-!
# What the rules guarantee

`answer` is the decision of the `Quote` instruction, written once more without the account bytes: the same functions
of `Rules.lean`, in the same order as `Program.quote`. The theorems say what holds for every answer it gives, for any
quote the agent placed and any request.

1. `answer_good`: the answer is one that Percolator's Core accepts as well formed.
2. `answer_spread`: the maker sells at least `half` basis points above the mark, and buys at least `half` below.
3. `answer_inventory`: after the fill the maker's position is no larger than the cap, or than it was before.
4. `answer_limits`: no more than the largest fill, and no more than the agent offered.
5. `answer_fresh`, `answer_running`: no answer from an old quote, none while paused.
6. `place_keeps_limits`: placing a quote does not change the limits.
-/
set_option autoImplicit false

namespace AgentMatcher

/-! ### Words as numbers -/

theorem max_sub (a : UInt64) : (U64_MAX - a).toNat = 18446744073709551615 - a.toNat := by
  have lt : a.toNat < 18446744073709551616 := a.toNat_lt
  have le : a ≤ U64_MAX := UInt64.le_iff_toNat_le.mpr (by show a.toNat ≤ 18446744073709551615; omega)
  rw [UInt64.toNat_sub_of_le _ _ le]
  rfl

theorem satAdd_le (a b : UInt64) : (satAdd a b).toNat ≤ a.toNat + b.toNat := by
  have lt : a.toNat < 18446744073709551616 := a.toNat_lt
  unfold satAdd
  split
  · rename_i h
    have h' := UInt64.le_iff_toNat_le.mp h
    rw [max_sub] at h'
    rw [UInt64.toNat_add, Nat.mod_eq_of_lt (by omega)]
    exact Nat.le_refl _
  · rename_i h
    have h' : ¬ b.toNat ≤ (U64_MAX - a).toNat := fun x => h (UInt64.le_iff_toNat_le.mpr x)
    rw [max_sub] at h'
    have : U64_MAX.toNat = 18446744073709551615 := rfl
    omega

theorem satSub_eq (a b : UInt64) : (satSub a b).toNat = a.toNat - b.toNat := by
  unfold satSub
  split
  · rename_i h
    exact UInt64.toNat_sub_of_le _ _ h
  · rename_i h
    have : ¬ b.toNat ≤ a.toNat := fun x => h (UInt64.le_iff_toNat_le.mpr x)
    simp
    omega

theorem least_le_left (a b : UInt64) : (least a b).toNat ≤ a.toNat := by
  unfold least
  split
  · exact Nat.le_refl _
  · rename_i h
    have : ¬ a.toNat ≤ b.toNat := fun x => h (UInt64.le_iff_toNat_le.mpr x)
    omega

theorem least_le_right (a b : UInt64) : (least a b).toNat ≤ b.toNat := by
  unfold least
  split
  · rename_i h
    exact UInt64.le_iff_toNat_le.mp h
  · exact Nat.le_refl _

theorem fillQty_le_asked (asked maxFill offered room : UInt64) :
    (fillQty asked maxFill offered room).toNat ≤ asked.toNat :=
  Nat.le_trans (least_le_left _ _) (least_le_left _ _)

theorem fillQty_le_maxFill (asked maxFill offered room : UInt64) :
    (fillQty asked maxFill offered room).toNat ≤ maxFill.toNat :=
  Nat.le_trans (least_le_left _ _) (least_le_right _ _)

theorem fillQty_le_offered (asked maxFill offered room : UInt64) :
    (fillQty asked maxFill offered room).toNat ≤ offered.toNat :=
  Nat.le_trans (least_le_right _ _) (least_le_left _ _)

theorem fillQty_le_room (asked maxFill offered room : UInt64) :
    (fillQty asked maxFill offered room).toNat ≤ room.toNat :=
  Nat.le_trans (least_le_right _ _) (least_le_right _ _)

/-! ### The position -/

/-- The maker's position as Core tells it: contracts, long above zero. -/
def position (side : UInt8) (contracts : UInt64) : Int :=
  if side == SIDE_LONG then (contracts.toNat : Int)
  else if side == SIDE_SHORT then -(contracts.toNat : Int)
  else 0

/-- The position after the maker sold (`takerBuys`) or bought `qty`. -/
def after (takerBuys : Bool) (side : UInt8) (contracts qty : UInt64) : Int :=
  if takerBuys then position side contracts - qty.toNat else position side contracts + qty.toNat

theorem long_ne_short (side : UInt8) (hl : (side == SIDE_LONG) = true) (hs : (side == SIDE_SHORT) = true) : False := by
  have a := eq_of_beq hl
  have b := eq_of_beq hs
  rw [a] at b
  exact absurd b (by decide)

theorem room_bounds (takerBuys : Bool) (cap : UInt64) (side : UInt8) (contracts qty : UInt64)
    (h : qty.toNat ≤ (room takerBuys cap side contracts).toNat) :
    (after takerBuys side contracts qty).natAbs ≤ max (position side contracts).natAbs cap.toNat := by
  have add := satAdd_le cap contracts
  have sub := satSub_eq cap contracts
  unfold room roomToSell roomToBuy at h
  unfold after position
  by_cases hl : (side == SIDE_LONG) = true <;> by_cases hs : (side == SIDE_SHORT) = true
  · exact (long_ne_short side hl hs).elim
  · cases takerBuys <;> simp only [hl, hs, Bool.false_eq_true, ↓reduceIte] at h ⊢ <;> omega
  · cases takerBuys <;> simp only [hl, hs, Bool.false_eq_true, ↓reduceIte] at h ⊢ <;> omega
  · cases takerBuys <;> simp only [hl, hs, Bool.false_eq_true, ↓reduceIte] at h ⊢ <;> omega

/-! ### The spread -/

theorem bps_toNat : BPS.toNat = 10000 := rfl
theorem max_price_toNat : MAX_PRICE.toNat = 1000000000000 := rfl

theorem mul_toNat (a b : UInt64) (h : a.toNat * b.toNat < 2 ^ 64) : (a * b).toNat = a.toNat * b.toNat := by
  rw [UInt64.toNat_mul, Nat.mod_eq_of_lt h]

theorem small_product (a b : Nat) (ha : a ≤ 1000000000000) (hb : b ≤ 20000) : a * b < 2 ^ 64 :=
  Nat.lt_of_le_of_lt (Nat.mul_le_mul ha hb) (by decide)

theorem sellOk_spread (price mark half : UInt64) (hm : mark ≤ MAX_PRICE) (hp : price ≤ MAX_PRICE) (hh : half ≤ BPS)
    (h : sellOk price mark half = true) : mark.toNat * (10000 + half.toNat) ≤ price.toNat * 10000 := by
  have hm' := UInt64.le_iff_toNat_le.mp hm
  have hp' := UInt64.le_iff_toNat_le.mp hp
  have hh' := UInt64.le_iff_toNat_le.mp hh
  rw [max_price_toNat] at hm' hp'
  rw [bps_toNat] at hh'
  have sum : (BPS + half).toNat = 10000 + half.toNat := by
    rw [UInt64.toNat_add, bps_toNat, Nat.mod_eq_of_lt (by omega)]
  unfold sellOk at h
  have h' := UInt64.le_iff_toNat_le.mp (of_decide_eq_true h)
  rw [mul_toNat _ _ (by rw [sum]; exact small_product _ _ hm' (by omega)),
    mul_toNat _ _ (by rw [bps_toNat]; exact small_product _ _ hp' (by omega)), sum, bps_toNat] at h'
  exact h'

theorem buyOk_spread (price mark half : UInt64) (hm : mark ≤ MAX_PRICE) (hp : price ≤ MAX_PRICE) (hh : half ≤ BPS)
    (h : buyOk price mark half = true) : price.toNat * 10000 ≤ mark.toNat * (10000 - half.toNat) := by
  have hm' := UInt64.le_iff_toNat_le.mp hm
  have hp' := UInt64.le_iff_toNat_le.mp hp
  have hh' := UInt64.le_iff_toNat_le.mp hh
  rw [max_price_toNat] at hm' hp'
  rw [bps_toNat] at hh'
  have diff : (BPS - half).toNat = 10000 - half.toNat := by
    rw [UInt64.toNat_sub_of_le _ _ hh, bps_toNat]
  unfold buyOk at h
  have h' := UInt64.le_iff_toNat_le.mp (of_decide_eq_true h)
  rw [mul_toNat _ _ (by rw [bps_toNat]; exact small_product _ _ hp' (by omega)),
    mul_toNat _ _ (by rw [diff]; exact small_product _ _ hm' (by omega)), diff, bps_toNat] at h'
  exact h'

/-! ### The decision of `Quote` -/

/-- What the owner set. -/
structure Limits where
  (cap half maxFill maxAge : UInt64)
  paused : Bool

/-- What the agent placed, and when. -/
structure Placed where
  (bid ask bidSize askSize slot : UInt64)

structure Desk where
  limits : Limits
  quote : Placed

/-- One row of Core's request. -/
structure Asked where
  takerBuys : Bool
  oldPrice : Bool
  side : UInt8
  (qty mark band contracts : UInt64)

/-- The agent's price and size on the side that the taker takes. -/
def quotedPrice (d : Desk) (a : Asked) : UInt64 := if a.takerBuys then d.quote.ask else d.quote.bid
def quotedSize (d : Desk) (a : Asked) : UInt64 := if a.takerBuys then d.quote.askSize else d.quote.bidSize

/-- The quantity of the fill. -/
def filled (d : Desk) (a : Asked) : UInt64 :=
  fillQty a.qty d.limits.maxFill (quotedSize d a) (room a.takerBuys d.limits.cap a.side a.contracts)

/-- The price and the quantity that `Quote` writes at slot `now`, or nothing. -/
def answer (d : Desk) (a : Asked) (now : UInt64) : Option (UInt64 × UInt64) :=
  if d.limits.paused = true then none
  else if a.oldPrice = true then none
  else if askOk a.side a.qty a.mark a.band d.limits.half = false then none
  else if fresh now d.quote.slot d.limits.maxAge = false then none
  else if priceOk a.takerBuys (quotedPrice d a) a.mark a.band d.limits.half = false then none
  else if filled d a > 0 then some (quotedPrice d a, filled d a) else none

/-- Everything that an answer went through. -/
theorem answer_some (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    d.limits.paused = false ∧ a.oldPrice = false ∧ askOk a.side a.qty a.mark a.band d.limits.half = true ∧
    fresh now d.quote.slot d.limits.maxAge = true ∧ price = quotedPrice d a ∧
    priceOk a.takerBuys price a.mark a.band d.limits.half = true ∧ qty = filled d a ∧ qty > 0 := by
  unfold answer at h
  split at h
  · exact absurd h (by simp)
  split at h
  · exact absurd h (by simp)
  split at h
  · exact absurd h (by simp)
  split at h
  · exact absurd h (by simp)
  split at h
  · exact absurd h (by simp)
  split at h
  · rename_i hp ho hk hf hpr hq
    simp only [Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨rfl, rfl⟩ := h
    exact ⟨by simpa using hp, by simpa using ho, by simpa using hk, by simpa using hf, rfl, by simpa using hpr,
      rfl, hq⟩
  · exact absurd h (by simp)

/-- 1. **A good answer**: a Percolator price, and a quantity from 1 to the one asked. -/
theorem answer_good (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    0 < price ∧ price ≤ MAX_PRICE ∧ 0 < qty ∧ qty.toNat ≤ a.qty.toNat := by
  obtain ⟨_, _, _, _, _, hpr, rfl, hq⟩ := answer_some d a now price qty h
  unfold priceOk at hpr
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hpr
  exact ⟨hpr.1.1.1, hpr.1.1.2, hq, fillQty_le_asked _ _ _ _⟩

/-- 2. **The owner's spread**: the maker sells at least `half` basis points above the mark and buys at least `half`
below it, whatever the agent placed. -/
theorem answer_spread (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    if a.takerBuys then a.mark.toNat * (10000 + d.limits.half.toNat) ≤ price.toNat * 10000
    else price.toNat * 10000 ≤ a.mark.toNat * (10000 - d.limits.half.toNat) := by
  obtain ⟨_, _, hk, _, _, hpr, _, _⟩ := answer_some d a now price qty h
  unfold askOk at hk
  unfold priceOk at hpr
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hk hpr
  obtain ⟨⟨⟨⟨⟨_, _⟩, _⟩, hm⟩, _⟩, hh⟩ := hk
  obtain ⟨⟨⟨_, hp⟩, hside⟩, _⟩ := hpr
  cases hb : a.takerBuys <;> simp only [hb, Bool.false_eq_true, ↓reduceIte] at hside ⊢
  · exact buyOk_spread _ _ _ hm hp hh hside
  · exact sellOk_spread _ _ _ hm hp hh hside

/-- 3. **The inventory cap**: after the fill the maker's position is no larger than the cap, or than it was. -/
theorem answer_inventory (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    (after a.takerBuys a.side a.contracts qty).natAbs ≤ max (position a.side a.contracts).natAbs d.limits.cap.toNat := by
  obtain ⟨_, _, _, _, _, _, rfl, _⟩ := answer_some d a now price qty h
  exact room_bounds _ _ _ _ _ (fillQty_le_room _ _ _ _)

/-- A position inside the cap stays inside the cap. -/
theorem answer_inside (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty))
    (inside : (position a.side a.contracts).natAbs ≤ d.limits.cap.toNat) :
    (after a.takerBuys a.side a.contracts qty).natAbs ≤ d.limits.cap.toNat := by
  have := answer_inventory d a now price qty h
  omega

/-- 4. **The largest fill, and the agent's size**. -/
theorem answer_limits (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    qty.toNat ≤ d.limits.maxFill.toNat ∧ qty.toNat ≤ (quotedSize d a).toNat := by
  obtain ⟨_, _, _, _, _, _, rfl, _⟩ := answer_some d a now price qty h
  exact ⟨fillQty_le_maxFill _ _ _ _, fillQty_le_offered _ _ _ _⟩

/-- 5. **No answer from an old quote**: the quote was placed at most `maxAge` slots ago. -/
theorem answer_fresh (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    d.quote.slot.toNat ≤ now.toNat ∧ now.toNat - d.quote.slot.toNat ≤ d.limits.maxAge.toNat := by
  obtain ⟨_, _, _, hf, _, _, _, _⟩ := answer_some d a now price qty h
  unfold fresh at hf
  simp only [Bool.and_eq_true, decide_eq_true_eq] at hf
  have h1 := UInt64.le_iff_toNat_le.mp hf.1
  have h2 := UInt64.le_iff_toNat_le.mp hf.2
  rw [UInt64.toNat_sub_of_le _ _ hf.1] at h2
  exact ⟨h1, h2⟩

/-- **None while paused, none at an old price.** -/
theorem answer_running (d : Desk) (a : Asked) (now price qty : UInt64) (h : answer d a now = some (price, qty)) :
    d.limits.paused = false ∧ a.oldPrice = false := by
  obtain ⟨hp, ho, _⟩ := answer_some d a now price qty h
  exact ⟨hp, ho⟩

/-! ### The agent -/

/-- What `SetQuote` does to a desk at slot `now`, or nothing. -/
def place (d : Desk) (bid ask bidSize askSize now : UInt64) : Option Desk :=
  if quoteOk bid ask then some { d with quote := ⟨bid, ask, bidSize, askSize, now⟩ } else none

/-- 6. **The agent cannot move the limits.** -/
theorem place_keeps_limits (d d' : Desk) (bid ask bidSize askSize now : UInt64)
    (h : place d bid ask bidSize askSize now = some d') : d'.limits = d.limits := by
  unfold place at h
  split at h
  · simp only [Option.some.injEq] at h
    rw [← h]
  · exact absurd h (by simp)

/-- So every answer after any number of quotes of the agent is still bound by the owner's limits: the theorems above
hold for every desk, and placing a quote gives a desk with the same limits. -/
theorem after_placing (d d' : Desk) (bid ask bidSize askSize placedAt : UInt64) (a : Asked) (now price qty : UInt64)
    (hp : place d bid ask bidSize askSize placedAt = some d') (h : answer d' a now = some (price, qty)) :
    (if a.takerBuys then a.mark.toNat * (10000 + d.limits.half.toNat) ≤ price.toNat * 10000
      else price.toNat * 10000 ≤ a.mark.toNat * (10000 - d.limits.half.toNat)) ∧
    (after a.takerBuys a.side a.contracts qty).natAbs ≤ max (position a.side a.contracts).natAbs d.limits.cap.toNat ∧
    qty.toNat ≤ d.limits.maxFill.toNat := by
  have same := place_keeps_limits d d' bid ask bidSize askSize placedAt hp
  rw [← same]
  exact ⟨answer_spread d' a now price qty h, answer_inventory d' a now price qty h,
    (answer_limits d' a now price qty h).1⟩

end AgentMatcher

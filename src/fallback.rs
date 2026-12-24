leanfran::lean! {
    pub mod model;
    r#"
    structure Keep where
      lines : List Nat
      verbatim : List Nat
      deriving DecidableEq, Repr

    inductive Mode where
      | canonical | lineBreaks | source
      deriving DecidableEq, Repr

    inductive Blame where
      | commands (indices : List Nat)
      | file
      deriving DecidableEq, Repr

    def mode (keep : Keep) (index : Nat) : Mode :=
      if keep.verbatim.contains index then .source
      else if keep.lines.contains index then .lineBreaks
      else .canonical

    def escalateOne (keep : Keep) (index : Nat) : Option Keep :=
      match mode keep index with
      | .canonical => some { keep with lines := keep.lines ++ [index] }
      | .lineBreaks => some { keep with verbatim := keep.verbatim ++ [index] }
      | .source => none

    def escalate (keep : Keep) : List Nat → Option Keep
      | [] => some keep
      | index :: rest =>
        match escalateOne keep index with
        | some next => escalate next rest
        | none => none

    def lineKept (applied verbatim : List Nat) : List Nat :=
      applied.filter fun index => !verbatim.contains index

    def level (keep : Keep) (index : Nat) : Nat :=
      match mode keep index with
      | .canonical => 0
      | .lineBreaks => 1
      | .source => 2

    def total (keep : Keep) : Nat → Nat
      | 0 => 0
      | count + 1 => total keep count + level keep count

    def differingFrom (index : Nat) (found : List Nat) : List String → List String → List Nat
      | a :: as, b :: bs => differingFrom (index + 1) (if a = b then found else index :: found) as bs
      | _, _ => found.reverse

    def differing (a b : List String) : List Nat := differingFrom 0 [] a b

    def commandTrees (trees : List String) : List String := trees.drop 1

    def blame (original other : List String) : Blame :=
      let a := commandTrees original
      let b := commandTrees other
      match differing a b with
      | [] =>
        if a.length = b.length || a.isEmpty || b.isEmpty then .file
        else .commands [min a.length b.length - 1]
      | first :: rest => if a.length = b.length then .commands (first :: rest) else .commands [first]

    def syntaxVerdict (original other : List String) (tokens otherTokens : Nat) : Option Blame :=
      if original = other ∧ tokens = otherTokens then none else some (blame original other)

    def firstDifferenceFrom (index : Nat) : List (List String) → List (List String) → Option Nat
      | a :: as, b :: bs => if a = b then firstDifferenceFrom (index + 1) as bs else some index
      | _, _ => none

    def commentVerdict (original formatted : List String)
        (byCommand formattedByCommand : List (List String)) : Option Blame :=
      if original = formatted then none
      else
        match firstDifferenceFrom 0 byCommand formattedByCommand with
        | some index => some (.commands [index])
        | none => some .file

    def commandAtFrom (index best offset : Nat) : List Nat → Nat
      | [] => best
      | start :: rest => commandAtFrom (index + 1) (if start ≤ offset then index else best) offset rest

    def commandAt (starts : List Nat) (offset : Nat) : Nat := commandAtFrom 0 0 offset starts

    def stabilityVerdict (starts : List Nat) (difference : Option Nat) : Option Blame :=
      difference.map fun offset => .commands [commandAt starts offset]

    def parseBlame (starts : Option (List Nat)) (offset : Option Nat) : Blame :=
      match starts, offset with
      | some starts, some offset => .commands [commandAt starts offset]
      | _, _ => .file

    def Blame.within (count : Nat) : Blame → Bool
      | .file => true
      | .commands indices => indices.all (· < count)

    def rangesFrom (length previous : Nat) : List (Nat × Nat) → Bool
      | [] => true
      | range :: rest =>
        previous ≤ range.1 && range.1 ≤ range.2 && range.2 ≤ length && rangesFrom length range.2 rest

    def validRanges (length : Nat) (ranges : List (Nat × Nat)) : Bool := rangesFrom length 0 ranges

    theorem escalateOne_none_iff (keep : Keep) (index : Nat) :
        escalateOne keep index = none ↔ mode keep index = .source := by
      unfold escalateOne
      split <;> simp_all

    theorem escalateOne_level (keep next : Keep) (index : Nat)
        (h : escalateOne keep index = some next) : level next index = level keep index + 1 := by
      unfold escalateOne at h
      unfold level
      split at h
      next hm =>
        cases h
        have hv : index ∉ keep.verbatim := by
          unfold mode at hm
          split at hm <;> simp_all
        simp [mode, hv]
      next hm =>
        cases h
        simp [mode]
      next => cases h

    theorem escalateOne_other (keep next : Keep) (index other : Nat)
        (h : escalateOne keep index = some next) (hne : other ≠ index) :
        mode next other = mode keep other := by
      unfold escalateOne at h
      split at h
      · cases h; simp [mode, hne]
      · cases h; simp [mode, hne]
      · cases h

    theorem total_le (keep : Keep) (count : Nat) : total keep count ≤ 2 * count := by
      induction count with
      | zero => simp [total]
      | succ count ih =>
        have : level keep count ≤ 2 := by
          unfold level
          split <;> omega
        simp only [total]
        omega

    theorem escalateOne_total (keep next : Keep) (index : Nat)
        (h : escalateOne keep index = some next) :
        ∀ count, index < count → total next count = total keep count + 1 := by
      have hother : ∀ other, other ≠ index → level next other = level keep other := by
        intro other hne
        simp [level, escalateOne_other keep next index other h hne]
      have hbelow : ∀ count, count ≤ index → total next count = total keep count := by
        intro count
        induction count with
        | zero => intro _; rfl
        | succ count ih =>
          intro hle
          simp only [total]
          rw [ih (by omega), hother count (by omega)]
      intro count
      induction count with
      | zero => intro hlt; omega
      | succ count ih =>
        intro hlt
        simp only [total]
        by_cases heq : count = index
        · subst heq
          rw [hbelow count (Nat.le_refl count), escalateOne_level keep next count h]
          omega
        · rw [ih (by omega), hother count heq]
          omega

    theorem escalate_total (count : Nat) (indices : List Nat) :
        ∀ keep next, (∀ index ∈ indices, index < count) → escalate keep indices = some next →
          total next count = total keep count + indices.length := by
      induction indices with
      | nil =>
        intro keep next _ h
        simp [escalate] at h
        simp [h]
      | cons index rest ih =>
        intro keep next hall h
        unfold escalate at h
        split at h
        next middle hstep =>
          have h1 := escalateOne_total keep middle index hstep count (hall index (by simp))
          have h2 := ih middle next (fun i hi => hall i (by simp [hi])) h
          simp only [List.length_cons]
          omega
        next => cases h

    theorem lineKept_mode (applied verbatim : List Nat) (index : Nat)
        (h : index ∈ lineKept applied verbatim) : mode ⟨applied, verbatim⟩ index = .lineBreaks := by
      simp [lineKept] at h
      simp [mode, h]

    theorem mem_lineKept_iff (applied verbatim : List Nat) (index : Nat) :
        index ∈ lineKept applied verbatim ↔ index ∈ applied ∧ index ∉ verbatim := by
      simp [lineKept]

    theorem differingFrom_append (a b : List String) :
        ∀ index found, differingFrom index found a b = found.reverse ++ differingFrom index [] a b := by
      induction a generalizing b with
      | nil => intro index found; simp [differingFrom]
      | cons x xs ih =>
        intro index found
        cases b with
        | nil => simp [differingFrom]
        | cons y ys =>
          unfold differingFrom
          rw [ih ys (index + 1) (if x = y then found else index :: found)]
          rw [ih ys (index + 1) (if x = y then [] else [index])]
          split <;> simp

    theorem differingFrom_bound (a b : List String) :
        ∀ index i, i ∈ differingFrom index [] a b → index ≤ i ∧ i < index + a.length ∧ i < index + b.length := by
      induction a generalizing b with
      | nil => intro index i h; simp [differingFrom] at h
      | cons x xs ih =>
        intro index i h
        cases b with
        | nil => simp [differingFrom] at h
        | cons y ys =>
          unfold differingFrom at h
          rw [differingFrom_append] at h
          simp only [List.mem_append, List.length_cons] at *
          rcases h with h | h
          · split at h
            · simp at h
            · simp at h
              omega
          · have := ih ys (index + 1) i h
            omega

    theorem differingFrom_nil (a b : List String) :
        ∀ index, a.length = b.length → differingFrom index [] a b = [] → a = b := by
      induction a generalizing b with
      | nil =>
        intro index hlen _
        cases b with
        | nil => rfl
        | cons y ys => simp at hlen
      | cons x xs ih =>
        intro index hlen h
        cases b with
        | nil => simp at hlen
        | cons y ys =>
          unfold differingFrom at h
          rw [differingFrom_append] at h
          simp only [List.append_eq_nil_iff, List.reverse_eq_nil_iff] at h
          have hxy : x = y := by
            by_cases hxy : x = y
            · exact hxy
            · simp [hxy] at h
          have := ih ys (index + 1) (by simpa using hlen) h.2
          simp [hxy, this]

    theorem differingFrom_self (a : List String) : ∀ index, differingFrom index [] a a = [] := by
      induction a with
      | nil => intro index; rfl
      | cons x xs ih => intro index; simp [differingFrom, ih]

    theorem blame_bound (original other : List String) (indices : List Nat)
        (h : blame original other = .commands indices) :
        ∀ index ∈ indices, index < (commandTrees original).length := by
      intro index hmem
      unfold blame at h
      simp only at h
      split at h
      next hd =>
        split at h
        · cases h
        · rename_i hcond
          cases h
          simp at hcond
          simp at hmem
          have : (commandTrees original).length ≠ 0 := by
            intro hz
            exact hcond.1.2 (List.length_eq_zero_iff.mp hz)
          omega
      next first rest hd =>
        have hall : ∀ i ∈ first :: rest, i < (commandTrees original).length := by
          intro i hi
          have := differingFrom_bound (commandTrees original) (commandTrees other) 0 i
            (by unfold differing at hd; rw [hd]; exact hi)
          omega
        split at h
        · cases h; exact hall index hmem
        · cases h
          simp at hmem
          subst hmem
          exact hall index (by simp)

    theorem blame_self (trees : List String) : blame trees trees = .file := by
      simp [blame, differing, differingFrom_self]

    theorem blame_file (original other : List String) (h : blame original other = .file) :
        commandTrees original = commandTrees other ∨ commandTrees original = [] ∨
          commandTrees other = [] := by
      unfold blame at h
      simp only at h
      split at h
      next hd =>
        split at h
        next hcond =>
          simp at hcond
          rcases hcond with (hlen | hempty) | hempty
          · exact Or.inl (differingFrom_nil _ _ 0 hlen hd)
          · exact Or.inr (Or.inl hempty)
          · exact Or.inr (Or.inr hempty)
        next => cases h
      next => split at h <;> cases h

    theorem syntaxVerdict_none_iff (original other : List String) (tokens otherTokens : Nat) :
        syntaxVerdict original other tokens otherTokens = none ↔
          original = other ∧ tokens = otherTokens := by
      unfold syntaxVerdict
      split <;> simp_all

    theorem commentVerdict_none_iff (original formatted : List String)
        (byCommand formattedByCommand : List (List String)) :
        commentVerdict original formatted byCommand formattedByCommand = none ↔
          original = formatted := by
      unfold commentVerdict
      split
      · simp_all
      · split <;> simp_all

    theorem commandAtFrom_bound (offset : Nat) (starts : List Nat) :
        ∀ index best, commandAtFrom index best offset starts = best ∨
          (index ≤ commandAtFrom index best offset starts ∧
            commandAtFrom index best offset starts < index + starts.length) := by
      induction starts with
      | nil => intro index best; exact Or.inl rfl
      | cons start rest ih =>
        intro index best
        unfold commandAtFrom
        rcases ih (index + 1) (if start ≤ offset then index else best) with h | h
        · rw [h]
          split
          · exact Or.inr ⟨Nat.le_refl index, by simp⟩
          · exact Or.inl rfl
        · exact Or.inr ⟨by omega, by simp only [List.length_cons]; omega⟩

    theorem commandAt_lt (starts : List Nat) (offset : Nat) (h : starts ≠ []) :
        commandAt starts offset < starts.length := by
      have hpos : 0 < starts.length := List.length_pos_iff.mpr h
      rcases commandAtFrom_bound offset starts 0 0 with h | h
      · unfold commandAt
        rw [h]
        exact hpos
      · unfold commandAt
        omega

    theorem commandAtFrom_last (offset : Nat) (starts : List Nat) :
        ∀ index best i, (h : i < starts.length) → starts[i] ≤ offset →
          index + i ≤ commandAtFrom index best offset starts := by
      induction starts with
      | nil => intro index best i h; simp at h
      | cons start rest ih =>
        intro index best i h hle
        unfold commandAtFrom
        cases i with
        | zero =>
          simp at hle
          simp only [hle, ite_true]
          rcases commandAtFrom_bound offset rest (index + 1) index with h | h <;> omega
        | succ i =>
          have := ih (index + 1) (if start ≤ offset then index else best) i
            (by simpa using h) (by simpa using hle)
          omega

    theorem commandAt_last (starts : List Nat) (offset i : Nat) (h : i < starts.length)
        (hle : starts[i] ≤ offset) : i ≤ commandAt starts offset := by
      have := commandAtFrom_last offset starts 0 0 i h hle
      unfold commandAt
      omega

    theorem escalate_isSome (keep : Keep) (indices : List Nat)
        (hfresh : ∀ index ∈ indices, index ∉ keep.verbatim) (hnodup : indices.Nodup) :
        (escalate keep indices).isSome = true := by
      induction indices generalizing keep with
      | nil => simp [escalate]
      | cons index rest ih =>
        have hindex : index ∉ keep.verbatim := hfresh index (by simp)
        have hrest : index ∉ rest := (List.nodup_cons.mp hnodup).1
        unfold escalate
        cases hone : escalateOne keep index with
        | none =>
          have hmode := (escalateOne_none_iff keep index).mp hone
          unfold mode at hmode
          split at hmode
          · simp_all
          · split at hmode <;> cases hmode
        | some next =>
          simp only
          apply ih next
          · intro other hother
            have hold : other ∉ keep.verbatim := hfresh other (by simp [hother])
            have hne : other ≠ index := fun heq => hrest (heq ▸ hother)
            unfold escalateOne at hone
            split at hone
            · cases hone; exact hold
            · cases hone; simp [hold, hne]
            · cases hone
          · exact (List.nodup_cons.mp hnodup).2

    theorem firstDifferenceFrom_some (a b : List (List String)) :
        ∀ start index, firstDifferenceFrom start a b = some index →
          start ≤ index ∧ a[index - start]? ≠ b[index - start]? ∧
            index - start < a.length ∧ index - start < b.length ∧
            ∀ j, j < index - start → a[j]? = b[j]? := by
      induction a generalizing b with
      | nil => intro start index h; simp [firstDifferenceFrom] at h
      | cons x xs ih =>
        intro start index h
        cases b with
        | nil => simp [firstDifferenceFrom] at h
        | cons y ys =>
          unfold firstDifferenceFrom at h
          split at h
          next heq =>
            obtain ⟨hle, hne, hla, hlb, hall⟩ := ih ys (start + 1) index h
            have hsub : index - start = (index - (start + 1)) + 1 := by omega
            refine ⟨by omega, ?_, ?_, ?_, ?_⟩
            · rw [hsub]; simpa using hne
            · rw [hsub]; simpa using hla
            · rw [hsub]; simpa using hlb
            · intro j hj
              cases j with
              | zero => simp [heq]
              | succ j => simpa using hall j (by omega)
          next hne =>
            cases h
            simp [hne]

    theorem firstDifferenceFrom_none (a b : List (List String)) :
        ∀ start, firstDifferenceFrom start a b = none →
          ∀ j, j < a.length → j < b.length → a[j]? = b[j]? := by
      induction a generalizing b with
      | nil => intro start _ j hj; simp at hj
      | cons x xs ih =>
        intro start h j hja hjb
        cases b with
        | nil => simp at hjb
        | cons y ys =>
          unfold firstDifferenceFrom at h
          split at h
          next heq =>
            cases j with
            | zero => simp [heq]
            | succ j => simpa using ih ys (start + 1) h j (by simpa using hja) (by simpa using hjb)
          next => cases h

    theorem commentVerdict_blame (original formatted : List String)
        (byCommand formattedByCommand : List (List String)) (h : original ≠ formatted) :
        (commentVerdict original formatted byCommand formattedByCommand = some .file ∧
            ∀ j, j < byCommand.length → j < formattedByCommand.length →
              byCommand[j]? = formattedByCommand[j]?) ∨
          ∃ index, index < byCommand.length ∧
            (commentVerdict original formatted byCommand formattedByCommand =
                some (.commands [index]) ∧
              byCommand[index]? ≠ formattedByCommand[index]? ∧
              ∀ j, j < index → byCommand[j]? = formattedByCommand[j]?) := by
      unfold commentVerdict
      simp only [h, ↓reduceIte]
      cases hfound : firstDifferenceFrom 0 byCommand formattedByCommand with
      | none =>
        exact Or.inl ⟨rfl, firstDifferenceFrom_none byCommand formattedByCommand 0 hfound⟩
      | some index =>
        have hspec := firstDifferenceFrom_some byCommand formattedByCommand 0 index hfound
        simp only [Nat.sub_zero] at hspec
        exact Or.inr ⟨index, hspec.2.2.1, rfl, hspec.2.1, hspec.2.2.2.2⟩

    theorem stabilityVerdict_isSome (starts : List Nat) (difference : Option Nat) :
        (stabilityVerdict starts difference).isSome = difference.isSome := by
      cases difference <;> rfl

    theorem stabilityVerdict_within (starts : List Nat) (difference : Option Nat)
        (h : starts ≠ []) :
        (stabilityVerdict starts difference).all (Blame.within starts.length) = true := by
      cases difference with
      | none => rfl
      | some offset => simp [stabilityVerdict, Blame.within, commandAt_lt starts offset h]

    theorem parseBlame_file_iff (starts : Option (List Nat)) (offset : Option Nat) :
        parseBlame starts offset = .file ↔ starts = none ∨ offset = none := by
      cases starts <;> cases offset <;> simp [parseBlame]

    theorem parseBlame_within (starts : List Nat) (offset : Option Nat) (h : starts ≠ []) :
        (parseBlame (some starts) offset).within starts.length = true := by
      cases offset with
      | none => rfl
      | some offset => simp [parseBlame, Blame.within, commandAt_lt starts offset h]

    theorem rangesFrom_bounds (length : Nat) (ranges : List (Nat × Nat)) :
        ∀ previous, rangesFrom length previous ranges = true →
          ∀ range ∈ ranges, previous ≤ range.1 ∧ range.1 ≤ range.2 ∧ range.2 ≤ length := by
      induction ranges with
      | nil => intro previous _ range h; simp at h
      | cons first rest ih =>
        intro previous h range hmem
        simp only [rangesFrom, Bool.and_eq_true, decide_eq_true_eq] at h
        rcases List.mem_cons.mp hmem with hmem | hmem
        · subst hmem
          exact ⟨h.1.1.1, h.1.1.2, h.1.2⟩
        · have := ih first.2 h.2 range hmem
          omega

    theorem rangesFrom_sorted (length : Nat) (ranges : List (Nat × Nat)) :
        ∀ previous, rangesFrom length previous ranges = true →
          ranges.Pairwise fun earlier later => earlier.2 ≤ later.1 := by
      induction ranges with
      | nil => intro previous _; exact List.Pairwise.nil
      | cons first rest ih =>
        intro previous h
        simp only [rangesFrom, Bool.and_eq_true, decide_eq_true_eq] at h
        exact List.Pairwise.cons
          (fun later hmem => (rangesFrom_bounds length rest first.2 h.2 later hmem).1)
          (ih first.2 h.2)

    /-- Accepted token ranges lie inside the source, in order and without overlap. -/
    theorem validRanges_sound (length : Nat) (ranges : List (Nat × Nat))
        (h : validRanges length ranges = true) :
        (∀ range ∈ ranges, range.1 ≤ range.2 ∧ range.2 ≤ length) ∧
          ranges.Pairwise fun earlier later => earlier.2 ≤ later.1 :=
      ⟨fun range hmem => (rangesFrom_bounds length ranges 0 h range hmem).2,
        rangesFrom_sorted length ranges 0 h⟩

    theorem mem_differingFrom (a b : List String) :
        ∀ index i, i ∈ differingFrom index [] a b ↔
          index ≤ i ∧ i - index < a.length ∧ i - index < b.length ∧ a[i - index]? ≠ b[i - index]? := by
      induction a generalizing b with
      | nil => intro index i; simp [differingFrom]
      | cons x xs ih =>
        intro index i
        cases b with
        | nil => simp [differingFrom]
        | cons y ys =>
          unfold differingFrom
          rw [differingFrom_append, List.mem_append, ih ys (index + 1) i]
          by_cases hi : i = index
          . subst hi
            have hself : ¬ i + 1 ≤ i := by omega
            by_cases hxy : x = y <;> simp [hxy, hself]
          . by_cases hlt : i < index
            . have h1 : ¬ index ≤ i := by omega
              have h2 : ¬ index + 1 ≤ i := by omega
              by_cases hxy : x = y <;> simp [hxy, h1, h2, hi]
            . have hs : i - index = (i - (index + 1)) + 1 := by omega
              have h1 : index ≤ i := by omega
              have h2 : index + 1 ≤ i := by omega
              rw [hs]
              by_cases hxy : x = y <;> simp [hxy, h1, h2, hi]

    /-- The blamed commands are those whose trees differ. -/
    theorem mem_differing (a b : List String) (i : Nat) :
        i ∈ differing a b ↔ i < a.length ∧ i < b.length ∧ a[i]? ≠ b[i]? := by
      simpa [differing] using mem_differingFrom a b 0 i

    theorem blame_same_count (header header' : String) (a b : List String)
        (hlen : a.length = b.length) (h : a ≠ b) :
        blame (header :: a) (header' :: b) = .commands (differing a b) := by
      simp only [blame, commandTrees, List.drop_succ_cons, List.drop_zero]
      split
      next hd => exact absurd (differingFrom_nil a b 0 hlen hd) h
      next hd => rw [hd]; simp only [hlen, ite_true]

    theorem differingFrom_common (common a b : List String) :
        ∀ index, differingFrom index [] (common ++ a) (common ++ b) =
          differingFrom (index + common.length) [] a b := by
      induction common with
      | nil => intro index; simp
      | cons x xs ih =>
        intro index
        simp only [List.cons_append, differingFrom, ite_true, List.length_cons]
        rw [ih]
        congr 1
        omega

    /-- When commands were lost or added, only the first difference is reliable. -/
    theorem blame_first (header header' x y : String) (common a b : List String) (hxy : x ≠ y)
        (hlen : a.length ≠ b.length) :
        blame (header :: (common ++ x :: a)) (header' :: (common ++ y :: b)) =
          .commands [common.length] := by
      have hne : (common ++ x :: a).length ≠ (common ++ y :: b).length := by
        simp only [List.length_append, List.length_cons]
        omega
      simp only [blame, commandTrees, List.drop_succ_cons, List.drop_zero, differing,
        differingFrom_common]
      unfold differingFrom
      rw [differingFrom_append]
      simp [hxy, hlen]

    /-- When one side only ends earlier, the last common command is blamed. -/
    theorem blame_shorter (header header' : String) (common rest : List String)
        (hcommon : common ≠ []) (hrest : rest ≠ []) :
        blame (header :: common) (header' :: (common ++ rest)) = .commands [common.length - 1] ∧
          blame (header :: (common ++ rest)) (header' :: common) = .commands [common.length - 1] := by
      have h1 := differingFrom_common common [] rest 0
      have h2 := differingFrom_common common rest [] 0
      simp only [List.append_nil] at h1 h2
      have hl : rest.length ≠ 0 := fun h => hrest (List.length_eq_zero_iff.mp h)
      constructor <;>
        simp [blame, commandTrees, differing, h1, h2, differingFrom, hcommon, hrest, hl]

    /-- Escalations are recorded in the order in which they happen. -/
    theorem escalateOne_prefix (keep next : Keep) (index : Nat)
        (h : escalateOne keep index = some next) :
        keep.lines <+: next.lines ∧ keep.verbatim <+: next.verbatim := by
      unfold escalateOne at h
      split at h <;> cases h <;> simp

    theorem rangesFrom_complete (length : Nat) (ranges : List (Nat × Nat)) :
        ∀ previous, (∀ range ∈ ranges, previous ≤ range.1 ∧ range.1 ≤ range.2 ∧ range.2 ≤ length) →
          ranges.Pairwise (fun a b => a.2 ≤ b.1) → rangesFrom length previous ranges = true := by
      induction ranges with
      | nil => intro _ _ _; rfl
      | cons range rest ih =>
        intro previous hall hsorted
        have hrange := hall range (List.mem_cons_self ..)
        rw [List.pairwise_cons] at hsorted
        have := ih range.2 (fun next hnext =>
          have hbounds := hall next (List.mem_cons_of_mem _ hnext)
          ⟨hsorted.1 next hnext, hbounds.2⟩) hsorted.2
        simp [rangesFrom, hrange, this]

    /-- Ranges in order, without overlap and inside the source are accepted. -/
    theorem validRanges_complete (length : Nat) (ranges : List (Nat × Nat))
        (hall : ∀ range ∈ ranges, range.1 ≤ range.2 ∧ range.2 ≤ length)
        (hsorted : ranges.Pairwise fun a b => a.2 ≤ b.1) : validRanges length ranges = true :=
      rangesFrom_complete length ranges 0 (fun range h => ⟨Nat.zero_le _, hall range h⟩) hsorted
    "#
}

/// The commands that keep their line breaks (`lines`) or their source text (`verbatim`).
#[derive(Default)]
pub(crate) struct Keep {
    pub(crate) lines: Vec<usize>,
    pub(crate) verbatim: Vec<usize>,
}

pub(crate) enum Blame {
    Commands(Vec<usize>),
    File,
}

fn nats(values: &[usize]) -> Vec<leanfran::Nat> {
    values.iter().copied().map(crate::nat).collect()
}

fn indices(values: Vec<leanfran::Nat>) -> Vec<usize> {
    values.into_iter().map(crate::index).collect()
}

fn blamed(blame: model::Blame) -> Blame {
    match blame {
        model::Blame::Commands { indices: found } => Blame::Commands(indices(found)),
        model::Blame::File => Blame::File,
    }
}

pub(crate) fn escalate(keep: &Keep, commands: &[usize]) -> Option<Keep> {
    let keep = model::Keep {
        lines: nats(&keep.lines),
        verbatim: nats(&keep.verbatim),
    };
    model::escalate(keep, nats(commands)).map(|keep| Keep {
        lines: indices(keep.lines),
        verbatim: indices(keep.verbatim),
    })
}

pub(crate) fn line_kept(applied: &[usize], verbatim: &[usize]) -> Vec<usize> {
    indices(model::line_kept(nats(applied), nats(verbatim)))
}

pub(crate) fn syntax_verdict(
    original: &[String],
    other: &[String],
    tokens: usize,
    other_tokens: usize,
) -> Option<Blame> {
    model::syntax_verdict(
        original.to_vec(),
        other.to_vec(),
        crate::nat(tokens),
        crate::nat(other_tokens),
    )
    .map(blamed)
}

pub(crate) fn comment_verdict(
    original: Vec<String>,
    formatted: Vec<String>,
    by_command: Vec<Vec<String>>,
    formatted_by_command: Vec<Vec<String>>,
) -> Option<Blame> {
    model::comment_verdict(original, formatted, by_command, formatted_by_command).map(blamed)
}

pub(crate) fn stability_verdict(starts: &[usize], difference: Option<usize>) -> Option<Blame> {
    model::stability_verdict(nats(starts), difference.map(crate::nat)).map(blamed)
}

pub(crate) fn parse_blame(starts: Option<&[usize]>, offset: Option<usize>) -> Blame {
    blamed(model::parse_blame(starts.map(nats), offset.map(crate::nat)))
}

#[cfg(test)]
pub(crate) fn valid_ranges(length: usize, ranges: &[[usize; 2]]) -> bool {
    let ranges = ranges
        .iter()
        .map(|[start, stop]| (crate::nat(*start), crate::nat(*stop)))
        .collect();
    model::valid_ranges(crate::nat(length), ranges)
}

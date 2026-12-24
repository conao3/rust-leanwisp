leanfran::lean! {
    pub mod model;
    r#"
    structure File where
      index : Nat
      size : Nat
      deriving DecidableEq, Repr

    def importCost : Nat := 32000

    def size (group : List File) : Nat := group.foldl (fun sum file => sum + file.size) 0

    def weight (group : List File) : Nat := importCost + size group

    def addToLeast (loads : List Nat) (weight : Nat) : List Nat :=
      match loads.min? with
      | some least => loads.replace least (least + weight)
      | none => loads

    def makespan (jobs : Nat) (groups : List (List File)) : Nat :=
      let weights := (groups.map weight).mergeSort fun a b => b ≤ a
      (weights.foldl addToLeast (List.replicate jobs 0)).foldl max 0

    structure Halves where
      left : List File
      leftSize : Nat
      right : List File
      rightSize : Nat

    def place (halves : Halves) (file : File) : Halves :=
      if halves.leftSize ≤ halves.rightSize then
        { halves with left := file :: halves.left, leftSize := halves.leftSize + file.size }
      else { halves with right := file :: halves.right, rightSize := halves.rightSize + file.size }

    def halve (group : List File) : List File × List File :=
      let halves := (group.mergeSort fun a b => b.size ≤ a.size).foldl place ⟨[], 0, [], 0⟩
      (halves.left.reverse, halves.right.reverse)

    def heaviestFrom (index : Nat) (best : Option (Nat × Nat)) : List (List File) → Option Nat
      | [] => best.map (·.1)
      | group :: rest =>
        match group with
        | _ :: _ :: _ =>
          match best with
          | some (found, heaviest) =>
            if heaviest ≤ weight group then heaviestFrom (index + 1) (some (index, weight group)) rest
            else heaviestFrom (index + 1) (some (found, heaviest)) rest
          | none => heaviestFrom (index + 1) (some (index, weight group)) rest
        | _ => heaviestFrom (index + 1) best rest

    def heaviest (groups : List (List File)) : Option Nat := heaviestFrom 0 none groups

    def swapRemove (groups : List (List File)) (index : Nat) : List (List File) :=
      match groups.getLast? with
      | some last =>
        if index + 1 = groups.length then groups.dropLast else groups.dropLast.set index last
      | none => groups

    def split (groups : List (List File)) (index : Nat) : List (List File) :=
      match groups[index]? with
      | some group => swapRemove groups index ++ [(halve group).1, (halve group).2]
      | none => groups

    def refine (jobs : Nat) : Nat → List (List File) → List (List File)
      | 0, groups => groups
      | fuel + 1, groups =>
        match heaviest groups with
        | some index =>
          if makespan jobs (split groups index) > makespan jobs groups then groups
          else refine jobs fuel (split groups index)
        | none => groups

    def fileCount (groups : List (List File)) : Nat := groups.foldl (fun count group => count + group.length) 0

    def order (groups : List (List File)) : List (List File) :=
      ((groups.map fun group => (weight group, group)).mergeSort fun a b => b.1 ≤ a.1).map (·.2)

    def schedule (jobs : Nat) (groups : List (List File)) : List (List Nat) :=
      (order (refine jobs (fileCount groups) groups)).map fun group => group.map (·.index)

    theorem refine_makespan (jobs : Nat) :
        ∀ fuel groups, makespan jobs (refine jobs fuel groups) ≤ makespan jobs groups := by
      intro fuel
      induction fuel with
      | zero => intro groups; exact Nat.le_refl _
      | succ fuel ih =>
        intro groups
        unfold refine
        split
        next index _ =>
          split
          · exact Nat.le_refl _
          · exact Nat.le_trans (ih (split groups index)) (by omega)
        next => exact Nat.le_refl _

    theorem place_perm (halves : Halves) (file : File) :
        ((place halves file).left ++ (place halves file).right).Perm
          (file :: (halves.left ++ halves.right)) := by
      unfold place
      split
      · exact List.Perm.refl _
      · simp only
        exact List.perm_middle

    theorem foldl_place_perm (files : List File) :
        ∀ halves, ((files.foldl place halves).left ++ (files.foldl place halves).right).Perm
          (files.reverse ++ (halves.left ++ halves.right)) := by
      induction files with
      | nil => intro halves; simp
      | cons file rest ih =>
        intro halves
        simp only [List.foldl_cons, List.reverse_cons, List.append_assoc, List.singleton_append]
        exact (ih (place halves file)).trans
          ((place_perm halves file).append_left rest.reverse)

    theorem halve_perm (group : List File) : ((halve group).1 ++ (halve group).2).Perm group := by
      unfold halve
      simp only
      have h := foldl_place_perm (group.mergeSort fun a b => decide (b.size ≤ a.size)) ⟨[], 0, [], 0⟩
      simp only [List.append_nil] at h
      refine ((List.reverse_perm _).append (List.reverse_perm _)).trans ?_
      exact h.trans ((List.reverse_perm _).trans (List.mergeSort_perm _ _))

    theorem set_flatten_perm (groups : List (List File)) (last : List File) :
        ∀ index, (h : index < groups.length) →
          ((groups.set index last).flatten ++ groups[index]).Perm (groups.flatten ++ last) := by
      induction groups with
      | nil => intro index h; simp at h
      | cons group rest ih =>
        intro index h
        cases index with
        | zero =>
          simp only [List.set_cons_zero, List.flatten_cons, List.getElem_cons_zero, List.append_assoc]
          have h1 : (last ++ (rest.flatten ++ group)).Perm ((rest.flatten ++ group) ++ last) :=
            List.perm_append_comm
          have h2 : ((rest.flatten ++ group) ++ last).Perm ((group ++ rest.flatten) ++ last) :=
            List.perm_append_comm.append_right last
          simpa [List.append_assoc] using h1.trans h2
        | succ index =>
          simp only [List.set_cons_succ, List.flatten_cons, List.getElem_cons_succ, List.append_assoc]
          exact (ih index (by simpa using h)).append_left group

    theorem swapRemove_perm (groups : List (List File)) (index : Nat) (group : List File)
        (h : groups[index]? = some group) :
        ((swapRemove groups index).flatten ++ group).Perm groups.flatten := by
      unfold swapRemove
      split
      next last hlast =>
        have hne : groups ≠ [] := by
          intro hnil
          simp [hnil] at hlast
        have hsplit : groups.dropLast ++ [last] = groups := by
          have hget : groups.getLast hne = last := by
            rw [List.getLast?_eq_some_getLast hne] at hlast
            exact Option.some.inj hlast
          rw [← hget]
          exact List.dropLast_concat_getLast hne
        have hlen : groups.length = groups.dropLast.length + 1 := by
          conv => lhs; rw [← hsplit]
          simp
        have hindex : index < groups.length := (List.getElem?_eq_some_iff.mp h).1
        split
        next heq =>
          have hgroup : group = last := by
            have : (groups.dropLast ++ [last])[index]? = some group := by rw [hsplit]; exact h
            rw [List.getElem?_append_right (by omega)] at this
            have hz : index - groups.dropLast.length = 0 := by omega
            rw [hz] at this
            simpa using this.symm
          subst hgroup
          conv => rhs; rw [← hsplit]
          simp
        next hne =>
          have hlt : index < groups.dropLast.length := by omega
          have hgroup : groups.dropLast[index] = group := by
            have : (groups.dropLast ++ [last])[index]? = some group := by rw [hsplit]; exact h
            rw [List.getElem?_append_left hlt] at this
            exact (List.getElem?_eq_some_iff.mp this).2
          rw [← hgroup]
          conv => rhs; rw [← hsplit]
          simpa using set_flatten_perm groups.dropLast last index hlt
      next hnone =>
        have : groups = [] := by simpa using hnone
        subst this
        simp at h

    theorem split_perm (groups : List (List File)) (index : Nat) :
        (split groups index).flatten.Perm groups.flatten := by
      unfold split
      split
      next group h =>
        simp only [List.flatten_append, List.flatten_cons, List.flatten_nil, List.append_nil]
        exact ((halve_perm group).append_left _).trans (swapRemove_perm groups index group h)
      next => exact List.Perm.refl _

    theorem refine_perm (jobs : Nat) :
        ∀ fuel groups, (refine jobs fuel groups).flatten.Perm groups.flatten := by
      intro fuel
      induction fuel with
      | zero => intro groups; exact List.Perm.refl _
      | succ fuel ih =>
        intro groups
        unfold refine
        split
        next index _ =>
          split
          · exact List.Perm.refl _
          · exact (ih (split groups index)).trans (split_perm groups index)
        next => exact List.Perm.refl _

    theorem order_perm (groups : List (List File)) : (order groups).Perm groups := by
      unfold order
      have h := (List.mergeSort_perm (groups.map fun group => (weight group, group))
        fun a b => decide (b.1 ≤ a.1)).map (·.2)
      simpa [List.map_map, Function.comp_def] using h

    /-- Every file is assigned to exactly one group. -/
    theorem schedule_perm (jobs : Nat) (groups : List (List File)) :
        (schedule jobs groups).flatten.Perm (groups.flatten.map (·.index)) := by
      unfold schedule
      rw [← List.map_flatten]
      exact (((order_perm _).flatten).trans (refine_perm jobs _ groups)).map _

    theorem swapRemove_subset (groups : List (List File)) (index : Nat) :
        ∀ group ∈ swapRemove groups index, group ∈ groups := by
      intro group h
      unfold swapRemove at h
      split at h
      next last hlast =>
        have hlast : last ∈ groups := List.mem_of_getLast? hlast
        split at h
        · exact List.dropLast_subset groups h
        · rcases List.mem_or_eq_of_mem_set h with h | h
          · exact List.dropLast_subset groups h
          · exact h ▸ hlast
      next => exact h

    theorem split_within (groups : List (List File)) (index : Nat) :
        ∀ group ∈ split groups index, ∃ origin ∈ groups, ∀ file ∈ group, file ∈ origin := by
      intro group h
      unfold split at h
      split at h
      next origin horigin =>
        have hmem : origin ∈ groups := List.mem_of_getElem? horigin
        have hsub : ∀ file, file ∈ (halve origin).1 ++ (halve origin).2 → file ∈ origin :=
          fun file hfile => (halve_perm origin).subset hfile
        simp only [List.mem_append, List.mem_cons, List.not_mem_nil, or_false] at h
        rcases h with h | h | h
        · exact ⟨group, swapRemove_subset groups index group h, fun _ hfile => hfile⟩
        · exact ⟨origin, hmem, fun file hfile => hsub file (by simp [← h, hfile])⟩
        · exact ⟨origin, hmem, fun file hfile => hsub file (by simp [← h, hfile])⟩
      next => exact ⟨group, h, fun _ hfile => hfile⟩

    theorem refine_within (jobs : Nat) :
        ∀ fuel groups, ∀ group ∈ refine jobs fuel groups,
          ∃ origin ∈ groups, ∀ file ∈ group, file ∈ origin := by
      intro fuel
      induction fuel with
      | zero => intro groups group h; exact ⟨group, h, fun _ hfile => hfile⟩
      | succ fuel ih =>
        intro groups group h
        unfold refine at h
        split at h
        next index _ =>
          split at h
          · exact ⟨group, h, fun _ hfile => hfile⟩
          · have ⟨middle, hmiddle, hfiles⟩ := ih (split groups index) group h
            have ⟨origin, horigin, hsub⟩ := split_within groups index middle hmiddle
            exact ⟨origin, horigin, fun file hfile => hsub file (hfiles file hfile)⟩
        next => exact ⟨group, h, fun _ hfile => hfile⟩

    /-- The files of a scheduled group come from one input group, so they share their imports. -/
    theorem schedule_within (jobs : Nat) (groups : List (List File)) :
        ∀ indices ∈ schedule jobs groups,
          ∃ origin ∈ groups, ∀ index ∈ indices, ∃ file ∈ origin, file.index = index := by
      intro indices h
      unfold schedule at h
      simp only [List.mem_map] at h
      have ⟨group, hgroup, hindices⟩ := h
      have hgroup : group ∈ refine jobs (fileCount groups) groups := (order_perm _).subset hgroup
      have ⟨origin, horigin, hsub⟩ := refine_within jobs _ groups group hgroup
      refine ⟨origin, horigin, ?_⟩
      intro index hindex
      rw [← hindices] at hindex
      have ⟨file, hfile, heq⟩ := List.mem_map.mp hindex
      exact ⟨file, hsub file hfile, heq⟩

    theorem addToLeast_sum (loads : List Nat) (weight : Nat) (h : loads ≠ []) :
        (addToLeast loads weight).sum = loads.sum + weight := by
      unfold addToLeast
      split
      next least hleast =>
        have hmem := List.min?_mem hleast
        clear hleast h
        induction loads with
        | nil => simp at hmem
        | cons load rest ih =>
          rw [List.replace_cons]
          split
          . rename_i heq
            simp only [beq_iff_eq] at heq
            simp only [List.sum_cons]
            omega
          . rename_i hne
            have : least ∈ rest := by
              rcases List.mem_cons.mp hmem with h | h
              . simp [h] at hne
              . exact h
            simp only [List.sum_cons, ih this]
            omega
      next hnone => exact absurd (List.min?_eq_none_iff.mp hnone) h

    theorem addToLeast_length (loads : List Nat) (weight : Nat) :
        (addToLeast loads weight).length = loads.length := by
      unfold addToLeast
      split <;> simp

    theorem foldl_size (group : List File) :
        ∀ sum, group.foldl (fun sum file => sum + file.size) sum = sum + size group := by
      unfold size
      induction group with
      | nil => simp
      | cons file rest ih =>
        intro sum
        simp only [List.foldl_cons]
        rw [ih, ih (0 + file.size)]
        omega

    theorem size_cons (file : File) (group : List File) :
        size (file :: group) = file.size + size group := by
      rw [size, List.foldl_cons, foldl_size]
      omega

    theorem size_append (a b : List File) : size (a ++ b) = size a + size b := by
      rw [size, List.foldl_append, foldl_size, foldl_size]
      omega

    theorem size_reverse (group : List File) : size group.reverse = size group := by
      induction group with
      | nil => rfl
      | cons file rest ih =>
        rw [List.reverse_cons, size_append, ih, size_cons, size_cons]
        rw [show size [] = 0 from rfl]
        omega

    def balanced (halves : Halves) (bound : Nat) : Prop :=
      halves.leftSize = size halves.left ∧ halves.rightSize = size halves.right ∧
        halves.leftSize ≤ halves.rightSize + bound ∧ halves.rightSize ≤ halves.leftSize + bound

    theorem place_balanced (halves : Halves) (file : File) (bound : Nat) (hfile : file.size ≤ bound)
        (h : balanced halves bound) : balanced (place halves file) bound := by
      obtain ⟨hl, hr, hlr, hrl⟩ := h
      unfold place balanced
      split
      . refine ⟨?_, hr, ?_, ?_⟩ <;> simp only [size_cons] <;> omega
      . refine ⟨hl, ?_, ?_, ?_⟩ <;> simp only [size_cons] <;> omega

    /-- The sizes of the halves differ by at most the largest file. -/
    theorem halve_balanced (group : List File) (bound : Nat) (h : ∀ file ∈ group, file.size ≤ bound) :
        size (halve group).1 ≤ size (halve group).2 + bound ∧
          size (halve group).2 ≤ size (halve group).1 + bound := by
      have hfold : ∀ (files : List File) (halves : Halves), (∀ file ∈ files, file.size ≤ bound) →
          balanced halves bound → balanced (files.foldl place halves) bound := by
        intro files
        induction files with
        | nil => intro halves _ h; exact h
        | cons file rest ih =>
          intro halves hall h
          exact ih _ (fun f hf => hall f (List.mem_cons_of_mem _ hf))
            (place_balanced _ _ _ (hall file (List.mem_cons_self ..)) h)
      have hsorted : ∀ file ∈ group.mergeSort (fun a b => decide (b.size ≤ a.size)), file.size ≤ bound :=
        fun file hfile => h file ((List.mergeSort_perm _ _).mem_iff.mp hfile)
      have := hfold _ ⟨[], 0, [], 0⟩ hsorted
        ⟨rfl, rfl, Nat.zero_le _, Nat.zero_le _⟩
      obtain ⟨hl, hr, hlr, hrl⟩ := this
      unfold halve
      simp only [size_reverse]
      omega

    theorem split_length (groups : List (List File)) (index : Nat) (h : index < groups.length) :
        (split groups index).length = groups.length + 1 := by
      unfold split
      rw [List.getElem?_eq_getElem h]
      simp only [List.length_append, List.length_cons, List.length_nil]
      unfold swapRemove
      split
      . split <;> simp <;> omega
      next hnone =>
        rw [List.getLast?_eq_none_iff] at hnone
        subst hnone
        simp at h

    /-- The groups that take longest start first. -/
    theorem order_sorted (groups : List (List File)) :
        (order groups).Pairwise fun a b => weight b ≤ weight a := by
      unfold order
      have hsorted := List.pairwise_mergeSort (le := fun (a b : Nat × List File) => decide (b.1 ≤ a.1))
        (fun a b c hab hbc => by simp only [decide_eq_true_eq] at *; omega)
        (fun a b => by simp only [Bool.or_eq_true, decide_eq_true_eq]; omega)
        (groups.map fun group => (weight group, group))
      rw [List.pairwise_map]
      refine hsorted.imp_of_mem ?_
      intro a b ha hb h
      have hfst : ∀ p ∈ (groups.map fun group => (weight group, group)).mergeSort
          (fun a b => decide (b.1 ≤ a.1)), p.1 = weight p.2 := by
        intro p hp
        have := (List.mergeSort_perm _ _).mem_iff.mp hp
        obtain ⟨group, _, rfl⟩ := List.mem_map.mp this
        rfl
      simp only [decide_eq_true_eq] at h
      rw [← hfst a ha, ← hfst b hb]
      exact h

    theorem heaviestFrom_none (groups : List (List File)) :
        ∀ index best, heaviestFrom index best groups = none ↔
          best = none ∧ ∀ group ∈ groups, group.length < 2 := by
      induction groups with
      | nil => intro index best; cases best <;> simp [heaviestFrom]
      | cons group rest ih =>
        intro index best
        unfold heaviestFrom
        split
        . split
          . split <;> simp [ih]
          . rw [ih]
            simp only [reduceCtorEq, false_and, true_and, false_iff]
            intro h
            have := h _ (List.mem_cons_self ..)
            simp only [List.length_cons] at this
            omega
        . rename_i hshort
          rw [ih]
          have : group.length < 2 := by
            match group, hshort with
            | [], _ => simp
            | [_], _ => simp
            | a :: b :: c, h => exact absurd rfl (h a b c)
          simp [this]

    /-- Every group that can be split is considered. -/
    theorem heaviest_none_iff (groups : List (List File)) :
        heaviest groups = none ↔ ∀ group ∈ groups, group.length < 2 := by
      simp [heaviest, heaviestFrom_none]

    theorem heaviestFrom_long (index : Nat) (best : Option (Nat × Nat)) (group : List File)
        (rest : List (List File)) (h : 2 ≤ group.length) :
        heaviestFrom index best (group :: rest) =
          match best with
          | some (found, heaviest) =>
            if heaviest ≤ weight group then heaviestFrom (index + 1) (some (index, weight group)) rest
            else heaviestFrom (index + 1) (some (found, heaviest)) rest
          | none => heaviestFrom (index + 1) (some (index, weight group)) rest := by
      match group, h with
      | _ :: _ :: _, _ => rfl

    theorem heaviestFrom_some (groups : List (List File)) :
        ∀ index best found, heaviestFrom index best groups = some found →
          (∃ load, best = some (found, load) ∧
              ∀ group ∈ groups, 2 ≤ group.length → weight group ≤ load) ∨
            ∃ group, index ≤ found ∧ groups[found - index]? = some group ∧ 2 ≤ group.length ∧
              (∀ other ∈ groups, 2 ≤ other.length → weight other ≤ weight group) ∧
              ∀ at' load, best = some (at', load) → load ≤ weight group := by
      induction groups with
      | nil =>
        intro index best found h
        cases best with
        | none => simp [heaviestFrom] at h
        | some pair =>
          simp only [heaviestFrom, Option.map_some, Option.some.injEq] at h
          exact Or.inl ⟨pair.2, by rw [← h], by simp⟩
      | cons group rest ih =>
        intro index best found h
        have next : ∀ {other : List File → Prop}, (∃ g, index + 1 ≤ found ∧ rest[found - (index + 1)]? = some g ∧ other g) →
            ∃ g, index ≤ found ∧ (group :: rest)[found - index]? = some g ∧ other g := by
          rintro other ⟨g, hle, hget, hg⟩
          refine ⟨g, by omega, ?_, hg⟩
          rw [show found - index = (found - (index + 1)) + 1 by omega, List.getElem?_cons_succ]
          exact hget
        by_cases hlong : 2 ≤ group.length
        . rw [heaviestFrom_long index best group rest hlong] at h
          have take : heaviestFrom (index + 1) (some (index, weight group)) rest = some found →
              (∀ at' load, best = some (at', load) → load ≤ weight group) →
              ∃ g, index ≤ found ∧ (group :: rest)[found - index]? = some g ∧ 2 ≤ g.length ∧
                (∀ other ∈ group :: rest, 2 ≤ other.length → weight other ≤ weight g) ∧
                ∀ at' load, best = some (at', load) → load ≤ weight g := by
            intro h hbest
            rcases ih _ _ _ h with ⟨load, heq, hall⟩ | hex
            . cases heq
              refine ⟨group, Nat.le_refl _, by simp, hlong, ?_, hbest⟩
              intro other hother hlen
              rcases List.mem_cons.mp hother with rfl | hother
              . exact Nat.le_refl _
              . exact hall other hother hlen
            . refine next ?_
              obtain ⟨g, hle, hget, hlen, hall, hload⟩ := hex
              have hg := hload _ _ rfl
              refine ⟨g, hle, hget, hlen, ?_, fun a l hl => Nat.le_trans (hbest a l hl) hg⟩
              intro other hother hlen
              rcases List.mem_cons.mp hother with rfl | hother
              . exact hg
              . exact hall other hother hlen
          split at h
          next at' heaviest =>
            split at h
            next hle => exact Or.inr (take h fun a l hl => by cases hl; exact hle)
            next hgt =>
              rcases ih _ _ _ h with ⟨load, heq, hall⟩ | hex
              . cases heq
                refine Or.inl ⟨_, rfl, ?_⟩
                intro other hother hlen
                rcases List.mem_cons.mp hother with rfl | hother
                . omega
                . exact hall other hother hlen
              . refine Or.inr (next ?_)
                obtain ⟨g, hle, hget, hlen, hall, hload⟩ := hex
                have hg := hload _ _ rfl
                refine ⟨g, hle, hget, hlen, ?_, hload⟩
                intro other hother hlen
                rcases List.mem_cons.mp hother with rfl | hother
                . omega
                . exact hall other hother hlen
          next => exact Or.inr (take h fun a l hl => by cases hl)
        . have hstep : heaviestFrom index best (group :: rest) = heaviestFrom (index + 1) best rest := by
            match group, hlong with
            | [], _ => rfl
            | [_], _ => rfl
            | _ :: _ :: _, h => simp at h
          rw [hstep] at h
          rcases ih _ _ _ h with ⟨load, heq, hall⟩ | hex
          . refine Or.inl ⟨load, heq, ?_⟩
            intro other hother hlen
            rcases List.mem_cons.mp hother with rfl | hother
            . exact absurd hlen hlong
            . exact hall other hother hlen
          . refine Or.inr (next ?_)
            obtain ⟨g, hle, hget, hlen, hall, hload⟩ := hex
            refine ⟨g, hle, hget, hlen, ?_, hload⟩
            intro other hother hlen
            rcases List.mem_cons.mp hother with rfl | hother
            . exact absurd hlen hlong
            . exact hall other hother hlen

    /-- The group that is split has several files and the largest weight among such groups. -/
    theorem heaviest_max (groups : List (List File)) (index : Nat)
        (h : heaviest groups = some index) :
        ∃ group, groups[index]? = some group ∧ 2 ≤ group.length ∧
          ∀ other ∈ groups, 2 ≤ other.length → weight other ≤ weight group := by
      rcases heaviestFrom_some groups 0 none index h with ⟨_, h, _⟩ | ⟨group, _, hget, hlen, hall, _⟩
      . cases h
      . exact ⟨group, by simpa using hget, hlen, hall⟩

    /-- Groups that are already in order keep it, also among equal weights. -/
    theorem order_of_sorted (groups : List (List File))
        (h : groups.Pairwise fun a b => weight b ≤ weight a) : order groups = groups := by
      unfold order
      rw [List.mergeSort_of_pairwise]
      . simp [List.map_map, Function.comp_def]
      . rw [List.pairwise_map]
        exact h.imp fun h => by simpa using h

    theorem refine_done (jobs fuel : Nat) (groups : List (List File))
        (h : ∀ group ∈ groups, group.length < 2) : refine jobs fuel groups = groups := by
      cases fuel with
      | zero => rfl
      | succ fuel => simp only [refine, (heaviest_none_iff groups).mpr h]

    /-- A split that does not lengthen the run is taken. -/
    theorem refine_split (jobs fuel index : Nat) (groups : List (List File))
        (hindex : heaviest groups = some index)
        (h : makespan jobs (split groups index) ≤ makespan jobs groups) :
        refine jobs (fuel + 1) groups = refine jobs fuel (split groups index) := by
      simp only [refine, hindex]
      rw [ite_eq_right (Nat.not_lt.mpr h)]

    theorem place_tie (halves : Halves) (file : File) (h : halves.leftSize = halves.rightSize) :
        (place halves file).left = file :: halves.left := by
      simp [place, h]

    theorem foldl_place_sublist (files : List File) :
        ∀ halves, ∃ left right, left.Sublist files ∧ right.Sublist files ∧
          (files.foldl place halves).left.reverse = halves.left.reverse ++ left ∧
          (files.foldl place halves).right.reverse = halves.right.reverse ++ right := by
      induction files with
      | nil => intro halves; exact ⟨[], [], by simp⟩
      | cons file rest ih =>
        intro halves
        obtain ⟨left, right, hl, hr, hleft, hright⟩ := ih (place halves file)
        simp only [List.foldl_cons, hleft, hright]
        unfold place
        split
        . exact ⟨file :: left, right, hl.cons_cons file, hr.cons file, by simp⟩
        . exact ⟨left, file :: right, hl.cons file, hr.cons_cons file, by simp⟩

    /-- The halves of a group in decreasing size keep its order, also among equal sizes. -/
    theorem halve_sublist (group : List File) (h : group.Pairwise fun a b => b.size ≤ a.size) :
        (halve group).1.Sublist group ∧ (halve group).2.Sublist group := by
      have hsorted : (group.mergeSort fun a b => decide (b.size ≤ a.size)) = group :=
        List.mergeSort_of_pairwise (h.imp fun h => by simpa using h)
      obtain ⟨left, right, hl, hr, hleft, hright⟩ := foldl_place_sublist group ⟨[], 0, [], 0⟩
      simp only [halve, hsorted, hleft, hright, List.reverse_nil, List.nil_append]
      exact ⟨hl, hr⟩

    theorem halve_single (file : File) : halve [file] = ([file], []) := by
      simp [halve, place]

    /-- The halves are added after the other groups. -/
    theorem split_halves (groups : List (List File)) (index : Nat) (group : List File)
        (h : groups[index]? = some group) :
        [(halve group).1, (halve group).2] <:+ split groups index := by
      simp only [split, h]
      exact List.suffix_append _ _

    theorem weight_cons (file : File) (group : List File) :
        weight (file :: group) = file.size + weight group := by
      simp only [weight, size_cons]
      omega
    "#
}

/// Assigns files, given as `(index, size)` in groups of equal imports, to worker groups.
pub fn assign(jobs: usize, groups: Vec<Vec<(usize, usize)>>) -> Vec<Vec<usize>> {
    let groups = groups
        .into_iter()
        .map(|group| {
            group
                .into_iter()
                .map(|(index, size)| model::File {
                    index: crate::nat(index),
                    size: crate::nat(size),
                })
                .collect()
        })
        .collect();
    model::schedule(crate::nat(jobs), groups)
        .into_iter()
        .map(|group| group.into_iter().map(crate::index).collect())
        .collect()
}

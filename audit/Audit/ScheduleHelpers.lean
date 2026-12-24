import Leanassay
import LeanRustGen.Embed.leanwisp.hdce650093f94ff40.model

private theorem leftBalanced (group : List model.File) (bound : Nat)
    (h : ∀ file ∈ group, file.size ≤ bound) :
    model.size (model.halve group).1 ≤ model.size (model.halve group).2 + bound :=
  (model.halve_balanced group bound h).1

set_option assay.maxSize 10

#assay model.size using model.size_cons
#assay model.weight using model.weight_cons
#assay model.addToLeast using model.addToLeast_sum model.addToLeast_length
#assay model.place using model.place_perm model.place_tie model.halve_balanced
#assay model.halve using model.halve_perm leftBalanced model.halve_sublist
  model.halve_single
#assay model.heaviest using model.heaviest_none_iff model.heaviest_max
#assay model.swapRemove using model.swapRemove_perm
#assay model.split using model.split_perm model.split_length model.split_halves
#assay model.refine using model.refine_makespan model.refine_perm
  model.refine_done model.refine_split
#assay model.order using model.order_perm model.order_sorted model.order_of_sorted

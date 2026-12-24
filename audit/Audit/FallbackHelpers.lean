import Leanassay
import LeanRustGen.Embed.leanwisp.h4431e1275bb49e96.model

private theorem firstDifference (index found : Nat) (a b : List (List String))
    (h : model.firstDifferenceFrom index a b = some found) :
    a[found - index]? ≠ b[found - index]? ∧ ∀ j, j < found - index → a[j]? = b[j]? :=
  have h := model.firstDifferenceFrom_some a b index found h
  ⟨h.2.1, h.2.2.2.2⟩

set_option assay.maxSize 10

#assay model.mode using model.escalateOne_level model.lineKept_mode
#assay model.escalateOne using model.escalateOne_none_iff model.escalateOne_level
  model.escalateOne_prefix
#assay model.differing using model.mem_differing
#assay model.commandTrees using model.blame_first model.blame_shorter
#assay model.blame using model.blame_self model.blame_first model.blame_shorter
  model.blame_same_count
#assay model.commandAt using model.commandAt_lt model.commandAt_last
#assay model.firstDifferenceFrom using firstDifference model.firstDifferenceFrom_none
#assay model.validRanges using model.validRanges_sound model.validRanges_complete

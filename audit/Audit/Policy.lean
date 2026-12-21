import Leanassay
import LeanRustGen.Embed.leanwisp.h016defdf85b98ea9.model

private theorem jobsPositive (requested : Option Nat) (available : Nat) :
    1 ≤ model.jobs requested available :=
  (model.jobs_bounds requested available).1

#assay model.entry
#assay model.locate
#assay model.validWidth
#assay model.lineWidth
#assay model.jobs using jobsPositive model.jobs_requested
#assay model.workers
#assay model.writable
#assay model.writes using model.status_formatted_iff model.status_changed_iff
#assay model.status
#assay model.exitCode

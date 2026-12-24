leanfran::lean! {
    pub mod model;
    r#"
    inductive Status where
      | error | formatted | changed | unchanged
      deriving DecidableEq, Repr

    structure Outcome where
      failed : Bool
      changed : Bool
      deriving DecidableEq, Repr

    inductive Entry where
      | skip | descend | format
      deriving DecidableEq, Repr

    inductive Location where
      | stdin
      | file (path : String)
      | literal (text : String)
      deriving DecidableEq, Repr

    def usageStatus : Nat := 252

    def failureStatus : Nat := 254

    def entry (name : String) (symlink directory : Bool) : Entry :=
      if name.startsWith "." || symlink then .skip
      else if directory then .descend
      else if name.endsWith ".lean" then .format
      else .skip

    def locate (value : String) : Location :=
      if value = "file:///dev/stdin" then .stdin
      else if value.startsWith "file://" then .file (value.drop 7).toString
      else .literal value

    def minWidth : Nat := 20

    def maxWidth : Nat := 300

    def defaultWidth : Nat := 100

    def validWidth (width : Nat) : Bool := minWidth ≤ width && width ≤ maxWidth

    def lineWidth (flag configured : Option Nat) : Nat := flag.getD (configured.getD defaultWidth)

    def jobs (requested configured : Option Nat) (available : Nat) : Nat :=
      max 1 (min 64 (requested.getD (configured.getD available)))

    def minTimeout : Nat := 1

    def maxTimeout : Nat := 3600

    def defaultTimeout : Nat := 120

    def validTimeout (seconds : Nat) : Bool := minTimeout ≤ seconds && seconds ≤ maxTimeout

    def timeout (flag configured : Option Nat) : Nat :=
      flag.getD (configured.getD defaultTimeout)

    def cached (flag configured : Option Bool) : Bool := flag.getD (configured.getD true)

    def excluded (patterns : List (List String)) (path : List String) : Bool :=
      patterns.any fun pattern => pattern.isPrefixOf path

    def toolchainTag (text : String) : List Char :=
      ((text.toList.filter (fun c => !c.isWhitespace)).reverse.takeWhile (fun c => c != ':')).reverse

    def withoutV (tag : List Char) : List Char :=
      match tag with
      | 'v' :: rest => rest
      | _ => tag

    def pinnedVersion (text : String) : Option (List Char) :=
      let version := withoutV (toolchainTag text)
      if version.head?.any (fun c => c.isDigit) || "nightly-".toList.isPrefixOf version ||
          "pr-release-".toList.isPrefixOf version then some version
      else none

    def toolchainAccepted (pinned supported : String) (overridden : Bool) : Bool :=
      overridden || (pinnedVersion pinned).all fun version => version == withoutV (toolchainTag supported)

    def workers (jobs groups : Nat) : Nat := min jobs (max groups 1)

    def writable (write literal : Bool) : Bool := !(write && literal)

    def filenameAllowed (named stdin : Bool) : Bool := !named || stdin

    def writes (write changed : Bool) : Bool := write && changed

    def status (outcome : Outcome) (write : Bool) : Status :=
      if outcome.failed then .error
      else if writes write outcome.changed then .formatted
      else if outcome.changed then .changed
      else .unchanged

    def pending (write : Bool) (outcome : Outcome) : Bool := outcome.changed && !write

    def exitCode (check write : Bool) (outcomes : List Outcome) : Nat :=
      if outcomes.any (·.failed) || (check && outcomes.any (pending write)) then failureStatus else 0

    def stops (failFast check write : Bool) (outcome : Outcome) : Bool :=
      failFast && exitCode check write [outcome] != 0

    theorem default_width_is_valid : validWidth (lineWidth none none) = true := by decide

    theorem flag_overrides_configuration (width : Nat) (configured : Option Nat) :
        lineWidth (some width) configured = width := rfl

    theorem jobs_bounds (requested configured : Option Nat) (available : Nat) :
        1 ≤ jobs requested configured available ∧ jobs requested configured available ≤ 64 := by
      unfold jobs
      omega

    theorem jobs_requested (requested available : Nat) (configured : Option Nat)
        (h : 1 ≤ requested ∧ requested ≤ 64) :
        jobs (some requested) configured available = requested := by
      simp only [jobs, Option.getD_some]
      omega

    theorem jobs_configured (configured : Option Nat) (available : Nat) :
        jobs none configured available = jobs configured none available := by
      cases configured <;> rfl

    theorem jobs_default (available : Nat) :
        jobs none none available = jobs (some available) none available := rfl

    theorem default_timeout_is_valid : validTimeout (timeout none none) = true := by decide

    theorem validTimeout_iff (seconds : Nat) :
        validTimeout seconds = true ↔ 1 ≤ seconds ∧ seconds ≤ 3600 := by
      simp only [validTimeout, Bool.and_eq_true, decide_eq_true_eq]
      rfl

    theorem timeout_flag (seconds : Nat) (configured : Option Nat) :
        timeout (some seconds) configured = seconds := rfl

    theorem timeout_configured (seconds : Nat) : timeout none (some seconds) = seconds := rfl

    theorem cached_flag (flag : Bool) (configured : Option Bool) :
        cached (some flag) configured = flag := rfl

    theorem cached_configured (configured : Bool) : cached none (some configured) = configured := rfl

    theorem cached_default : cached none none = true := rfl

    theorem excluded_iff (patterns : List (List String)) (path : List String) :
        excluded patterns path = true ↔ ∃ pattern ∈ patterns, pattern <+: path := by
      simp [excluded]

    /-- The version is the text after the last colon, without `v`. -/
    theorem toolchainTag_append (origin version : List Char)
        (h : ∀ c ∈ version, c.isWhitespace = false ∧ c ≠ ':') :
        toolchainTag (String.ofList (origin ++ ':' :: version)) = version := by
      have hfilter : version.filter (fun c => !c.isWhitespace) = version := by
        rw [List.filter_eq_self]
        intro c hc
        simp [(h c hc).1]
      have hcolon : (!Char.isWhitespace ':') = true := by decide
      have hall : ∀ c ∈ version.reverse, (c != ':') = true := by
        intro c hc
        simpa using (h c (List.mem_reverse.mp hc)).2
      simp only [toolchainTag, String.toList_ofList, List.filter_append, List.filter_cons, hcolon,
        ite_true, hfilter, List.reverse_append, List.reverse_cons, List.append_assoc]
      rw [List.takeWhile_append_of_pos hall]
      simp

    theorem withoutV_v (version : List Char) : withoutV ('v' :: version) = version := rfl

    theorem withoutV_other (tag : List Char) (h : tag.head? ≠ some 'v') : withoutV tag = tag := by
      unfold withoutV
      split
      . simp at h
      . rfl

    /-- A tag pins a version when it starts with a digit or names a nightly or a pull request
    build; other tags, such as `stable` or a linked toolchain, are not versions. -/
    theorem pinnedVersion_iff (text : String) (version : List Char) :
        pinnedVersion text = some version ↔
          version = withoutV (toolchainTag text) ∧
            (version.head?.any (fun c => c.isDigit) = true ∨ "nightly-".toList <+: version ∨
              "pr-release-".toList <+: version) := by
      simp only [pinnedVersion]
      split
      . rename_i h
        simp only [Bool.or_eq_true, List.isPrefixOf_iff_prefix, or_assoc] at h
        constructor
        . intro hv
          cases hv
          exact ⟨rfl, h⟩
        . rintro ⟨rfl, _⟩
          rfl
      . rename_i h
        simp only [Bool.or_eq_true, List.isPrefixOf_iff_prefix, or_assoc] at h
        constructor
        . intro hv
          cases hv
        . rintro ⟨rfl, hv⟩
          exact absurd hv h

    theorem pinnedVersion_digit (text : String)
        (h : (withoutV (toolchainTag text)).head?.any (fun c => c.isDigit) = true) :
        pinnedVersion text = some (withoutV (toolchainTag text)) :=
      (pinnedVersion_iff text _).mpr ⟨rfl, Or.inl h⟩

    theorem toolchainAccepted_iff (pinned supported : String) (overridden : Bool) :
        toolchainAccepted pinned supported overridden = true ↔
          overridden = true ∨ ∀ version, pinnedVersion pinned = some version →
            version = withoutV (toolchainTag supported) := by
      unfold toolchainAccepted
      cases overridden <;> cases pinnedVersion pinned <;> simp

    theorem workers_bounds (jobs groups : Nat) (h : 1 ≤ jobs) :
        1 ≤ workers jobs groups ∧ workers jobs groups ≤ jobs ∧ workers jobs groups ≤ max groups 1 := by
      unfold workers
      omega

    theorem writable_iff (write literal : Bool) :
        writable write literal = true ↔ write = false ∨ literal = false := by
      cases write <;> cases literal <;> simp [writable]

    theorem filenameAllowed_iff (named stdin : Bool) :
        filenameAllowed named stdin = true ↔ (named = true → stdin = true) := by
      cases named <;> cases stdin <;> simp [filenameAllowed]

    theorem exitCode_cases (check write : Bool) (outcomes : List Outcome) :
        exitCode check write outcomes = 0 ∨ exitCode check write outcomes = failureStatus := by
      unfold exitCode
      split <;> simp

    theorem check_passes_iff (outcomes : List Outcome) :
        exitCode true false outcomes = 0 ↔
          ∀ outcome ∈ outcomes, outcome.failed = false ∧ outcome.changed = false := by
      unfold exitCode
      constructor
      · intro h outcome hmem
        by_cases hf : outcome.failed = true
        · have hany : outcomes.any (·.failed) = true := List.any_eq_true.mpr ⟨outcome, hmem, hf⟩
          simp [hany, failureStatus] at h
        · by_cases hc : outcome.changed = true
          · have hany : outcomes.any (pending false) = true :=
              List.any_eq_true.mpr ⟨outcome, hmem, by simp [pending, hc]⟩
            simp [hany, failureStatus] at h
          · exact ⟨by simpa using hf, by simpa using hc⟩
      · intro h
        have hf : outcomes.any (·.failed) = false := by
          simp only [List.any_eq_false]
          intro outcome hmem
          simp [(h outcome hmem).1]
        have hc : outcomes.any (pending false) = false := by
          simp only [List.any_eq_false]
          intro outcome hmem
          simp [pending, (h outcome hmem).2]
        simp [hf, hc]

    theorem format_passes_iff (write : Bool) (outcomes : List Outcome) :
        exitCode false write outcomes = 0 ↔ ∀ outcome ∈ outcomes, outcome.failed = false := by
      simp only [exitCode]
      constructor
      · intro h outcome hmem
        by_cases hf : outcome.failed = true
        · simp [List.any_eq_true.mpr ⟨outcome, hmem, hf⟩, failureStatus] at h
        · simpa using hf
      · intro h
        have hf : outcomes.any (·.failed) = false := by
          simp only [List.any_eq_false]
          intro outcome hmem
          simp [h outcome hmem]
        simp [hf]

    /-- An early stop never hides a run that would have passed. -/
    theorem stops_fails (failFast check write : Bool) (outcome : Outcome) (outcomes : List Outcome)
        (hmem : outcome ∈ outcomes) (h : stops failFast check write outcome = true) :
        exitCode check write outcomes = failureStatus := by
      simp only [stops, exitCode, List.any_cons, List.any_nil, Bool.or_false, Bool.and_eq_true,
        bne_iff_ne, ne_eq] at h
      have h := h.2
      unfold exitCode
      split
      . rfl
      . rename_i hn
        simp only [Bool.or_eq_true, Bool.and_eq_true, List.any_eq_true, not_or, not_and, not_exists]
          at hn
        exfalso
        apply h
        rw [ite_eq_right]
        simp only [Bool.or_eq_true, Bool.and_eq_true, not_or, not_and]
        exact ⟨hn.1 outcome hmem, fun hc => hn.2 hc outcome hmem⟩

    theorem stops_iff (failFast check write : Bool) (outcome : Outcome) :
        stops failFast check write outcome = true ↔
          failFast = true ∧
            (outcome.failed = true ∨ (check = true ∧ write = false ∧ outcome.changed = true)) := by
      obtain ⟨failed, changed⟩ := outcome
      cases failFast <;> cases check <;> cases write <;> cases failed <;> cases changed <;>
        simp [stops, exitCode, pending, failureStatus]

    theorem status_error_iff (outcome : Outcome) (write : Bool) :
        status outcome write = .error ↔ outcome.failed = true := by
      unfold status
      split
      · simp_all
      · split
        · simp_all
        · split <;> simp_all

    theorem status_formatted_iff (outcome : Outcome) (write : Bool) :
        status outcome write = .formatted ↔
          outcome.failed = false ∧ write = true ∧ outcome.changed = true := by
      unfold status writes
      cases outcome.failed <;> cases write <;> cases outcome.changed <;> simp

    theorem status_changed_iff (outcome : Outcome) (write : Bool) :
        status outcome write = .changed ↔
          outcome.failed = false ∧ write = false ∧ outcome.changed = true := by
      unfold status writes
      cases outcome.failed <;> cases write <;> cases outcome.changed <;> simp

    theorem hidden_and_symlinks_are_skipped (name : String) (symlink directory : Bool)
        (h : name.startsWith "." = true ∨ symlink = true) : entry name symlink directory = .skip := by
      unfold entry
      rcases h with h | h <;> simp [h]

    theorem entry_format_iff (name : String) (symlink directory : Bool) :
        entry name symlink directory = .format ↔
          name.endsWith ".lean" = true ∧ name.startsWith "." = false ∧ symlink = false ∧
            directory = false := by
      unfold entry
      cases name.startsWith "." <;> cases symlink <;> cases directory <;>
        cases name.endsWith ".lean" <;> simp

    theorem entry_descend_iff (name : String) (symlink directory : Bool) :
        entry name symlink directory = .descend ↔
          name.startsWith "." = false ∧ symlink = false ∧ directory = true := by
      unfold entry
      cases name.startsWith "." <;> cases symlink <;> cases directory <;>
        cases name.endsWith ".lean" <;> simp

    theorem locate_stdin : locate "file:///dev/stdin" = .stdin := by
      simp [locate]

    theorem locate_literal (value : String) (hstdin : value ≠ "file:///dev/stdin")
        (hfile : value.startsWith "file://" = false) : locate value = .literal value := by
      simp [locate, hstdin, hfile]

    theorem literal_source (value text : String) (h : locate value = .literal text) : text = value := by
      unfold locate at h
      split at h
      · cases h
      · split at h
        · cases h
        · cases h; rfl
    "#
}

pub use model::{
    Entry, Location, Outcome, Status, cached, entry, filename_allowed, locate, status, stops,
    toolchain_accepted, writable, writes,
};

pub fn usage_status() -> i32 {
    crate::index(model::usage_status()) as i32
}

pub fn failure_status() -> i32 {
    crate::index(model::failure_status()) as i32
}

pub fn min_width() -> usize {
    crate::index(model::min_width())
}

pub fn max_width() -> usize {
    crate::index(model::max_width())
}

pub fn valid_width(width: usize) -> bool {
    model::valid_width(crate::nat(width))
}

pub fn line_width(flag: Option<usize>, configured: Option<usize>) -> usize {
    crate::index(model::line_width(
        flag.map(crate::nat),
        configured.map(crate::nat),
    ))
}

pub fn jobs(requested: Option<usize>, configured: Option<usize>, available: usize) -> usize {
    crate::index(model::jobs(
        requested.map(crate::nat),
        configured.map(crate::nat),
        crate::nat(available),
    ))
}

/// The least number of seconds accepted as a response time limit.
pub fn min_timeout() -> usize {
    crate::index(model::min_timeout())
}

pub fn max_timeout() -> usize {
    crate::index(model::max_timeout())
}

pub fn valid_timeout(seconds: usize) -> bool {
    model::valid_timeout(crate::nat(seconds))
}

pub fn timeout(flag: Option<usize>, configured: Option<usize>) -> std::time::Duration {
    let seconds = model::timeout(flag.map(crate::nat), configured.map(crate::nat));
    std::time::Duration::from_secs(crate::index(seconds) as u64)
}

pub fn excluded(patterns: &[Vec<String>], path: &[String]) -> bool {
    model::excluded(patterns.to_vec(), path.to_vec())
}

pub fn workers(jobs: usize, groups: usize) -> usize {
    crate::index(model::workers(crate::nat(jobs), crate::nat(groups)))
}

pub fn exit_code(check: bool, write: bool, outcomes: Vec<Outcome>) -> i32 {
    crate::index(model::exit_code(check, write, outcomes)) as i32
}

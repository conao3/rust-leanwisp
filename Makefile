WORKSPACE := .leanfran/rust/workspace

.PHONY: check
check: generate
	nix fmt -- --ci
	cargo clippy --all-targets -- -D warnings
	lake -d $(WORKSPACE) build --wfail
	leankeel --output text source check-source --config leankeel.toml --paths $(WORKSPACE)/LeanRustGen/Embed tests/fixtures
	leankeel --output text source check-source --config native/leankeel.toml --paths native/Format.lean
	git diff --exit-code -- .leanfran leanfran.manifest.json
	test -z "$$(git ls-files --others --exclude-standard -- .leanfran leanfran.manifest.json)"
	cargo test

.PHONY: generate
generate:
	leanfran --lang rust sync

.PHONY: audit
audit: generate
	lake -d audit build --wfail

.PHONY: format
format:
	nix fmt

# Single quality gate: `make check`. Runs locally before every push (git hook), except for documentation-only pushes.
.PHONY: check fmt clippy test deny hooks mutants release

check: fmt clippy test deny

fmt:
	cargo fmt --check

clippy:
	cargo clippy --all-targets --locked -- -D warnings

test:
	cargo nextest run --locked --no-tests=pass

deny:
	cargo deny check

# One-time per clone: enable the pre-push hook.
hooks:
	git config core.hooksPath .githooks

# By hand, on the laptop, optional: only the code changed since BASE (default
# HEAD~1, e.g. `make mutants BASE=v0.1.3`).
mutants:
	git diff $(or $(BASE),HEAD~1) -- src > /tmp/axiom-mutants.diff
	cargo mutants --in-diff /tmp/axiom-mutants.diff

# Once, overnight: every mutant (~5600, many hours); results in mutants.out/.
mutants-all:
	cargo mutants -j2

# By hand, on the laptop: `make release VERSION=0.4.0` builds dist/ (add PUBLISH=1 for the GitHub release).
release:
	scripts/release.sh $(VERSION) $(if $(PUBLISH),--publish)

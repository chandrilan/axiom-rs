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

# By hand, on the laptop, before releases.
mutants:
	cargo mutants

# By hand, on the laptop: `make release VERSION=0.4.0` builds dist/ (add PUBLISH=1 for the GitHub release).
release:
	scripts/release.sh $(VERSION) $(if $(PUBLISH),--publish)

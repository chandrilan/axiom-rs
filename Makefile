# Single quality gate: `make check`. Runs locally before every push (git hook), except for documentation-only pushes.
.PHONY: check fmt clippy test deny js page hooks release

check: fmt js clippy test deny

fmt:
	cargo fmt --check

clippy:
	cargo clippy --all-targets --locked -- -D warnings

test:
	cargo nextest run --locked --no-tests=pass

deny:
	cargo deny check

# The scripts of the cockpit (V-372); CI always has node.
js:
	@if command -v node >/dev/null; then for f in assets/web/*.js; do node --check "$$f" || exit 1; done; \
	else echo "node is missing: the scripts of the cockpit are not checked here."; fi

# Every page of the cockpit in a headless Chrome, with invented data (V-372).
page:
	rm -rf target/page
	AXIOM_PAGE_DIR=$(CURDIR)/target/page cargo test --locked --lib the_page_for_the_browser
	scripts/page-check.py target/page

# One-time per clone: enable the pre-push hook.
hooks:
	git config core.hooksPath .githooks

# By hand, on the laptop: `make release VERSION=0.4.0` builds dist/ (the release itself is the GitHub workflow).
release:
	scripts/release.sh $(VERSION)

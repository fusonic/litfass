# Development helpers. Run `make help` for an overview.

.PHONY: help run test lint fmt

help: ## Show this help
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  %-10s %s\n", $$1, $$2}'

run: ## Run Litfass natively with .env, overridden by .env.local (tokens go there)
	@set -a; . ./.env; [ ! -f .env.local ] || . ./.env.local; set +a; \
	cargo run

test: ## Run all tests
	cargo test

lint: ## Check formatting and run clippy like CI does
	cargo fmt --all --check
	cargo clippy --all-targets --locked -- -D warnings

fmt: ## Format the code
	cargo fmt --all

.DEFAULT_GOAL := help

APP := target/ai-automations.app

.PHONY: help run check test app app.debug clean

help: ## List the targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z_.-]+:.*## / {printf "  make %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

run: ## Run the app from source
	cargo run

check: ## Type-check without building
	cargo check

test: ## Run the tests
	cargo test

app: ## Release build → target/ai-automations.app
	./scripts/bundle-macos.sh

app.debug: ## Quick unoptimized bundle for trying changes
	./scripts/bundle-macos.sh --debug

clean: ## Remove build output
	cargo clean

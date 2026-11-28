.DEFAULT_GOAL := help

APP := target/Automations.app
APP_DEV := target/Automations Dev.app

.PHONY: help run check test app app.debug dmg clean

help: ## List the targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z_.-]+:.*## / {printf "  make %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

run: ## Run the app from source
	cargo run

check: ## Type-check without building
	cargo check

test: ## Run the tests
	cargo test

app: ## Production build → target/Automations.app
	./scripts/bundle-macos.sh

app.debug: ## Development build → target/Automations Dev.app
	./scripts/bundle-macos.sh --debug

dmg: app ## Release build and installer → target/Automations-<version>.dmg
	./scripts/build-dmg.sh

clean: ## Remove build output
	cargo clean
